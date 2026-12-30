//! The opt-in SCP/SFTP add-on, Fathom's side (migration 0311; sign-off 2026-12-21, option B).
//!
//! A person with `firmware` asks, inside an open firmware window, for access to ONE image from
//! a list of addresses. Fathom makes two throwaway account names and one password, **shows the
//! password once**, and writes a spool file for the add-on's sidecar. The sidecar is a separate
//! container (`deploy/ssh-fetch/`) whose root helper treats the spool file as hostile input.
//!
//! **What is never kept:** the password. Only its sha512-crypt hash is written, to the spool file
//! alone (mode 0640), never to the database, the chain, a design, a history or a log line. The
//! database row and the sealed entry hold names, addresses and times.
//!
//! **What ends a grant:** its own time (never past the window's end), the window closing (Done,
//! call-off or replacement), whichever is first. The sidecar enforces both: the spool file's
//! `expires` line, and the file going away.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use sha2::{Digest, Sha512};

use super::windows;
use super::{
    authorise_image, authorise_in, json_response, parse_image, parse_issue_body,
    parse_organisation, strings, FirmwareError, FirmwareState, Json, Signed,
};
use crate::authority::Capability;
use crate::chain::EntryType;
use crate::chains;
use crate::crypto::now_unix;
use crate::keys;

/// Longest a grant lives, if its window lives longer. A multi-gigabyte image on a slow link needs
/// longer than a fetch URL's fifteen minutes.
pub const GRANT_MAX_SECONDS: i64 = 4 * 3600;
/// Live grants one window may hold at once: each is two accounts on a root helper.
pub const MAX_LIVE_GRANTS_PER_WINDOW: i64 = 10;
/// Live grants one organisation may hold at once, across all its windows (`FATHOM_SSH_FETCH_MAX_PER_ORG`
/// changes it). Under the server-wide limit below, so one organisation cannot use up the room for the others.
pub const DEFAULT_MAX_LIVE_GRANTS_PER_ORG: i64 = 16;
/// Live grants on the whole server, counted from the spool (the add-on's own list, for every organisation). The
/// sidecar admits no more than this either, so a crowd can neither starve it nor have its helper fall behind.
/// A spool file past its own `expires` line is not live and never counts (round 5 review, item 1).
pub const MAX_LIVE_GRANTS: usize = 64;
/// Password length, from [`PASSWORD_ALPHABET`]: about 116 bits.
const PASSWORD_LENGTH: usize = 20;
/// No 0 O 1 l I o: read aloud or typed from a screen at a switch's console.
const PASSWORD_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";
/// The crypt(3) base-64 alphabet.
const CRYPT_ALPHABET: &[u8] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

// ---- Configuration ----

/// Where the add-on's spool and info volumes are mounted here, and the name a device reaches it by.
/// All four come from the environment; with no spool directory the add-on is off.
#[derive(Clone, Debug)]
pub struct SshFetchConfig {
    /// `FATHOM_SSH_FETCH_SPOOL`: Fathom writes, the sidecar reads.
    pub spool: PathBuf,
    /// `FATHOM_SSH_FETCH_INFO`: the sidecar writes `host-key.sha256`, Fathom reads.
    pub info: PathBuf,
    /// `FATHOM_SSH_FETCH_HOST`: what a device types. Never guessed from the request.
    pub host: String,
    /// `FATHOM_SSH_FETCH_PORT`, default 2222.
    pub port: u16,
    /// `FATHOM_SSH_FETCH_MAX_PER_ORG`, default [`DEFAULT_MAX_LIVE_GRANTS_PER_ORG`]: live grants one organisation
    /// may hold, 1 to [`MAX_LIVE_GRANTS`].
    pub org_max: i64,
}

impl SshFetchConfig {
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(spool) = get("FATHOM_SSH_FETCH_SPOOL").filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        let info = get("FATHOM_SSH_FETCH_INFO")
            .filter(|v| !v.is_empty())
            .ok_or("FATHOM_SSH_FETCH_INFO is needed with FATHOM_SSH_FETCH_SPOOL")?;
        let host = get("FATHOM_SSH_FETCH_HOST")
            .filter(|v| !v.is_empty())
            .ok_or("FATHOM_SSH_FETCH_HOST is needed: the name a device reaches the add-on by")?;
        if !host_is_plain(&host) {
            return Err("FATHOM_SSH_FETCH_HOST is not a plain host name or address".to_string());
        }
        let port = match get("FATHOM_SSH_FETCH_PORT").filter(|v| !v.is_empty()) {
            None => 2222,
            Some(p) => p
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or("FATHOM_SSH_FETCH_PORT is not a port number")?,
        };
        let org_max = match get("FATHOM_SSH_FETCH_MAX_PER_ORG").filter(|v| !v.is_empty()) {
            None => DEFAULT_MAX_LIVE_GRANTS_PER_ORG,
            Some(n) => n
                .parse::<i64>()
                .ok()
                .filter(|n| (1..=MAX_LIVE_GRANTS as i64).contains(n))
                .ok_or("FATHOM_SSH_FETCH_MAX_PER_ORG is not a number from 1 to 64")?,
        };
        Ok(Some(Self {
            spool: PathBuf::from(spool),
            info: PathBuf::from(info),
            host,
            port,
            org_max,
        }))
    }

    /// The host key's fingerprint as the sidecar wrote it (`SHA256:...`), or `None` while the
    /// sidecar has not made its key yet. Read each time: the key may be replaced.
    pub fn host_key_fingerprint(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.info.join("host-key.sha256")).ok()?;
        let line = text.trim();
        let ok = line.len() <= 100
            && line.starts_with("SHA256:")
            && line
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=:".contains(&b));
        ok.then(|| line.to_string())
    }
}

fn host_is_plain(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
}

// ---- Randomness ----

fn random_from(alphabet: &[u8], len: usize) -> Result<String, crate::crypto::CryptoError> {
    // Rejection sampling: no byte above the largest multiple of the alphabet's length is used,
    // so every character is equally likely.
    let limit = 256 - (256 % alphabet.len());
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 64];
    while out.len() < len {
        getrandom::fill(&mut buf).map_err(|_| crate::crypto::CryptoError::NoRandomness)?;
        for b in buf {
            if (b as usize) < limit && out.len() < len {
                out.push(alphabet[b as usize % alphabet.len()] as char);
            }
        }
    }
    Ok(out)
}

pub fn random_password() -> Result<String, crate::crypto::CryptoError> {
    random_from(PASSWORD_ALPHABET, PASSWORD_LENGTH)
}

fn random_salt() -> Result<String, crate::crypto::CryptoError> {
    random_from(CRYPT_ALPHABET, 16)
}

/// `w` and twelve of a-z0-9: the shape the sidecar's helper accepts and nothing else.
fn random_account() -> Result<String, crate::crypto::CryptoError> {
    Ok(format!(
        "w{}",
        random_from(b"abcdefghijklmnopqrstuvwxyz0123456789", 12)?
    ))
}

// ---- sha512-crypt ----

/// sha512-crypt (`$6$`, 5000 rounds), after Ulrich Drepper's specification, "Unix crypt using
/// SHA-256 and SHA-512" (akkadia.org/drepper/SHA-crypt.txt, version 0.4, 2016-08-31). Written
/// here on `sha2` because the one crate offering it pulls a second `sha2` and `rand 0.8`. Checked
/// against `openssl passwd -6` in the tests, including Drepper's own published vector.
pub fn sha512_crypt(password: &[u8], salt: &str) -> String {
    const ROUNDS: usize = 5000;
    let salt = salt.as_bytes();
    let hash = |parts: &[&[u8]]| -> [u8; 64] {
        let mut h = Sha512::new();
        for p in parts {
            h.update(p);
        }
        h.finalize().into()
    };

    // Digest B: password, salt, password.
    let b = hash(&[password, salt, password]);
    // Digest A.
    let mut a = Sha512::new();
    a.update(password);
    a.update(salt);
    let mut remaining = password.len();
    while remaining > 64 {
        a.update(b);
        remaining -= 64;
    }
    a.update(&b[..remaining]);
    let mut bits = password.len();
    while bits > 0 {
        if bits & 1 == 1 {
            a.update(b);
        } else {
            a.update(password);
        }
        bits >>= 1;
    }
    let mut a: [u8; 64] = a.finalize().into();

    // Sequence P: the password repeated, as many times as it is long, then cut to its length.
    let mut dp = Sha512::new();
    for _ in 0..password.len() {
        dp.update(password);
    }
    let dp: [u8; 64] = dp.finalize().into();
    let p: Vec<u8> = dp.iter().copied().cycle().take(password.len()).collect();
    // Sequence S: the salt repeated 16 + A[0] times, cut to its length.
    let mut ds = Sha512::new();
    for _ in 0..(16 + a[0] as usize) {
        ds.update(salt);
    }
    let ds: [u8; 64] = ds.finalize().into();
    let s: Vec<u8> = ds.iter().copied().cycle().take(salt.len()).collect();

    for i in 0..ROUNDS {
        let mut c = Sha512::new();
        if i & 1 == 1 {
            c.update(&p);
        } else {
            c.update(a);
        }
        if i % 3 != 0 {
            c.update(&s);
        }
        if i % 7 != 0 {
            c.update(&p);
        }
        if i & 1 == 1 {
            c.update(a);
        } else {
            c.update(&p);
        }
        a = c.finalize().into();
    }

    // The odd byte order of crypt's output, as the specification lists it.
    const ORDER: [(usize, usize, usize); 21] = [
        (0, 21, 42),
        (22, 43, 1),
        (44, 2, 23),
        (3, 24, 45),
        (25, 46, 4),
        (47, 5, 26),
        (6, 27, 48),
        (28, 49, 7),
        (50, 8, 29),
        (9, 30, 51),
        (31, 52, 10),
        (53, 11, 32),
        (12, 33, 54),
        (34, 55, 13),
        (56, 14, 35),
        (15, 36, 57),
        (37, 58, 16),
        (59, 17, 38),
        (18, 39, 60),
        (40, 61, 19),
        (62, 20, 41),
    ];
    let mut out = String::from("$6$");
    out.push_str(std::str::from_utf8(salt).unwrap_or(""));
    out.push('$');
    let mut push = |mut w: u32, n: usize| {
        for _ in 0..n {
            out.push(CRYPT_ALPHABET[(w & 0x3f) as usize] as char);
            w >>= 6;
        }
    };
    for (x, y, z) in ORDER {
        push(
            ((a[x] as u32) << 16) | ((a[y] as u32) << 8) | a[z] as u32,
            4,
        );
    }
    push(a[63] as u32, 2);
    out
}

// ---- The spool ----

/// What the sidecar's helper reads: exactly these ten `key=value` lines, nothing else.
pub struct SpoolGrant<'a> {
    pub grant: &'a str,
    pub sftp_user: &'a str,
    pub scp_user: &'a str,
    pub hash: &'a str,
    pub image_file: &'a str,
    /// The image's SHA-256 as Fathom holds it, lower-case hex: the helper copies the image once and
    /// serves the copy only if it hashes to this.
    pub sha256: &'a str,
    /// The image's size in bytes, from Fathom's record: the helper checks free space for it, reads no more than
    /// this plus one byte, and refuses a copy of any other size.
    pub size: u64,
    pub file: &'a str,
    pub sources: &'a [String],
    pub expires_unix: i64,
}

impl SpoolGrant<'_> {
    pub fn text(&self) -> String {
        format!(
            "grant={}\nsftp_user={}\nscp_user={}\nhash={}\nimage={}\nsha256={}\nsize={}\nfile={}\nsources={}\nexpires={}\n",
            self.grant,
            self.sftp_user,
            self.scp_user,
            self.hash,
            self.image_file,
            self.sha256,
            self.size,
            self.file,
            self.sources.join(","),
            self.expires_unix
        )
    }
}

/// Write one grant atomically (a temporary name the helper ignores, then a rename), readable by
/// the owner and its group (the sidecar is in the server's group; nobody else).
pub fn write_spool(dir: &Path, grant: &SpoolGrant<'_>) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = dir.join(format!(".tmp-{}", grant.grant));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o640)
        .open(&tmp)?;
    file.write_all(grant.text().as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, dir.join(format!("{}.grant", grant.grant)))
}

/// Take a grant back: the sidecar sees the file go, ends the accounts and kills their sessions.
/// A file already gone is fine; anything else is returned, and callers say so loudly (finding 13).
pub fn remove_spool(dir: &Path, grant: &str) -> std::io::Result<()> {
    if grant.len() != 26 || !grant.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a grant id",
        ));
    }
    match std::fs::remove_file(dir.join(format!("{grant}.grant"))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// What ending some grants did to their spool files (review round 4, item 7). Ending is two-phase: INSIDE the
/// transaction each `<id>.grant` is renamed to `<id>.ending` (the sidecar sees the grant go and ends it); after
/// the commit the `.ending` files are unlinked; if the commit fails they are renamed back. A grant whose
/// rename fails is `stuck`: it stays live and listed, nothing else is held up (Done still voids the https
/// links), and it is retried whenever the list is read or End is pressed.
#[derive(Default)]
pub struct Ending {
    pub renamed: Vec<String>,
    pub stuck: Vec<String>,
}

impl Ending {
    /// Phase one for `ids`.
    pub fn begin(dir: &Path, ids: &[String]) -> Ending {
        let mut out = Ending::default();
        for id in ids {
            let from = dir.join(format!("{id}.grant"));
            let to = dir.join(format!("{id}.ending"));
            let done = id.len() == 26
                && id.bytes().all(|b| b.is_ascii_alphanumeric())
                && match std::fs::rename(&from, &to) {
                    Ok(()) => true,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                    Err(e) => {
                        tracing::error!(grant = %id, error = %e,
                            "an SCP/SFTP grant's spool file could not be taken away: it stays live and is retried");
                        false
                    }
                };
            if done {
                out.renamed.push(id.clone());
            } else {
                out.stuck.push(id.clone());
            }
        }
        out
    }

    /// Phase two, after the commit: the files are already invisible to the sidecar, so a failure here only
    /// leaves a stray `.ending` file, logged.
    pub fn finish(&self, dir: &Path) {
        for id in &self.renamed {
            match std::fs::remove_file(dir.join(format!("{id}.ending"))) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!(grant = %id, error = %e, "a spool `.ending` file could not be removed");
                }
                _ => {}
            }
        }
    }

    /// The commit failed: put the files back, so the grants are live as the database says.
    pub fn undo(&self, dir: &Path) {
        for id in &self.renamed {
            let _ = std::fs::rename(
                dir.join(format!("{id}.ending")),
                dir.join(format!("{id}.grant")),
            );
        }
    }
}

/// [`remove_spool`] for every grant in `ids`, logging each failure at error level: a grant whose
/// file would not go keeps working until its own `expires`, and an operator must know.
pub fn remove_spool_all(dir: &Path, ids: &[String]) {
    for id in ids {
        if let Err(e) = remove_spool(dir, id) {
            tracing::error!(
                grant = %id,
                error = %e,
                "an SCP/SFTP grant was ended but its spool file could not be removed: the add-on \
                 keeps serving it until its own expiry; remove the file from the ssh-spool volume"
            );
        }
    }
}

// ---- The sweep ----

/// How old a spool file's last change must be before a sweep acts on what the database says about it. A request
/// writes or renames a file BEFORE its transaction commits, so a newer file may belong to a request still in
/// flight; no request holds a transaction this long.
pub const SWEEP_MIN_AGE_SECONDS: i64 = 60;
/// How often the server sweeps the spool on its own.
pub const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

fn is_grant_id(id: &str) -> bool {
    id.len() == 26 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The `expires=` line of a spool file, as unix seconds. `None` for a file that cannot be read or has none.
fn spool_expires(path: &Path) -> Option<i64> {
    use std::io::Read;
    let mut text = String::new();
    // A spool file is about 400 bytes; never read more than a few KiB of whatever is there.
    std::fs::File::open(path)
        .ok()?
        .take(8192)
        .read_to_string(&mut text)
        .ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("expires="))?
        .parse()
        .ok()
}

/// Spool files (`<id>.grant`) that are still live at `now`: past their own `expires` line they are over, and an
/// expired file must never take room from anyone (round 5 review, item 1). A file whose expiry cannot be read
/// counts, so the limit errs on the side of refusing.
pub fn live_spool_files(dir: &Path, now: i64) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".grant").is_some_and(is_grant_id)
        })
        .filter(|e| spool_expires(&e.path()).is_none_or(|x| x > now))
        .count()
}

/// Remove every `<id>.grant` whose own `expires` line has passed. No database is needed: the file says when it is
/// over, and the sidecar has already ended the accounts at that time. Returns how many went.
pub fn sweep_expired(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = now_unix();
    let mut gone = 0;
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.strip_suffix(".grant").is_some_and(is_grant_id) {
            continue;
        }
        if spool_expires(&entry.path()).is_some_and(|x| x <= now)
            && std::fs::remove_file(entry.path()).is_ok()
        {
            gone += 1;
        }
    }
    gone
}

/// What one sweep did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Files past their own expiry, removed.
    pub expired: usize,
    /// Files of grants the database says are over (or never was), removed.
    pub removed: usize,
    /// `.ending` files of grants the database says are live, put back.
    pub restored: usize,
    /// Live grants of a closed window whose file would not go before, ended now.
    pub ended: usize,
}

/// One pass over the spool, deciding every file from the DATABASE's state, not from the outcome of any request
/// (round 5 review, items 1, 3 and 6):
///  - an expired `.grant` goes (its own line says so);
///  - a file whose grant is over (ended, expired, or no such row) goes, whichever name it has: a commit that was
///    applied but reported as failed once put an ended grant's file back, and this removes it again;
///  - an `.ending` file of a grant that is still live and whose window is open is put back as `.grant`: the request
///    that renamed it never committed;
///  - a live grant of a window that has closed (its file would not go when Done ran) is renamed away and ended now.
///
/// A file changed less than `min_age` seconds ago is left alone: its request may still be in flight.
pub async fn sweep(
    pool: &deadpool_postgres::Pool,
    cfg: &SshFetchConfig,
    min_age: i64,
) -> Result<Swept, FirmwareError> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Swept {
        expired: sweep_expired(&cfg.spool),
        ..Swept::default()
    };
    let now = now_unix();
    let mut files: Vec<(String, bool)> = Vec::new(); // (id, is_ending)
    for entry in std::fs::read_dir(&cfg.spool)
        .map_err(FirmwareError::Storage)?
        .filter_map(Result::ok)
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let (id, ending) = match (name.strip_suffix(".grant"), name.strip_suffix(".ending")) {
            (Some(id), _) => (id, false),
            (_, Some(id)) => (id, true),
            _ => continue,
        };
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if is_grant_id(id) && meta.is_file() && now - meta.ctime() >= min_age {
            files.push((id.to_string(), ending));
        }
    }
    for (id, ending) in files {
        let mut client = pool.get().await?;
        let tx = client.transaction().await?;
        crate::firmware::enter_sweep_custody(&tx).await?;
        let row = tx
            .query_opt(
                "SELECT organisation_id, window_id, ended_at IS NOT NULL, expires_at <= now() \
                 FROM firmware_ssh_grants WHERE id = $1",
                &[&id],
            )
            .await?;
        tx.commit().await?;
        let file = |ext: &str| cfg.spool.join(format!("{id}.{ext}"));
        let Some(row) = row else {
            // Nothing in the database: the request that wrote it never committed, and it is old enough that it is not
            // still running.
            if std::fs::remove_file(file(if ending { "ending" } else { "grant" })).is_ok() {
                out.removed += 1;
            }
            continue;
        };
        let organisation: String = row.get(0);
        let window: String = row.get(1);
        let over = row.get::<_, bool>(2) || row.get::<_, bool>(3);
        if over {
            if std::fs::remove_file(file(if ending { "ending" } else { "grant" })).is_ok() {
                out.removed += 1;
            }
            continue;
        }
        // Live as far as the first look went; the window decides. The window row is locked FOR SHARE (and the
        // grant's) to the end of this transaction, the lock Done and End take for update: a Done that is running
        // finishes first and this then sees the window closed, and one that comes after waits for this to commit.
        // So a restore can never put back the file of a grant Done is ending (round 6 review, item 4).
        let tx = client.transaction().await?;
        crate::repo::set_custody_tenant(&tx, &organisation).await?;
        let closed = tx
            .query_opt(
                "SELECT closed_at IS NOT NULL FROM firmware_windows \
                 WHERE id = $1 AND organisation_id = $2 FOR SHARE",
                &[&window, &organisation],
            )
            .await?
            .is_some_and(|r| r.get::<_, bool>(0));
        let still_live = tx
            .query_opt(
                "SELECT true FROM firmware_ssh_grants \
                 WHERE id = $1 AND ended_at IS NULL AND expires_at > now() FOR SHARE",
                &[&id],
            )
            .await?
            .is_some();
        if !still_live {
            tx.commit().await?;
            if std::fs::remove_file(file(if ending { "ending" } else { "grant" })).is_ok() {
                out.removed += 1;
            }
            continue;
        }
        if !closed {
            // Put back while the share locks are still held; they are released by the commit.
            if ending && std::fs::rename(file("ending"), file("grant")).is_ok() {
                out.restored += 1;
            }
            tx.commit().await?;
            continue;
        }
        // A closed window's grant is over. Take the file away first; only if it went is the grant marked ended.
        let gone = if ending {
            true
        } else {
            match std::fs::rename(file("grant"), file("ending")) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                Err(e) => {
                    tracing::error!(grant = %id, error = %e,
                        "an SCP/SFTP grant's spool file could not be taken away: it stays live and is retried");
                    false
                }
            }
        };
        if gone {
            tx.execute(
                "UPDATE firmware_ssh_grants SET ended_at = now() WHERE id = $1 AND ended_at IS NULL",
                &[&id],
            )
            .await?;
            if tx.commit().await.is_ok() {
                let _ = std::fs::remove_file(file("ending"));
                out.ended += 1;
            } else if !ending {
                let _ = std::fs::rename(file("ending"), file("grant"));
            }
        } else {
            tx.commit().await?;
        }
    }
    Ok(out)
}

/// Run [`sweep`] every [`SWEEP_EVERY`], for as long as the server runs. A failed pass is logged and tried again.
pub fn spawn_sweep(
    pool: deadpool_postgres::Pool,
    cfg: SshFetchConfig,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SWEEP_EVERY).await;
            match sweep(&pool, &cfg, SWEEP_MIN_AGE_SECONDS).await {
                Ok(done) if done == Swept::default() => {}
                Ok(done) => tracing::info!(?done, "the SCP/SFTP spool was swept"),
                Err(e) => tracing::warn!(error = %e, "the SCP/SFTP spool sweep could not run"),
            }
        }
    })
}

/// The file name a device is offered: the image's own, when it is one the sidecar accepts.
fn offered_name(filename: &str) -> String {
    let ok = !filename.is_empty()
        && filename.len() <= 128
        && filename.as_bytes()[0].is_ascii_alphanumeric()
        && filename
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if ok {
        filename.to_string()
    } else {
        "firmware.img".to_string()
    }
}

// ---- The routes ----

/// `GET /organisations/{organisation}/firmware/ssh-access`: whether the add-on is set up, and the
/// name, port and host-key fingerprint a person checks on first connect. **Requires `read`.**
pub(super) async fn access_handler(
    State(state): State<FirmwareState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    authorise_in(&tx, &state, &session, tenant, None, Capability::Read).await?;
    tx.commit().await?;
    let mut map = BTreeMap::new();
    match state.store.ssh_fetch() {
        None => {
            map.insert("enabled".to_string(), Json::Bool(false));
        }
        Some(cfg) => {
            map.insert("enabled".to_string(), Json::Bool(true));
            map.insert("host".to_string(), Json::Str(cfg.host.clone()));
            map.insert("port".to_string(), Json::Int(cfg.port as i64));
            map.insert(
                "host_key_sha256".to_string(),
                cfg.host_key_fingerprint().map_or(Json::Null, Json::Str),
            );
        }
    }
    Ok(json_response(Json::Obj(map)))
}

/// `POST /organisations/{organisation}/firmware/{image}/ssh-grants`: SCP/SFTP access to one image,
/// from the listed addresses, inside an open window. **Requires `firmware`** on the image's scope
/// and on the window's folder. Body: `allowed_sources` (one to 64 addresses or ranges, never a
/// range of everything) and `window`. Answers once with the password.
pub(super) async fn grant_handler(
    State(state): State<FirmwareState>,
    PathExtractor((organisation, image)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    let image = parse_image(&image)?;
    let (warnings_passed, allowed_sources, window) = parse_issue_body(&signed.body)?;
    // No sources, no grant: the default is deny. And nothing else rides along.
    if allowed_sources.is_empty() {
        return Err(FirmwareError::Malformed(
            "an SCP/SFTP grant needs allowed_sources: the addresses it may be used from",
        ));
    }
    if !warnings_passed.is_empty() {
        return Err(FirmwareError::Malformed(
            "an SCP/SFTP grant takes allowed_sources and window only",
        ));
    }
    let cfg = state
        .store
        .ssh_fetch()
        .ok_or(FirmwareError::SshOff)?
        .clone();

    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    // The tenant context first, then the image's scope: read the other way round, row-level security hides
    // the image and the check falls back to the whole organisation (audit of #532, finding 3).
    let ctx = authorise_image(&tx, &state, &session, tenant, image, Capability::Firmware).await?;

    let row = tx
        .query_opt(
            "SELECT filename, state, computed_sha256, changed_at IS NOT NULL, byte_length FROM firmware_images \
             WHERE id = $1 AND organisation_id = $2 FOR SHARE",
            &[&image.to_string(), &ctx.tenant().to_string()],
        )
        .await?
        .ok_or(FirmwareError::NoSuchImage)?;
    // FOR SHARE: a retire (which takes the row FOR UPDATE and ends this image's grants) waits for a
    // grant being made, so a grant cannot slip in after the retire has looked.
    let filename: String = row.get(0);
    let state_text: String = row.get(1);
    if state_text != "staged" {
        return Err(FirmwareError::NotStaged);
    }
    // An image the recheck found changed is served by no door (the https fetch refuses it too), and the
    // helper holds Fathom's hash of it to check its own copy against.
    let changed: bool = row.get(3);
    if changed {
        return Err(FirmwareError::NotStaged);
    }
    let size: i64 = row.get(4);
    let computed: Option<Vec<u8>> = row.get(2);
    let sha256: String = computed
        .ok_or(FirmwareError::NotStaged)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    // As for a URL: the window must be open now, held against Done while this runs, and the caller
    // needs `firmware` on its folder too.
    let window = window.ok_or(FirmwareError::NoOpenWindow)?;
    let window_row = tx
        .query_opt(
            "SELECT extract(epoch FROM expires_at)::bigint, design_id FROM firmware_windows \
             WHERE id = $1 AND organisation_id = $2 AND closed_at IS NULL \
               AND expires_at > now() FOR SHARE",
            &[&window, &ctx.tenant().to_string()],
        )
        .await?
        .ok_or(FirmwareError::NoOpenWindow)?;
    let window_ends: i64 = window_row.get(0);
    let window_design: String = window_row.get(1);
    windows::authorise_on_plan(
        &tx,
        &state,
        &session,
        tenant,
        &window_design,
        Capability::Firmware,
    )
    .await?;
    // One at a time per window, so the count below is the count when this grant is added (finding 8:
    // thirty at once used to make twelve against a cap of ten). Only grants still live count: one past
    // its own time is over, whether or not anything has marked it.
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        &[&format!("firmware-ssh-grants:{window}")],
    )
    .await?;
    let live: i64 = tx
        .query_one(
            "SELECT count(*) FROM firmware_ssh_grants \
             WHERE window_id = $1 AND ended_at IS NULL AND expires_at > now()",
            &[&window],
        )
        .await?
        .get(0);
    if live >= MAX_LIVE_GRANTS_PER_WINDOW {
        return Err(FirmwareError::TooManyGrants);
    }
    // One at a time across the server: the lock is held to the commit, so BOTH counts below are the counts when
    // this grant is added. (Counted before the lock, the organisation's share let 17 through against 16.)
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('firmware-ssh-grants:all', 0))",
        &[],
    )
    .await?;
    // The organisation's own share, under the server-wide limit: one tenant cannot use up the room for the others.
    // Counted from the rows (this organisation's, under its tenant context), live ones only.
    let org_live: i64 = tx
        .query_one(
            "SELECT count(*) FROM firmware_ssh_grants \
             WHERE organisation_id = $1 AND ended_at IS NULL AND expires_at > now()",
            &[&ctx.tenant().to_string()],
        )
        .await?
        .get(0);
    if org_live >= cfg.org_max {
        return Err(FirmwareError::OrgFull(cfg.org_max));
    }
    // Spool files past their own expiry are not live: they are swept away here and never counted.
    sweep_expired(&cfg.spool);
    if live_spool_files(&cfg.spool, now_unix()) >= MAX_LIVE_GRANTS {
        return Err(FirmwareError::SshFull);
    }

    let grant_id = super::FirmwareImageId::new().to_string();
    let sftp_user = random_account()?;
    let mut scp_user = random_account()?;
    while scp_user == sftp_user {
        scp_user = random_account()?;
    }
    let password = random_password()?;
    let hash = sha512_crypt(password.as_bytes(), &random_salt()?);
    let expires = (now_unix() + GRANT_MAX_SECONDS).min(window_ends);
    let name = offered_name(&filename);
    let image_file = format!("{image}.img");

    let tenant_key = keys::tenant_key(&tx, &state.ring, &ctx).await?;
    let metadata = grant_metadata(
        &ctx.tenant().to_string(),
        &ctx.actor().to_string(),
        &grant_id,
        &window,
        &image.to_string(),
        &sftp_user,
        &scp_user,
        &allowed_sources,
        expires,
    );
    let appended = chains::append_org(
        &tx,
        &state.ring,
        &ctx,
        &tenant_key,
        EntryType::FirmwareSshGrantIssued,
        &metadata,
    )
    .await?;
    tx.execute(
        "INSERT INTO firmware_ssh_grants \
             (id, organisation_id, window_id, image_id, sftp_user, scp_user, allowed_sources, \
              issued_by, issued_seq, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::text[]::inet[], $8, $9, to_timestamp($10::bigint))",
        &[
            &grant_id,
            &ctx.tenant().to_string(),
            &window,
            &image.to_string(),
            &sftp_user,
            &scp_user,
            &allowed_sources,
            &ctx.actor().to_string(),
            &appended.seq,
            &expires,
        ],
    )
    .await?;

    // The spool file is written before the commit: if the write fails, nothing is recorded; if the
    // commit fails after it, the file is taken back.
    let spool = SpoolGrant {
        grant: &grant_id,
        sftp_user: &sftp_user,
        scp_user: &scp_user,
        hash: &hash,
        image_file: &image_file,
        sha256: &sha256,
        size: u64::try_from(size).unwrap_or(0),
        file: &name,
        sources: &allowed_sources,
        expires_unix: expires,
    };
    write_spool(&cfg.spool, &spool).map_err(|e| {
        tracing::error!(error = %e, "ssh-fetch spool could not be written");
        FirmwareError::Storage(e)
    })?;
    if let Err(e) = tx.commit().await {
        remove_spool_all(&cfg.spool, std::slice::from_ref(&grant_id));
        return Err(e.into());
    }
    // By id only: never the password, its hash, or the answer.
    tracing::info!(grant = %grant_id, window = %window, "firmware SCP/SFTP grant issued");

    let host = if cfg.host.contains(':') && !cfg.host.starts_with('[') {
        format!("[{}]", cfg.host)
    } else {
        cfg.host.clone()
    };
    let mut map = BTreeMap::new();
    map.insert("grant".to_string(), Json::Str(grant_id));
    map.insert("password".to_string(), Json::Str(password));
    map.insert("sftp_user".to_string(), Json::Str(sftp_user.clone()));
    map.insert("scp_user".to_string(), Json::Str(scp_user.clone()));
    map.insert(
        "sftp_url".to_string(),
        Json::Str(format!("sftp://{sftp_user}@{host}:{}/{name}", cfg.port)),
    );
    map.insert(
        "scp_url".to_string(),
        Json::Str(format!("scp://{scp_user}@{host}:{}/{name}", cfg.port)),
    );
    map.insert("file".to_string(), Json::Str(name));
    map.insert("host".to_string(), Json::Str(cfg.host.clone()));
    map.insert("port".to_string(), Json::Int(cfg.port as i64));
    map.insert(
        "host_key_sha256".to_string(),
        cfg.host_key_fingerprint().map_or(Json::Null, Json::Str),
    );
    map.insert("allowed_sources".to_string(), strings(&allowed_sources));
    map.insert("expires_at_unix".to_string(), Json::Int(expires));
    Ok(json_response(Json::Obj(map)))
}

/// What the sidecar's helper wrote about a grant it could not make (`grant-<id>.status` in the info volume): a
/// line `failed: <reason>` of printable ASCII, at most 200 characters. Anything else is ignored.
fn helper_status(info: &Path, id: &str) -> Option<String> {
    if id.len() != 26 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let text = std::fs::read_to_string(info.join(format!("grant-{id}.status"))).ok()?;
    let line = text.lines().next()?;
    let why = line.strip_prefix("failed: ")?;
    (why.len() <= 200 && why.bytes().all(|b| (0x20..0x7f).contains(&b))).then(|| why.to_string())
}

/// `GET /organisations/{organisation}/firmware/ssh-grants/{window}`: the grants still live in one
/// window: who made each, for which image, from where, until when. Never a password or a hash.
/// **Requires `steward`**, because it names accounts and addresses.
pub(super) async fn list_handler(
    State(state): State<FirmwareState>,
    PathExtractor((organisation, window)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    if window.len() != 26 || !window.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(FirmwareError::Malformed("not a window id"));
    }
    list_grants(state, organisation, signed, Some(window), None).await
}

/// `GET /organisations/{organisation}/firmware/ssh-grants/plan/{design}/{plan}`: the same list for a PLAN, across
/// its windows, open or closed. A grant whose file would not go when Done ran belongs to a window that has
/// closed, and the plan panel must still show it ("still ending", with End) after Done (round 5 review, item 3).
pub(super) async fn plan_list_handler(
    State(state): State<FirmwareState>,
    PathExtractor((organisation, design, plan)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let design = windows::parse_design(&design)?;
    let plan = windows::parse_plan(&plan)?;
    list_grants(state, organisation, signed, None, Some((design, plan))).await
}

async fn list_grants(
    state: FirmwareState,
    organisation: String,
    signed: Signed,
    window: Option<String>,
    plan: Option<(String, String)>,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    if let Some(cfg) = state.store.ssh_fetch() {
        sweep_expired(&cfg.spool);
    }
    let (design, plan) = match plan {
        Some((d, p)) => (Some(d), Some(p)),
        None => (None, None),
    };
    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = authorise_in(&tx, &state, &session, tenant, None, Capability::Steward).await?;
    let rows = tx
        .query(
            "SELECT g.id, g.image_id, g.sftp_user, g.scp_user, g.allowed_sources::text[], \
                    extract(epoch FROM g.expires_at)::bigint, extract(epoch FROM g.issued_at)::bigint, \
                    (w.closed_at IS NOT NULL) \
             FROM firmware_ssh_grants g JOIN firmware_windows w ON w.id = g.window_id \
             WHERE g.organisation_id = $1 AND g.ended_at IS NULL AND g.expires_at > now() \
               AND (($2::text IS NOT NULL AND g.window_id = $2) \
                    OR ($3::text IS NOT NULL AND w.design_id = $3 AND w.plan_id = $4)) \
             ORDER BY g.issued_at",
            &[&ctx.tenant().to_string(), &window, &design, &plan],
        )
        .await?;
    // A grant of a window that has closed is only still live because its spool file would not go. Try again
    // now; the ones that go are over, the ones that do not are shown as still ending.
    let mut ending = Ending::default();
    if let Some(cfg) = state.store.ssh_fetch() {
        let closed: Vec<String> = rows
            .iter()
            .filter(|row| row.get::<_, bool>(7))
            .map(|row| row.get(0))
            .collect();
        if !closed.is_empty() {
            ending = Ending::begin(&cfg.spool, &closed);
            if !ending.renamed.is_empty() {
                tx.execute(
                    "UPDATE firmware_ssh_grants SET ended_at = now() WHERE id = ANY($1)",
                    &[&ending.renamed],
                )
                .await?;
            }
        }
    }
    let failed_by_helper = |id: &str| -> Option<String> {
        let cfg = state.store.ssh_fetch()?;
        helper_status(&cfg.info, id)
    };
    let grants: Vec<Json> = rows
        .iter()
        .filter(|row| !ending.renamed.contains(&row.get::<_, String>(0)))
        .map(|row| {
            let id: String = row.get(0);
            let mut map = BTreeMap::new();
            map.insert("grant".to_string(), Json::Str(id.clone()));
            map.insert("image".to_string(), Json::Str(row.get(1)));
            map.insert("sftp_user".to_string(), Json::Str(row.get(2)));
            map.insert("scp_user".to_string(), Json::Str(row.get(3)));
            let sources: Vec<String> = row.get(4);
            map.insert("allowed_sources".to_string(), strings(&sources));
            map.insert("expires_at_unix".to_string(), Json::Int(row.get(5)));
            map.insert("issued_at_unix".to_string(), Json::Int(row.get(6)));
            if row.get::<_, bool>(7) {
                map.insert("ending".to_string(), Json::Bool(true));
            }
            if let Some(why) = failed_by_helper(&id) {
                map.insert("failed".to_string(), Json::Str(why));
            }
            Json::Obj(map)
        })
        .collect();
    super::windows::commit_ending(tx, &state, &ending).await?;
    let mut map = BTreeMap::new();
    map.insert("grants".to_string(), Json::Arr(grants));
    Ok(json_response(Json::Obj(map)))
}

/// `POST /organisations/{organisation}/firmware/ssh-grants/{grant}/end`: end one grant now. **Requires
/// `steward`.** The row says so, the act is sealed (`firmware_ssh_grant_ended`), and the spool file is renamed
/// away inside the transaction (a file that will not go fails the call and changes nothing, so End can be pressed
/// again); it is unlinked after the commit. What makes the sidecar close the accounts and their sessions is the
/// file going from `<id>.grant`.
pub(super) async fn end_handler(
    State(state): State<FirmwareState>,
    PathExtractor((organisation, grant)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    if grant.len() != 26 || !grant.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(FirmwareError::Malformed("not a grant id"));
    }
    let cfg = state
        .store
        .ssh_fetch()
        .ok_or(FirmwareError::SshOff)?
        .clone();
    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = authorise_in(&tx, &state, &session, tenant, None, Capability::Steward).await?;
    // LOCK ORDER, as in Done and retire (round 7 review: End and Done deadlocked, one of them left the window
    // open): the window row first (shared: a Done running waits for this, or this waits for it), then the grant
    // row, then the chain. The grant is looked at once without a lock only to learn which window to lock.
    let window_of: Option<String> = tx
        .query_opt(
            "SELECT window_id FROM firmware_ssh_grants \
             WHERE id = $1 AND organisation_id = $2 AND ended_at IS NULL",
            &[&grant, &ctx.tenant().to_string()],
        )
        .await?
        .map(|r| r.get(0));
    if let Some(w) = &window_of {
        tx.query_opt(
            "SELECT id FROM firmware_windows WHERE id = $1 AND organisation_id = $2 FOR SHARE",
            &[w, &ctx.tenant().to_string()],
        )
        .await?;
    }
    let row = tx
        .query_opt(
            "SELECT window_id, image_id FROM firmware_ssh_grants \
             WHERE id = $1 AND organisation_id = $2 AND ended_at IS NULL FOR UPDATE",
            &[&grant, &ctx.tenant().to_string()],
        )
        .await?;
    let mut ending = Ending::default();
    let ended = match row {
        None => false,
        Some(row) => {
            let window: String = row.get(0);
            let image: String = row.get(1);
            let tenant_key = keys::tenant_key(&tx, &state.ring, &ctx).await?;
            let mut map = BTreeMap::new();
            map.insert("actor".to_string(), Json::Str(ctx.actor().to_string()));
            map.insert(
                "entry_type".to_string(),
                Json::Str(EntryType::FirmwareSshGrantEnded.as_str().to_string()),
            );
            map.insert("grant".to_string(), Json::Str(grant.clone()));
            map.insert("image".to_string(), Json::Str(image));
            map.insert(
                "organisation".to_string(),
                Json::Str(ctx.tenant().to_string()),
            );
            map.insert("window".to_string(), Json::Str(window));
            chains::append_org(
                &tx,
                &state.ring,
                &ctx,
                &tenant_key,
                EntryType::FirmwareSshGrantEnded,
                &Json::Obj(map).to_canonical_bytes(),
            )
            .await?;
            tx.execute(
                "UPDATE firmware_ssh_grants SET ended_at = now() WHERE id = $1",
                &[&grant],
            )
            .await?;
            // Inside the transaction, on purpose: a file that will not go makes this call fail and roll
            // back, so the grant stays live AND listed and End can be pressed again.
            let part = Ending::begin(&cfg.spool, std::slice::from_ref(&grant));
            if !part.stuck.is_empty() {
                return Err(FirmwareError::Storage(std::io::Error::other(
                    "the grant's spool file could not be taken away",
                )));
            }
            ending = part;
            true
        }
    };
    super::windows::commit_ending(tx, &state, &ending).await?;
    if ended {
        tracing::info!(grant = %grant, "firmware SCP/SFTP grant ended by a steward");
    }
    let mut map = BTreeMap::new();
    map.insert("ended".to_string(), Json::Bool(ended));
    Ok(json_response(Json::Obj(map)))
}

#[allow(clippy::too_many_arguments)]
fn grant_metadata(
    organisation: &str,
    actor: &str,
    grant: &str,
    window: &str,
    image: &str,
    sftp_user: &str,
    scp_user: &str,
    allowed_sources: &[String],
    expires_at_unix: i64,
) -> Vec<u8> {
    let mut map = BTreeMap::new();
    map.insert("actor".to_string(), Json::Str(actor.to_string()));
    map.insert("allowed_sources".to_string(), strings(allowed_sources));
    map.insert(
        "entry_type".to_string(),
        Json::Str(EntryType::FirmwareSshGrantIssued.as_str().to_string()),
    );
    map.insert("expires_at_unix".to_string(), Json::Int(expires_at_unix));
    map.insert("grant".to_string(), Json::Str(grant.to_string()));
    map.insert("image".to_string(), Json::Str(image.to_string()));
    map.insert(
        "organisation".to_string(),
        Json::Str(organisation.to_string()),
    );
    map.insert("scp_user".to_string(), Json::Str(scp_user.to_string()));
    map.insert("sftp_user".to_string(), Json::Str(sftp_user.to_string()));
    map.insert("window".to_string(), Json::Str(window.to_string()));
    Json::Obj(map).to_canonical_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha512_crypt_matches_drepper_and_openssl() {
        // Drepper's published vector (SHA-crypt.txt), and `openssl passwd -6` on the same inputs.
        assert_eq!(
            sha512_crypt(b"Hello world!", "saltstring"),
            "$6$saltstring$svn8UoSVapNtMuq1ukKS4tPQd8iKwSMHWjl/O817G3uBnIFNjnQJuesI68u4OTLiBFdcbYEdFCoEOfaS35inz1"
        );
        // A password longer than 64 bytes, and one of one byte, exercise the digest B repeat.
        let long = "x".repeat(70);
        let out = sha512_crypt(long.as_bytes(), "abcdefghijklmnop");
        assert_eq!(out.len(), 3 + 16 + 1 + 86);
        assert!(out.starts_with("$6$abcdefghijklmnop$"));
    }

    #[test]
    fn a_password_is_twenty_unambiguous_characters_and_never_repeats() {
        let a = random_password().unwrap();
        let b = random_password().unwrap();
        assert_eq!(a.len(), 20);
        assert_ne!(a, b);
        assert!(a.bytes().all(|c| PASSWORD_ALPHABET.contains(&c)));
        assert!(!a.contains(['0', 'O', '1', 'l', 'I', 'o']));
    }

    #[test]
    fn an_account_name_is_the_shape_the_helper_accepts() {
        let u = random_account().unwrap();
        assert_eq!(u.len(), 13);
        assert!(u.starts_with('w'));
        assert!(u[1..]
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    }

    #[test]
    fn the_spool_text_is_exactly_the_ten_lines_the_helper_reads() {
        let sources = vec!["10.0.0.5/32".to_string(), "10.1.0.0/24".to_string()];
        let text = SpoolGrant {
            grant: "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            sftp_user: "wabcdefghijkl",
            scp_user: "wmnopqrstuvwx",
            hash: "$6$s$h",
            image_file: "01ARZ3NDEKTSV4RRFFQ69G5FAW.img",
            sha256: &"ab".repeat(32),
            size: 1234,
            file: "a.tgz",
            sources: &sources,
            expires_unix: 99,
        }
        .text();
        assert_eq!(text.lines().count(), 10);
        assert!(text.contains("\nsize=1234\n"));
        assert!(text.contains(&format!("\nsha256={}\n", "ab".repeat(32))));
        assert!(text.contains("\nsources=10.0.0.5/32,10.1.0.0/24\n"));
        assert!(text.ends_with("expires=99\n"));
    }

    #[test]
    fn an_offered_name_the_helper_would_refuse_is_replaced() {
        assert_eq!(offered_name("junos-23.4R2.tgz"), "junos-23.4R2.tgz");
        for bad in [
            "",
            ".hidden",
            "a b",
            "a/b",
            "a\nMatch all",
            &"x".repeat(129),
        ] {
            assert_eq!(offered_name(bad), "firmware.img", "{bad:?}");
        }
    }

    #[test]
    fn the_configuration_needs_its_parts_and_a_plain_host() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(SshFetchConfig::from_env(env(&[])).unwrap().is_none());
        assert!(SshFetchConfig::from_env(env(&[("FATHOM_SSH_FETCH_SPOOL", "/s")])).is_err());
        assert!(SshFetchConfig::from_env(env(&[
            ("FATHOM_SSH_FETCH_SPOOL", "/s"),
            ("FATHOM_SSH_FETCH_INFO", "/i"),
            ("FATHOM_SSH_FETCH_HOST", "evil host\nMatch all"),
        ]))
        .is_err());
        let cfg = SshFetchConfig::from_env(env(&[
            ("FATHOM_SSH_FETCH_SPOOL", "/s"),
            ("FATHOM_SSH_FETCH_INFO", "/i"),
            ("FATHOM_SSH_FETCH_HOST", "fathom.example.com"),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(cfg.port, 2222);
        assert_eq!(cfg.org_max, 16, "sixteen per organisation by default");
        let with =
            |n: &'static str| SshFetchConfig::from_env(env_one(n)).map(|c| c.map(|c| c.org_max));
        assert_eq!(with("5"), Ok(Some(5)));
        assert!(with("0").is_err(), "none at all is not a limit");
        assert!(
            with("65").is_err(),
            "more than the whole server takes is no limit"
        );
        assert!(with("many").is_err());
    }

    fn env_one(n: &'static str) -> impl Fn(&str) -> Option<String> {
        move |k: &str| match k {
            "FATHOM_SSH_FETCH_SPOOL" => Some("/s".to_string()),
            "FATHOM_SSH_FETCH_INFO" => Some("/i".to_string()),
            "FATHOM_SSH_FETCH_HOST" => Some("fathom.example.com".to_string()),
            "FATHOM_SSH_FETCH_MAX_PER_ORG" => Some(n.to_string()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod openssl_check {
    /// Where `openssl` is installed, the hash is checked against it for passwords of many lengths
    /// (the repeat in digest B changes at 64 bytes). Skipped, loudly, where it is not.
    #[test]
    fn sha512_crypt_agrees_with_openssl_for_many_lengths() {
        let Ok(probe) = std::process::Command::new("openssl")
            .arg("version")
            .output()
        else {
            eprintln!("openssl is not installed: cross-check skipped");
            return;
        };
        assert!(probe.status.success());
        for len in [1usize, 2, 15, 16, 20, 63, 64, 65, 127, 128, 129, 200] {
            let pw: String = (0..len).map(|i| (b'a' + (i % 26) as u8) as char).collect();
            let salt = "abcdefghijklmnop";
            let ours = super::sha512_crypt(pw.as_bytes(), salt);
            let theirs = std::process::Command::new("openssl")
                .args(["passwd", "-6", "-salt", salt, "-stdin"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut c| {
                    use std::io::Write;
                    c.stdin.take().unwrap().write_all(pw.as_bytes())?;
                    c.wait_with_output()
                })
                .expect("openssl");
            assert_eq!(
                ours,
                String::from_utf8_lossy(&theirs.stdout).trim(),
                "length {len}"
            );
        }
    }
}
