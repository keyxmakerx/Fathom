//! **Discovery and live status** (ADR-0089 §9.3 and §9.4; sign-off research-discovery-status,
//! #56 A and #58 A, 11 Dec 2026; migration `0180`).
//!
//! Fathom finds devices from what it already reads, and shows up or down from the monitor already
//! in place. It runs no scanner of its own and polls nothing:
//!
//! - **Sources.** A Steward adds a monitoring system (Zabbix first) under Steward › Device
//!   reading › Sources: its address, which must be inside a listed range, its port and API path,
//!   the name its certificate carries, a CA to trust for it, and a vault login holding a
//!   read-only API token. The reader calls it with fixed calls (`helpers/reader/src/source.rs`).
//! - **The Found list (#56)**, per design, gathers three kinds of find, worked out in the
//!   browser against the drawing: neighbours, MACs and ARP entries in the readings Fathom already
//!   keeps; hosts in the source's host groups; and SNMPv3 agents a Steward's sweep found. Each
//!   find is approved (an ordinary, undoable edit), hidden or ignored; the choices are kept here,
//!   sealed, per design. The list, its choices and its reads are the organisation's Steward's
//!   alone (`grants::is_steward`, at the organisation's root): its finds come from
//!   organisation-wide sweeps and an organisation-wide token.
//! - **The sweep.** First contact across part of a listed range, at most 256 addresses: the
//!   discovery message only, no login, paced by the reader. Each run is its own entry on the
//!   organisation's history (`device_read_swept`), and the agents that answered wait in the
//!   Steward's list to be approved like any other.
//! - **Status (#58).** The source's availability for the design's hosts, read when someone who
//!   can draw has the design open, at most once per [`STATUS_FRESH`] per design, held in this
//!   server's memory and never stored. No alerts and no actions (ADR-0082 §2).

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::{self, Capability, RowFacts};
use crate::chain::EntryType;
use crate::chains;
use crate::device_read::{Range, Settings};
use crate::device_reading::{self as reading, aad, ReadingKeys, Target};
use crate::grants::{self, Authority};
use crate::keys::KeyRing;
use crate::vault::{entry_metadata, VaultError};

/// The systems a source can be.
pub const SYSTEMS: [&str; 1] = ["zabbix"];
/// The most sources an organisation keeps at once.
pub const MAX_SOURCES: usize = 16;
/// The most host groups a design's Found list reads.
pub const MAX_GROUPS: usize = 50;
/// The most choices (hidden or ignored finds) a design keeps.
pub const MAX_DECISIONS: usize = 20_000;
/// A design's status is read again only after this long, whoever asks.
pub const STATUS_FRESH: Duration = Duration::from_secs(120);
/// The biggest sweep: a /24 of IPv4, or a /120 of IPv6.
pub const SWEEP_MAX: usize = 256;
/// The most devices whose readings one Found list reads, newest first.
pub const FOUND_READINGS: i64 = 400;

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}

fn opt(v: &Option<String>) -> Json {
    v.as_deref().map_or(Json::Null, s)
}

fn is_ulid(v: &str) -> bool {
    fathom_id::Ulid::decode(v).map(|u| u.to_string()).as_deref() == Ok(v)
}

/// The element a source's readings are filed under.
pub fn source_element(id: &str) -> String {
    format!("source:{id}")
}

/// Refused, with `why`, unless the signed-in person is a Steward now.
pub async fn steward(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    why: &'static str,
) -> Result<(), VaultError> {
    if reading::is_steward(tx, auth).await? {
        Ok(())
    } else {
        Err(VaultError::NotAllowed(why))
    }
}

/// What a person who is not a Steward is told about sources.
pub const SOURCES_NEED_A_STEWARD: &str = "only a Steward adds or removes a monitoring system";
/// What a person who is not the organisation's Steward is told about a design's Found list.
pub const FOUND_NEEDS_A_STEWARD: &str =
    "only a Steward of the organisation works the Found list and chooses its monitoring source";
/// What a person who is not a Steward is told about a sweep.
pub const SWEEP_NEEDS_A_STEWARD: &str =
    "only a Steward sweeps a range, since it contacts addresses that are not devices yet";

// ---------------------------------------------------------------------------
// Sources
// ---------------------------------------------------------------------------

/// A monitoring system Fathom reads, as a Steward set it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub system: String,
    pub name: String,
    pub address: IpAddr,
    pub port: u16,
    pub path: String,
    pub tls_name: Option<String>,
    pub ca: Option<String>,
    /// The vault login's id; never the token.
    pub login: String,
    pub added_by: String,
    pub added_at_ms: i64,
    /// 1 when added, 2 once removed: part of the row's seal.
    pub version: i32,
    /// The chain entry that filed the row's last change: part of the row's seal.
    pub seq: i64,
}

impl Source {
    /// What a Steward types, checked: `{name, system?, address, port?, path?, tlsName?, ca?,
    /// login}`. The address must be inside a listed range; the rest is checked again by the reader.
    pub fn from_json(j: &Json, settings: &Settings) -> Result<Source, &'static str> {
        let Json::Obj(m) = j else {
            return Err("a source is {name, address, port, path, tlsName, ca, login}");
        };
        const KEYS: [&str; 8] = [
            "name", "system", "address", "port", "path", "tlsName", "ca", "login",
        ];
        if m.keys().any(|k| !KEYS.contains(&k.as_str())) {
            return Err("a source is {name, address, port, path, tlsName, ca, login}");
        }
        let text = |k: &str| match m.get(k) {
            Some(Json::Str(v)) if !v.trim().is_empty() => Some(v.trim().to_string()),
            _ => None,
        };
        let name = text("name").ok_or("give the source a name, such as Zabbix")?;
        if name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("a source's name is at most 80 characters");
        }
        let system = text("system").unwrap_or_else(|| "zabbix".to_string());
        if !SYSTEMS.contains(&system.as_str()) {
            return Err("Fathom reads Zabbix as a source so far");
        }
        let address: IpAddr = text("address")
            .ok_or("give the source's address")?
            .parse()
            .map_err(|_| {
                "a source's address is an IP address; put its name under the certificate's name"
            })?;
        settings.range_for(address)?;
        let port = match m.get("port") {
            None | Some(Json::Null) => 443,
            Some(Json::Int(n)) => u16::try_from(*n)
                .ok()
                .filter(|p| *p > 0)
                .ok_or("a port is 1 to 65535")?,
            Some(_) => return Err("a port is 1 to 65535"),
        };
        let path = text("path").unwrap_or_else(|| "/zabbix/api_jsonrpc.php".to_string());
        if !fathom_http1::path_ok(&path) || !path.ends_with("/api_jsonrpc.php") {
            return Err("the path is where Zabbix serves its API, ending /api_jsonrpc.php");
        }
        let tls_name = text("tlsName");
        if tls_name
            .as_deref()
            .is_some_and(|n| !fathom_http1::host_name_ok(n))
        {
            return Err("the certificate's name is a host name, such as zabbix.example.net");
        }
        let ca = text("ca");
        if let Some(pem) = &ca {
            if pem.len() > 65536 || !pem.contains("-----BEGIN CERTIFICATE-----") {
                return Err("the CA is a PEM certificate, starting -----BEGIN CERTIFICATE-----");
            }
            if pem.contains("PRIVATE KEY") {
                return Err("that holds a private key; paste only the CA's certificate");
            }
        }
        let login = text("login").ok_or("choose the vault login that holds the API token")?;
        // A vault login's id is `cred_` and a ULID. A bare ULID (what a test or an old row held)
        // is accepted as it was, and is refused later if no such login exists.
        if !is_ulid(login.strip_prefix("cred_").unwrap_or(&login)) {
            return Err("the login is a vault login's id");
        }
        Ok(Source {
            id: String::new(),
            system,
            name,
            address,
            port,
            path,
            tls_name,
            ca,
            login,
            added_by: String::new(),
            added_at_ms: 0,
            version: 0,
            seq: 0,
        })
    }

    pub fn to_json(&self) -> Json {
        Json::Obj(BTreeMap::from([
            ("id".to_string(), s(&self.id)),
            ("system".to_string(), s(&self.system)),
            ("name".to_string(), s(&self.name)),
            ("address".to_string(), s(&self.address.to_string())),
            ("port".to_string(), Json::Int(self.port as i64)),
            ("path".to_string(), s(&self.path)),
            ("tlsName".to_string(), opt(&self.tls_name)),
            ("ca".to_string(), opt(&self.ca)),
            ("login".to_string(), s(&self.login)),
            ("addedBy".to_string(), s(&self.added_by)),
            ("addedAt".to_string(), Json::Int(self.added_at_ms)),
        ]))
    }

    /// The reader's job for `purpose` (`hosts` or `status`), inside `range`.
    pub fn job(&self, purpose: &str, range: &Range, groups: &[String]) -> Json {
        Json::Obj(BTreeMap::from([
            ("version".to_string(), Json::Int(1)),
            ("system".to_string(), s(&self.system)),
            ("purpose".to_string(), s(purpose)),
            ("source".to_string(), s(&self.id)),
            ("address".to_string(), s(&self.address.to_string())),
            ("port".to_string(), Json::Int(self.port as i64)),
            ("path".to_string(), s(&self.path)),
            ("tlsName".to_string(), opt(&self.tls_name)),
            ("ca".to_string(), opt(&self.ca)),
            ("ranges".to_string(), Json::Arr(vec![s(&range.cidr())])),
            (
                "groups".to_string(),
                Json::Arr(groups.iter().map(|g| s(g)).collect()),
            ),
        ]))
    }
}

const SOURCE_COLUMNS: &str = "id, system, name, address, port, path, tls_name, ca_pem, login, \
    added_by, (extract(epoch from added_at) * 1000)::bigint, row_version, chain_seq, row_seal";

/// What a source's seal covers: everything that decides where a login goes and what is trusted
/// there, and whether the source is listed at all (#579 and the director's check, 2026-12-26).
fn state_of(x: &Source, removed: bool) -> Vec<u8> {
    Json::Obj(BTreeMap::from([
        ("address".to_string(), s(&x.address.to_string())),
        ("ca".to_string(), opt(&x.ca)),
        ("login".to_string(), s(&x.login)),
        ("name".to_string(), s(&x.name)),
        ("path".to_string(), s(&x.path)),
        ("port".to_string(), Json::Int(i64::from(x.port))),
        ("removed".to_string(), Json::Bool(removed)),
        ("system".to_string(), s(&x.system)),
        ("tlsName".to_string(), opt(&x.tls_name)),
    ]))
    .to_canonical_bytes()
}

fn seal_of(ring: &KeyRing, organisation: &str, x: &Source, removed: bool) -> [u8; 32] {
    authority::row_seal(
        &grants::row_key_for(ring, organisation),
        &RowFacts {
            table: "device_read_sources",
            row_id: &format!("{organisation}/{}", x.id),
            chain_seq: x.seq,
            row_version: x.version,
            row_state: &state_of(x, removed),
        },
    )
}

/// The row as stored, read only if its seal verifies. A row with no seal is refused too: the
/// ones that predate the seal are sealed once at start-up ([`seal_legacy_sources`]), and nothing
/// that appears unsealed after that is trusted.
fn source_from_row(
    r: &tokio_postgres::Row,
    ring: &KeyRing,
    organisation: &str,
) -> Result<Source, VaultError> {
    let x = Source {
        id: r.get(0),
        system: r.get(1),
        name: r.get(2),
        address: r
            .get::<_, String>(3)
            .parse()
            .map_err(|_| VaultError::Corrupt("a source's address"))?,
        port: u16::try_from(r.get::<_, i32>(4)).map_err(|_| VaultError::Corrupt("a port"))?,
        path: r.get(5),
        tls_name: r.get(6),
        ca: r.get(7),
        login: r.get(8),
        added_by: r.get(9),
        added_at_ms: r.get(10),
        version: r.get(11),
        seq: r.get(12),
    };
    let stored: Option<Vec<u8>> = r.get(13);
    if stored.as_deref() != Some(&seal_of(ring, organisation, &x, false)[..]) {
        return Err(VaultError::Corrupt(
            "a monitoring source's seal does not verify: it was changed or added outside Fathom, so nothing is sent to it",
        ));
    }
    Ok(x)
}

/// The organisation's sources in use, oldest first. Anyone in the organisation sees the list;
/// the token behind each never leaves the vault.
pub async fn sources(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
) -> Result<Vec<Source>, VaultError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {SOURCE_COLUMNS} FROM device_read_sources \
                  WHERE organisation_id = $1 AND removed_at IS NULL ORDER BY added_at, id"
            ),
            &[&organisation],
        )
        .await?;
    rows.iter()
        .map(|r| source_from_row(r, ring, organisation))
        .collect()
}

async fn source(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    id: &str,
) -> Result<Option<Source>, VaultError> {
    tx.query_opt(
        &format!(
            "SELECT {SOURCE_COLUMNS} FROM device_read_sources \
              WHERE organisation_id = $1 AND id = $2 AND removed_at IS NULL"
        ),
        &[&organisation, &id],
    )
    .await?
    .map(|r| source_from_row(&r, ring, organisation))
    .transpose()
}

/// Seals, once, the sources that existed before the seal did (migration `0312` marked them
/// `legacy`). SQL cannot make the seal, which needs the organisation's row key, so the server
/// does it as it starts, before it serves anything: each such row is sealed **as it stands**.
/// Whatever was done to it before this upgrade is not detectable (it is trusted exactly as it was
/// the day before); whatever is done from now on is. A row that is unsealed and not marked
/// `legacy` (added by hand in the database) is never sealed here and fails closed at every read.
/// Answers how many rows were sealed.
pub async fn seal_legacy_sources(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
) -> Result<usize, VaultError> {
    let mut client = pool
        .get()
        .await
        .map_err(|_| VaultError::Corrupt("the database pool"))?;
    let tx = client.transaction().await?;
    tx.execute(
        "SELECT set_config('app.design_capability', 'no', true)",
        &[],
    )
    .await?;
    tx.execute(
        "SELECT set_config('app.source_seal_custody', 'yes', true)",
        &[],
    )
    .await?;
    let orgs: Vec<String> = tx
        .query(
            "SELECT DISTINCT organisation_id FROM device_read_sources \
              WHERE legacy AND row_seal IS NULL ORDER BY organisation_id",
            &[],
        )
        .await?
        .iter()
        .map(|r| r.get(0))
        .collect();
    tx.commit().await?;
    let mut sealed = 0;
    for org in orgs {
        let mut client = pool
            .get()
            .await
            .map_err(|_| VaultError::Corrupt("the database pool"))?;
        let tx = client.transaction().await?;
        tx.execute("SELECT set_config('app.tenant_id', $1, true)", &[&org])
            .await?;
        let rows = tx
            .query(
                &format!(
                    "SELECT {SOURCE_COLUMNS}, removed_at IS NOT NULL FROM device_read_sources \
                      WHERE organisation_id = $1 AND legacy AND row_seal IS NULL ORDER BY id"
                ),
                &[&org],
            )
            .await?;
        for r in &rows {
            let removed: bool = r.get(14);
            let x = Source {
                id: r.get(0),
                system: r.get(1),
                name: r.get(2),
                address: r
                    .get::<_, String>(3)
                    .parse()
                    .map_err(|_| VaultError::Corrupt("a source's address"))?,
                port: u16::try_from(r.get::<_, i32>(4))
                    .map_err(|_| VaultError::Corrupt("a port"))?,
                path: r.get(5),
                tls_name: r.get(6),
                ca: r.get(7),
                login: r.get(8),
                added_by: r.get(9),
                added_at_ms: r.get(10),
                version: r.get(11),
                seq: r.get(12),
            };
            let seal = seal_of(ring, &org, &x, removed);
            sealed += tx
                .execute(
                    "UPDATE device_read_sources SET row_seal = $3, legacy = false \
                      WHERE organisation_id = $1 AND id = $2 AND legacy AND row_seal IS NULL",
                    &[&org, &x.id, &seal.to_vec()],
                )
                .await? as usize;
        }
        tx.commit().await?;
    }
    Ok(sealed)
}

async fn file_source_set(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    source: &Source,
    action: &str,
) -> Result<i64, VaultError> {
    let appended = chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::DeviceReadSourceSet,
        &entry_metadata(
            EntryType::DeviceReadSourceSet,
            &[
                ("action", s(action)),
                ("actor", s(&auth.ctx.actor().to_string())),
                ("source", s(&source.id)),
                ("system", s(&source.system)),
            ],
        ),
    )
    .await?;
    Ok(appended.seq)
}

/// A Steward adds a source. Answers it with its new id.
pub async fn add_source(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    mut new: Source,
) -> Result<Source, VaultError> {
    steward(tx, auth, SOURCES_NEED_A_STEWARD).await?;
    let organisation = auth.ctx.tenant().to_string();
    if sources(tx, auth.ring, &organisation).await?.len() >= MAX_SOURCES {
        return Err(VaultError::NotAllowed(
            "an organisation keeps at most 16 sources",
        ));
    }
    // A Steward lists a login only if they can open it themselves (#579).
    crate::vault_fathom::require_holds(tx, auth, &new.login).await?;
    new.id = crate::ids::new_ulid().to_string();
    new.added_by = auth.ctx.actor().to_string();
    new.version = 1;
    new.seq = file_source_set(tx, auth, &new, "added").await?;
    let seal = seal_of(auth.ring, &organisation, &new, false);
    tx.execute(
        "INSERT INTO device_read_sources (organisation_id, id, system, name, address, port, path, \
             tls_name, ca_pem, login, added_by, row_version, chain_seq, row_seal) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        &[
            &organisation,
            &new.id,
            &new.system,
            &new.name,
            &new.address.to_string(),
            &(new.port as i32),
            &new.path,
            &new.tls_name,
            &new.ca,
            &new.login,
            &new.added_by,
            &new.version,
            &new.seq,
            &seal.to_vec(),
        ],
    )
    .await?;
    Ok(new)
}

/// A Steward removes a source. Its row stays, marked, so the history that names it resolves.
pub async fn remove_source(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<(), VaultError> {
    steward(tx, auth, SOURCES_NEED_A_STEWARD).await?;
    let organisation = auth.ctx.tenant().to_string();
    let Some(mut found) = source(tx, auth.ring, &organisation, id).await? else {
        return Err(VaultError::NotAllowed("there is no such source"));
    };
    found.seq = file_source_set(tx, auth, &found, "removed").await?;
    found.version += 1;
    let seal = seal_of(auth.ring, &organisation, &found, true);
    tx.execute(
        "UPDATE device_read_sources SET removed_by = $3, removed_at = now(), \
                row_version = $4, chain_seq = $5, row_seal = $6 \
          WHERE organisation_id = $1 AND id = $2 AND removed_at IS NULL",
        &[
            &organisation,
            &id,
            &auth.ctx.actor().to_string(),
            &found.version,
            &found.seq,
            &seal.to_vec(),
        ],
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The Found list's choices, per design
// ---------------------------------------------------------------------------

/// What a design's Found list reads from, and what someone hid or ignored there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub source: Option<String>,
    pub groups: Vec<String>,
    /// A find's key (`ip:…`, `mac:…`, `name:…`) to `hidden` or `ignored`.
    pub decisions: BTreeMap<String, String>,
}

impl Choices {
    fn to_json(&self) -> Json {
        Json::Obj(BTreeMap::from([
            ("source".to_string(), opt(&self.source)),
            (
                "groups".to_string(),
                Json::Arr(self.groups.iter().map(|g| s(g)).collect()),
            ),
            (
                "decisions".to_string(),
                Json::Obj(
                    self.decisions
                        .iter()
                        .map(|(k, v)| (k.clone(), s(v)))
                        .collect(),
                ),
            ),
        ]))
    }

    fn from_json(j: &Json) -> Choices {
        let Json::Obj(m) = j else {
            return Choices::default();
        };
        Choices {
            source: match m.get("source") {
                Some(Json::Str(v)) => Some(v.clone()),
                _ => None,
            },
            groups: match m.get("groups") {
                Some(Json::Arr(a)) => a
                    .iter()
                    .filter_map(|g| match g {
                        Json::Str(v) => Some(v.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            },
            decisions: match m.get("decisions") {
                Some(Json::Obj(d)) => d
                    .iter()
                    .filter_map(|(k, v)| match v {
                        Json::Str(v) => Some((k.clone(), v.clone())),
                        _ => None,
                    })
                    .collect(),
                _ => BTreeMap::new(),
            },
        }
    }
}

/// A find's key as the browser builds it: a kind, a colon, and at most 200 printable characters.
pub fn key_ok(key: &str) -> bool {
    let Some((kind, rest)) = key.split_once(':') else {
        return false;
    };
    matches!(kind, "ip" | "mac" | "name")
        && !rest.is_empty()
        && key.len() <= 200
        && key.chars().all(|c| !c.is_control())
}

/// A host group's name, as Zabbix shows it.
pub fn group_ok(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 255 && !name.chars().any(char::is_control)
}

async fn choices_for_update(
    tx: &Transaction<'_>,
    keys: &ReadingKeys,
    organisation: &str,
    design: &str,
    lock: bool,
) -> Result<Choices, VaultError> {
    let sql = format!(
        "SELECT key_epoch, sealed, nonce FROM device_read_found \
          WHERE organisation_id = $1 AND design_id = $2{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let Some(row) = tx.query_opt(&sql, &[&organisation, &design]).await? else {
        return Ok(Choices::default());
    };
    let body = keys.open(
        row.get(0),
        &row.get::<_, Vec<u8>>(1),
        &row.get::<_, Vec<u8>>(2),
        &aad("found", &[organisation, design]),
    )?;
    Ok(Choices::from_json(&body))
}

/// A design's choices: anyone who can read the design.
pub async fn choices(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys: &ReadingKeys,
    design: &str,
) -> Result<Choices, VaultError> {
    reading::require(tx, auth, design, Capability::Read).await?;
    choices_for_update(tx, keys, &auth.ctx.tenant().to_string(), design, false).await
}

/// Changes a design's choices: the organisation's Steward, who can draw on it.
pub async fn change_choices(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys: &ReadingKeys,
    design: &str,
    change: impl FnOnce(&mut Choices) -> Result<(), VaultError>,
) -> Result<Choices, VaultError> {
    // The Found list is worked from organisation-wide sweeps and an organisation-wide token: the
    // organisation's Steward's, never a folder's (the director's review, 2026-12-11).
    steward(tx, auth, FOUND_NEEDS_A_STEWARD).await?;
    reading::require(tx, auth, design, Capability::Draw).await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut c = choices_for_update(tx, keys, &organisation, design, true).await?;
    change(&mut c)?;
    if c.decisions.len() > MAX_DECISIONS {
        return Err(VaultError::NotAllowed(
            "a design keeps at most 20,000 hidden or ignored finds",
        ));
    }
    let (sealed, nonce) = keys.seal(
        &c.to_json().to_canonical_bytes(),
        &aad("found", &[&organisation, design]),
    )?;
    tx.execute(
        "INSERT INTO device_read_found (organisation_id, design_id, key_epoch, sealed, nonce, set_by) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (organisation_id, design_id) DO UPDATE SET key_epoch = EXCLUDED.key_epoch, \
             sealed = EXCLUDED.sealed, nonce = EXCLUDED.nonce, set_by = EXCLUDED.set_by, \
             set_at = now()",
        &[
            &organisation,
            &design,
            &keys.epoch(),
            &sealed,
            &nonce,
            &auth.ctx.actor().to_string(),
        ],
    )
    .await?;
    Ok(c)
}

// ---------------------------------------------------------------------------
// What the Found list is worked out from
// ---------------------------------------------------------------------------

/// Everything the browser needs to work out a design's finds: the latest device and MAC-and-ARP
/// reading of the most recently read devices, the source's latest host list, the agents a sweep
/// found, the sources to choose from, and the design's choices. The organisation's Steward only.
pub async fn found(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys: &ReadingKeys,
    design: &str,
) -> Result<Json, VaultError> {
    steward(tx, auth, FOUND_NEEDS_A_STEWARD).await?;
    let c = choices(tx, auth, keys, design).await?;
    let organisation = auth.ctx.tenant().to_string();
    let rows = tx
        .query(
            "SELECT id, element_id, kind, (extract(epoch from read_at) * 1000)::bigint, key_epoch, \
                    sealed, nonce FROM ( \
               SELECT DISTINCT ON (element_id, kind) id, element_id, kind, read_at, key_epoch, \
                      sealed, nonce \
                 FROM device_readings \
                WHERE organisation_id = $1 AND design_id = $2 AND kind IN ('device', 'macarp') \
                ORDER BY element_id, kind, read_at DESC, id DESC) latest \
             ORDER BY read_at DESC LIMIT $3",
            &[&organisation, &design, &(FOUND_READINGS * 2)],
        )
        .await?;
    let mut by_element: BTreeMap<String, BTreeMap<String, Json>> = BTreeMap::new();
    for r in &rows {
        let (id, element, kind): (String, String, String) = (r.get(0), r.get(1), r.get(2));
        let body = keys.open(
            r.get(4),
            &r.get::<_, Vec<u8>>(5),
            &r.get::<_, Vec<u8>>(6),
            &aad("readings", &[&organisation, &id, design, &element, &kind]),
        )?;
        let reading = match &body {
            Json::Obj(b) => b.get("reading").cloned().unwrap_or(Json::Null),
            _ => Json::Null,
        };
        let entry = by_element.entry(element.clone()).or_default();
        entry.insert(kind, reading);
        entry
            .entry("readAt".to_string())
            .or_insert(Json::Int(r.get(3)));
    }
    let readings: Vec<Json> = by_element
        .into_iter()
        .map(|(element, mut m)| {
            m.insert("element".to_string(), s(&element));
            Json::Obj(m)
        })
        .collect();

    let mut hosts = Json::Null;
    if let Some(id) = &c.source {
        let element = source_element(id);
        if let Some(r) = tx
            .query_opt(
                "SELECT id, (extract(epoch from read_at) * 1000)::bigint, key_epoch, sealed, nonce \
                   FROM device_readings WHERE organisation_id = $1 AND design_id = $2 \
                    AND element_id = $3 AND kind = 'source' ORDER BY read_at DESC, id DESC LIMIT 1",
                &[&organisation, &design, &element],
            )
            .await?
        {
            let rid: String = r.get(0);
            let body = keys.open(
                r.get(2),
                &r.get::<_, Vec<u8>>(3),
                &r.get::<_, Vec<u8>>(4),
                &aad("readings", &[&organisation, &rid, design, &element, "source"]),
            )?;
            if let Json::Obj(mut b) = body {
                b.insert("readAt".to_string(), Json::Int(r.get(1)));
                b.insert("source".to_string(), s(id));
                hosts = Json::Obj(b);
            }
        }
    }

    let swept = reading::swept(tx, keys, &organisation).await?;
    let agents: Vec<Json> = swept
        .iter()
        .map(|i| {
            Json::Obj(BTreeMap::from([
                ("address".to_string(), s(&i.address)),
                ("engineId".to_string(), s(&i.value)),
                ("state".to_string(), s(&i.state)),
                ("seenAt".to_string(), Json::Int(i.seen_at_ms)),
            ]))
        })
        .collect();
    let list: Vec<Json> = sources(tx, auth.ring, &organisation)
        .await?
        .iter()
        .map(|src| {
            Json::Obj(BTreeMap::from([
                ("id".to_string(), s(&src.id)),
                ("name".to_string(), s(&src.name)),
                ("system".to_string(), s(&src.system)),
            ]))
        })
        .collect();
    Ok(Json::Obj(BTreeMap::from([
        ("readings".to_string(), Json::Arr(readings)),
        ("hosts".to_string(), hosts),
        ("agents".to_string(), Json::Arr(agents)),
        ("sources".to_string(), Json::Arr(list)),
        ("choices".to_string(), c.to_json()),
    ])))
}

/// Before a source is read for a design: the person may draw on it, reading is on, the source
/// exists and its address is inside a listed range now. A read for anything but `status` fills
/// the Found list, so it is the organisation's Steward's alone. Answers the source, the range, the
/// design's groups, and the token, opened from the vault (filed as `vault_read`).
pub async fn prepare_source_read(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys: &ReadingKeys,
    fk: &crate::vault_fathom::FathomKey,
    reader_present: bool,
    design: &str,
    purpose: &str,
) -> Result<(Source, Range, Vec<String>, crate::vault_fathom::UsedLogin), VaultError> {
    if purpose != "status" {
        steward(tx, auth, FOUND_NEEDS_A_STEWARD).await?;
    }
    let organisation = auth.ctx.tenant().to_string();
    let settings = crate::device_read::load(tx, &organisation).await?;
    if !reader_present {
        return Err(VaultError::NotAllowed(
            "this server does not read devices; its operator turns it on with FATHOM_DEVICE_READ=on",
        ));
    }
    if !settings.on {
        return Err(VaultError::NotAllowed(
            "reading is off for this organisation; a Steward turns it on under Device reading",
        ));
    }
    reading::require(tx, auth, design, Capability::Draw).await?;
    let c = choices_for_update(tx, keys, &organisation, design, false).await?;
    let id = c.source.ok_or(VaultError::NotAllowed(
        "choose which monitoring system this design's Found list reads",
    ))?;
    let src = source(tx, auth.ring, &organisation, &id)
        .await?
        .ok_or(VaultError::NotAllowed(
            "that monitoring system was removed; choose another",
        ))?;
    let range = settings
        .range_for(src.address)
        .map_err(VaultError::NotAllowed)?
        .clone();
    let token =
        crate::vault_fathom::use_token_for_source(tx, auth, fk, &src.login, design, &src.id)
            .await?;
    Ok((src, range, c.groups, token))
}

/// The reader's request for a source: the job and the token in its own envelope.
pub fn source_request(job: Json, token: &crate::vault_fathom::UsedLogin) -> Json {
    Json::Obj(BTreeMap::from([
        ("op".to_string(), s("source_read")),
        (
            "protocol".to_string(),
            Json::Int(crate::device_read::PROTOCOL),
        ),
        ("job".to_string(), job),
        (
            "login".to_string(),
            Json::Obj(BTreeMap::from([("token".to_string(), s(&token.password))])),
        ),
    ]))
}

/// The target a source's host list is filed under: the design, `source:<id>`, its address.
pub fn source_target(design: &str, src: &Source, range: Range) -> Target {
    Target {
        design: design.to_string(),
        element: source_element(&src.id),
        address: src.address,
        range,
        platform: None,
    }
}

// ---------------------------------------------------------------------------
// Status (#58): read when asked, held in memory, never stored
// ---------------------------------------------------------------------------

struct Held {
    at: Instant,
    at_ms: i64,
    answer: Json,
}

static STATUS: Mutex<Option<HashMap<(String, String), Held>>> = Mutex::new(None);

/// The status this server read for a design within [`STATUS_FRESH`], with when it was read.
pub fn held_status(organisation: &str, design: &str) -> Option<Json> {
    let held = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    let h = held
        .as_ref()?
        .get(&(organisation.to_string(), design.to_string()))?;
    if h.at.elapsed() > STATUS_FRESH {
        return None;
    }
    Some(with_read_at(&h.answer, h.at_ms))
}

fn with_read_at(answer: &Json, at_ms: i64) -> Json {
    let mut m = match answer {
        Json::Obj(m) => m.clone(),
        _ => BTreeMap::new(),
    };
    m.insert("readAt".to_string(), Json::Int(at_ms));
    Json::Obj(m)
}

/// Keeps a design's status for [`STATUS_FRESH`]. Old entries go as new ones arrive.
pub fn hold_status(organisation: &str, design: &str, answer: Json) -> Json {
    let at_ms = crate::crypto::now_unix() * 1000;
    let mut held = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    let map = held.get_or_insert_with(HashMap::new);
    map.retain(|_, h| h.at.elapsed() <= STATUS_FRESH * 4);
    map.insert(
        (organisation.to_string(), design.to_string()),
        Held {
            at: Instant::now(),
            at_ms,
            answer: answer.clone(),
        },
    );
    with_read_at(&answer, at_ms)
}

/// What is kept of a status answer: each host's id, names and interfaces' availability, through
/// the detector again. Nothing else the reader said.
pub fn status_kept(answer: &Json, source: &Source) -> Json {
    let mut reading = match answer {
        Json::Obj(a) => match a.get("reading") {
            Some(Json::Obj(r)) => r.get("hosts").cloned().unwrap_or(Json::Arr(Vec::new())),
            _ => Json::Arr(Vec::new()),
        },
        _ => Json::Arr(Vec::new()),
    };
    reading::gate(&mut reading);
    Json::Obj(BTreeMap::from([
        ("hosts".to_string(), reading),
        ("source".to_string(), s(&source.id)),
        ("sourceName".to_string(), s(&source.name)),
        ("system".to_string(), s(&source.system)),
        (
            "freshForMs".to_string(),
            Json::Int(STATUS_FRESH.as_millis() as i64),
        ),
    ]))
}

// ---------------------------------------------------------------------------
// The sweep
// ---------------------------------------------------------------------------

/// The addresses a sweep of `cidr` asks, and the listed range it is inside. A sweep is at most a
/// /24 (or /120), wholly inside one listed range; an IPv4 sweep wider than a /31 skips its network
/// and broadcast addresses. Every address still passes the never-read check.
pub fn sweep_addresses(
    cidr: &str,
    settings: &Settings,
) -> Result<(Range, Vec<IpAddr>), &'static str> {
    let asked = Range::parse(cidr, None, None)?;
    let width = if asked.network.is_ipv4() { 32 } else { 128 };
    let host_bits = width - asked.prefix as u32;
    if (1u128 << host_bits) as usize > SWEEP_MAX {
        return Err(
            "a sweep is at most a /24 (IPv4) or a /120 (IPv6); sweep a large range in parts",
        );
    }
    let listed = settings
        .ranges
        .iter()
        .filter(|r| r.prefix <= asked.prefix && r.contains(asked.network))
        .max_by_key(|r| r.prefix)
        .ok_or("a sweep stays inside a range listed for reading")?
        .clone();
    let base: u128 = match asked.network {
        IpAddr::V4(v) => u32::from(v) as u128,
        IpAddr::V6(v) => u128::from(v),
    };
    let count = 1u128 << host_bits;
    let mut out = Vec::new();
    for i in 0..count {
        if asked.network.is_ipv4() && host_bits > 1 && (i == 0 || i == count - 1) {
            continue;
        }
        let ip = match asked.network {
            IpAddr::V4(_) => IpAddr::V4(std::net::Ipv4Addr::from((base + i) as u32)),
            IpAddr::V6(_) => IpAddr::V6(std::net::Ipv6Addr::from(base + i)),
        };
        if crate::device_read::refused(ip).is_none() {
            out.push(ip);
        }
    }
    if out.is_empty() {
        return Err("that range holds no address Fathom may contact");
    }
    Ok((listed, out))
}

/// The reader's request for a sweep.
pub fn sweep_request(addresses: &[IpAddr], range: &Range) -> Json {
    Json::Obj(BTreeMap::from([
        ("op".to_string(), s("snmp_discover")),
        (
            "protocol".to_string(),
            Json::Int(crate::device_read::PROTOCOL),
        ),
        (
            "job".to_string(),
            Json::Obj(BTreeMap::from([
                ("version".to_string(), Json::Int(1)),
                (
                    "addresses".to_string(),
                    Json::Arr(addresses.iter().map(|a| s(&a.to_string())).collect()),
                ),
                ("port".to_string(), Json::Int(range.snmp_port as i64)),
                ("ranges".to_string(), Json::Arr(vec![s(&range.cidr())])),
            ])),
        ),
    ]))
}

/// What the reader said answered, kept only where this sweep asked that address and the engine id
/// is well formed.
pub fn answered_of(answer: &Json, asked: &[IpAddr]) -> Vec<(IpAddr, String)> {
    let Json::Obj(a) = answer else {
        return Vec::new();
    };
    let Some(Json::Arr(list)) = a.get("found") else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|f| match f {
            Json::Obj(f) => match (f.get("address"), f.get("engineId")) {
                (Some(Json::Str(ip)), Some(Json::Str(id))) => {
                    let ip: IpAddr = ip.parse().ok()?;
                    (asked.contains(&ip) && reading::engine_id_ok(id)).then(|| (ip, id.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Files a sweep and what answered: one `device_read_swept` entry, and each agent recorded as
/// seen (approved ones stay approved). Answers how many were new to the Steward's list.
pub async fn record_sweep(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys: &ReadingKeys,
    cidr: &str,
    asked: &[IpAddr],
    answered: &[(IpAddr, String)],
) -> Result<usize, VaultError> {
    steward(tx, auth, SWEEP_NEEDS_A_STEWARD).await?;
    chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::DeviceReadSwept,
        &entry_metadata(
            EntryType::DeviceReadSwept,
            &[
                ("actor", s(&auth.ctx.actor().to_string())),
                ("answered", Json::Int(answered.len() as i64)),
                ("asked", Json::Int(asked.len() as i64)),
                ("cidr", s(cidr)),
            ],
        ),
    )
    .await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut fresh = 0;
    for (ip, engine) in answered {
        let before =
            reading::identity_at(tx, keys, &organisation, reading::Protocol::Snmp, *ip).await?;
        let after = reading::record_seen_at(
            tx,
            auth,
            keys,
            *ip,
            ("", ""),
            reading::Protocol::Snmp,
            engine,
            None,
        )
        .await?;
        if before.is_none() || before.is_some_and(|b| b.state != after.state) {
            fresh += 1;
        }
    }
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(ranges: &[&str]) -> Settings {
        Settings {
            on: true,
            ranges: ranges
                .iter()
                .map(|r| Range::parse(r, None, None).unwrap())
                .collect(),
            set_by: None,
            set_at_ms: None,
        }
    }

    #[test]
    fn a_sweep_stays_inside_a_listed_range_and_skips_network_and_broadcast() {
        let s = settings(&["10.20.0.0/16"]);
        let (range, list) = sweep_addresses("10.20.5.0/24", &s).unwrap();
        assert_eq!(range.cidr(), "10.20.0.0/16");
        assert_eq!(list.len(), 254);
        assert_eq!(list[0].to_string(), "10.20.5.1");
        assert_eq!(list[253].to_string(), "10.20.5.254");
        assert_eq!(sweep_addresses("10.20.5.4/31", &s).unwrap().1.len(), 2);
        assert!(sweep_addresses("10.20.0.0/23", &s).is_err());
        assert!(sweep_addresses("10.21.0.0/24", &s).is_err());
        assert!(sweep_addresses("10.20.5.7/24", &s).is_err());
        let s = settings(&["10.20.5.0/25"]);
        assert!(
            sweep_addresses("10.20.5.0/24", &s).is_err(),
            "wider than the listed range"
        );
    }

    #[test]
    fn a_source_is_checked_before_it_is_kept() {
        let s = settings(&["10.20.0.0/16"]);
        let login = crate::ids::new_ulid().to_string();
        let parse = |b: &str| Json::parse_canonical(format!("{b}\n").as_bytes()).unwrap();
        let ok = parse(&format!(
            r#"{{"address":"10.20.1.5","login":"{login}","name":"Zabbix"}}"#
        ));
        let src = Source::from_json(&ok, &s).unwrap();
        assert_eq!(
            (src.port, src.path.as_str()),
            (443, "/zabbix/api_jsonrpc.php")
        );
        for (body, why) in [
            (
                format!(r#"{{"address":"10.30.1.5","login":"{login}","name":"Z"}}"#),
                "that address is outside every management range a Steward listed",
            ),
            (
                format!(r#"{{"address":"zabbix.corp","login":"{login}","name":"Z"}}"#),
                "a source's address is an IP address; put its name under the certificate's name",
            ),
            (
                format!(
                    r#"{{"address":"10.20.1.5","login":"{login}","name":"Z","path":"/zabbix/?x=1"}}"#
                ),
                "the path is where Zabbix serves its API, ending /api_jsonrpc.php",
            ),
            (
                format!(
                    r#"{{"address":"10.20.1.5","ca":"-----BEGIN CERTIFICATE-----\nx\n-----BEGIN PRIVATE KEY-----","login":"{login}","name":"Z"}}"#
                ),
                "that holds a private key; paste only the CA's certificate",
            ),
            (
                r#"{"address":"10.20.1.5","login":"x","name":"Z"}"#.to_string(),
                "the login is a vault login's id",
            ),
            (
                format!(
                    r#"{{"address":"10.20.1.5","login":"{login}","name":"Z","system":"prtg"}}"#
                ),
                "Fathom reads Zabbix as a source so far",
            ),
        ] {
            let j = parse(&body);
            assert_eq!(Source::from_json(&j, &s).unwrap_err(), why, "{body}");
        }
    }

    #[test]
    fn find_keys_and_group_names() {
        assert!(key_ok("ip:10.1.2.3"));
        assert!(key_ok("mac:3c:22:fb:10:00:01"));
        assert!(key_ok("name:edge-sw1"));
        for bad in ["10.1.2.3", "host:x", "ip:", "ip:a\nb"] {
            assert!(!key_ok(bad), "{bad}");
        }
        assert!(group_ok("Branch 12/Switches"));
        assert!(!group_ok(" "));
    }

    #[test]
    fn status_is_held_for_its_time_only() {
        let org = crate::ids::new_ulid().to_string();
        assert!(held_status(&org, "d").is_none());
        let a = hold_status(&org, "d", Json::Obj(BTreeMap::new()));
        assert!(matches!(&a, Json::Obj(m) if m.contains_key("readAt")));
        assert!(held_status(&org, "d").is_some());
        assert!(held_status(&org, "other").is_none());
    }
}
