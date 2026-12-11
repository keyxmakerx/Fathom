//! Verify: counting what is there (ADR-0094; migration `0082`).
//!
//! A count is one run of Verify over a room, a rack, a store or a site. Anyone with `read` on the
//! design's place starts one and adds scans to it (two people can split a room); the client matches
//! each scan against the design and says which of four buckets it landed in, and the server, which
//! cannot read the design, only checks shape. Someone with `draw` reviews a finished count and
//! accepts or dismisses it. A count is never a graph node and never changes the design: accepting
//! is an ordinary edit the accepter makes in the client. This is the cable-corrections store
//! (`corrections.rs`) again, in every respect that matters.
//!
//! What enforces what, by function:
//! - [`corrections::authorise`]: the grant check on the design's own scope, or on the organisation
//!   when the design does not exist, so a caller without the capability gets the identical
//!   `NotAuthorised` for a real and an invented design. Every public function starts with it or
//!   with [`reach`], which is the same check for a route that `read` or `draw` may both call.
//! - [`start`]: `read`; note cleaned; caps counted under an advisory lock; body sealed.
//! - [`add_scan`]: `read`; the count must be `open`; what was read is cleaned by [`clean_read`];
//!   capped per count under an advisory lock; body sealed.
//! - [`finish`]: the starter, or anyone with `draw`; `open` to `finished` at the caller's version.
//! - [`decide`]: `draw`; the count must be `finished` at the caller's version. A person with `draw`
//!   may accept their own count (owner decision r29 q2). A dismissal re-seals the note and every
//!   scan's text as empty in the same transaction, as a dismissed correction is.
//! - [`list`], [`get`]: `draw` sees every open and finished count and the newest 100 decided; `read`
//!   sees only the counts it started.
//! - [`last_verified`]: for each node, the newest `found` or `elsewhere` scan of an ACCEPTED count.
//! - [`count_aad`], [`scan_aad`], [`Opener`]: each sealed body is bound to its tenant, id and plain
//!   columns and the key epoch, so moving it to another row fails to open.
//!
//! # What a scan may carry
//!
//! A scan's text is whatever a camera or a person read off a label: a serial, a MAC address, a part
//! number, a UPC, a Fathom label's address. [`clean_read`] refuses a Wi-Fi sign-in code (stickers
//! with one are common in closets) and a credential written the way a device writes it; it does NOT
//! apply the redaction gate's bare check as corrections do, because that check's shape rules
//! refuse real labels. See [`clean_read`] and its tests.
//!
//! Not done, as for corrections: no chain entry for a count, scan or decision, and no retention
//! clean-up of decided rows.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_graph::NodeId;
use fathom_ir::generated::ir_types::NodeKind;

use crate::authority::Capability;
use crate::corrections::{authorise, design_scope, require_design};
use crate::crypto;
use crate::designs::DesignError;
use crate::field_defs::is_unsafe_char;
use crate::grants::{self, Authority};
use crate::keys;
use crate::repo::DesignId;

const AAD_COUNT: &[u8] = b"fathom/verify-count/v1";
const AAD_SCAN: &[u8] = b"fathom/verify-scan/v1";

pub const SCOPE_KINDS: [&str; 4] = ["room", "rack", "store", "site"];
pub const BUCKETS: [&str; 4] = ["found", "elsewhere", "unknown", "repeat"];
/// A scanned or typed value: a barcode or QR text.
pub const MAX_READ_CHARS: usize = 200;
/// The optional note on a count.
pub const MAX_NOTE_CHARS: usize = 500;
/// Open counts one person may have on one design, and open on one design.
pub const MAX_OPEN_PER_STARTER_PER_DESIGN: i64 = 5;
pub const MAX_OPEN_PER_DESIGN: i64 = 50;
/// Counts waiting on a design, open or finished and not yet decided. A finished count leaves the
/// open caps above, so without this ceiling a person could start and finish counts without end.
pub const MAX_WAITING_PER_DESIGN: i64 = 200;
pub const MAX_SCANS_PER_COUNT: i64 = 2000;
/// A Read starter's own list is the newest of these.
const MAX_OWN_LISTED: i64 = 200;
/// A Draw list also carries this many recently decided counts.
const MAX_DECIDED_LISTED: i64 = 100;

const WIFI_REFUSED: &str = "That is a Wi-Fi sign-in code. It carries the network's password, so \
     it was not kept. Scan another label, or type what is printed on this one.";
const OTP_REFUSED: &str = "That is a sign-in code for an authenticator app. It carries the \
     account's one-time-password secret, so it was not kept. Scan another label, or type what is \
     printed on this one.";
const READ_SECRET_REFUSED: &str = "That looks as if it carries a password or key, so it was not \
     kept. A word such as key, secret, password or community next to a value is refused. If this \
     is a label, type the serial printed on it instead.";
const NOTE_SECRET_REFUSED: &str = "That looks as if it carries a password or key, so it was not \
     sent. A word such as key, secret, password or community next to a value is refused, even in \
     an ordinary sentence; reword it without the value.";

/// One scan as the API returns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub id: String,
    pub count: String,
    pub bucket: String,
    pub node: Option<String>,
    pub read: String,
    pub scanned_by: String,
    pub scanned_by_name: String,
    pub created_ms: i64,
}

impl Scan {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        let s = |v: &str| Json::Str(v.to_string());
        m.insert("id".to_string(), s(&self.id));
        m.insert("countId".to_string(), s(&self.count));
        m.insert("bucket".to_string(), s(&self.bucket));
        m.insert(
            "node".to_string(),
            self.node.as_deref().map_or(Json::Null, s),
        );
        m.insert("read".to_string(), s(&self.read));
        m.insert("scannedBy".to_string(), s(&self.scanned_by));
        m.insert("scannedByName".to_string(), s(&self.scanned_by_name));
        m.insert("createdAt".to_string(), Json::Int(self.created_ms));
        Json::Obj(m)
    }
}

/// One count as the API returns it. `scans` is filled only by [`get`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Count {
    pub id: String,
    pub design: String,
    pub scope_kind: String,
    pub scope: String,
    pub note: String,
    pub started_by: String,
    pub started_by_name: String,
    pub created_ms: i64,
    pub state: String,
    pub finished_ms: Option<i64>,
    pub decided_by: Option<String>,
    pub decided_ms: Option<i64>,
    pub version: i64,
    pub scan_count: i64,
    pub scans: Option<Vec<Scan>>,
}

impl Count {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        let s = |v: &str| Json::Str(v.to_string());
        m.insert("id".to_string(), s(&self.id));
        m.insert("designId".to_string(), s(&self.design));
        m.insert("scopeKind".to_string(), s(&self.scope_kind));
        m.insert("scope".to_string(), s(&self.scope));
        m.insert("note".to_string(), s(&self.note));
        m.insert("startedBy".to_string(), s(&self.started_by));
        m.insert("startedByName".to_string(), s(&self.started_by_name));
        m.insert("createdAt".to_string(), Json::Int(self.created_ms));
        m.insert("state".to_string(), s(&self.state));
        m.insert(
            "finishedAt".to_string(),
            self.finished_ms.map_or(Json::Null, Json::Int),
        );
        m.insert(
            "decidedBy".to_string(),
            self.decided_by.as_deref().map_or(Json::Null, s),
        );
        m.insert(
            "decidedAt".to_string(),
            self.decided_ms.map_or(Json::Null, Json::Int),
        );
        m.insert("version".to_string(), Json::Int(self.version));
        m.insert("scanCount".to_string(), Json::Int(self.scan_count));
        if let Some(scans) = &self.scans {
            m.insert(
                "scans".to_string(),
                Json::Arr(scans.iter().map(Scan::to_json).collect()),
            );
        }
        Json::Obj(m)
    }
}

/// When a node was last verified, and by whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    pub node: String,
    pub at_ms: i64,
    pub by: String,
    pub by_name: String,
}

impl Verified {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        let s = |v: &str| Json::Str(v.to_string());
        m.insert("node".to_string(), s(&self.node));
        m.insert("at".to_string(), Json::Int(self.at_ms));
        m.insert("by".to_string(), s(&self.by));
        m.insert("byName".to_string(), s(&self.by_name));
        Json::Obj(m)
    }
}

fn bad(why: &'static str) -> DesignError {
    DesignError::InvalidCount(why)
}

/// The node kind a scope kind names: a room, a rack, a store, and for a site its premises.
fn scope_node_kind(scope_kind: &str) -> Option<NodeKind> {
    match scope_kind {
        "room" => Some(NodeKind::Room),
        "rack" => Some(NodeKind::Rack),
        "store" => Some(NodeKind::Store),
        "site" => Some(NodeKind::Premises),
        _ => None,
    }
}

/// A scope as the client writes it: `<kind>:` and a ULID in its canonical form, the kind being the
/// node kind the scope kind names (`room:`, `rack:`, `store:`, and `premises:` for a site).
pub fn clean_scope(scope_kind: &str, scope: &str) -> Result<(String, String), DesignError> {
    let Some(want) = scope_node_kind(scope_kind) else {
        return Err(bad("scope kind is one of room, rack, store, site"));
    };
    match scope_node(scope) {
        Some(kind) if kind == want => Ok((scope_kind.to_string(), scope.to_string())),
        _ => Err(bad(SCOPE_REFUSAL)),
    }
}

const SCOPE_REFUSAL: &str = "that scope is not a node id of the kind it names (room:, rack:, \
                             store: or, for a site, premises:, and a ULID)";

/// The kind of a place a count or an Unsorted entry can name: a room, rack, store or site
/// (`premises:`) node id in its canonical form, or `None`. The one check of a place's id.
fn scope_node(scope: &str) -> Option<NodeKind> {
    match NodeId::parse(scope) {
        Ok(id)
            if id.to_string() == scope
                && matches!(
                    id.kind,
                    NodeKind::Room | NodeKind::Rack | NodeKind::Store | NodeKind::Premises
                ) =>
        {
            Some(id.kind)
        }
        _ => None,
    }
}

/// A place of any of the four kinds, as Unsorted keeps where a thing was.
pub(crate) fn clean_any_scope(scope: &str) -> Result<String, DesignError> {
    match scope_node(scope) {
        Some(_) => Ok(scope.to_string()),
        None => Err(bad(
            "where it was is a room, rack, store or site node id (room:, rack:, store: or \
             premises:, and a ULID)",
        )),
    }
}

/// Serialises the cap checks of one list (`what`) on one design or count, for the rest of the
/// transaction. Counts and Unsorted share it so the key's shape is written once.
pub(crate) async fn lock_list(
    tx: &Transaction<'_>,
    what: &str,
    tenant: &str,
    within: &str,
) -> Result<(), DesignError> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("{what}:{tenant}:{within}")],
    )
    .await?;
    Ok(())
}

/// A scan's bucket and the node it matched. Only `unknown` has no node; any other bucket names
/// one, as `<kind>:` and a ULID in its canonical form. The server cannot check it against the
/// design, and does not try.
pub fn clean_bucket_and_node(
    bucket: &str,
    node: Option<&str>,
) -> Result<(String, Option<String>), DesignError> {
    if !BUCKETS.contains(&bucket) {
        return Err(bad("bucket is one of found, elsewhere, unknown, repeat"));
    }
    match (bucket, node) {
        ("unknown", None) => Ok((bucket.to_string(), None)),
        ("unknown", Some(_)) => Err(bad("a scan that matched nothing names no node")),
        (_, None) => Err(bad("a scan that matched something names the node")),
        (_, Some(n)) => match NodeId::parse(n) {
            Ok(id) if id.to_string() == n => Ok((bucket.to_string(), Some(n.to_string()))),
            _ => Err(bad("that is not a node id (<kind>: and a ULID)")),
        },
    }
}

/// Control and invisible characters are refused, except that line breaks and tabs are just
/// spaces; then whitespace is collapsed.
fn collapse(raw: &str, refused: &'static str) -> Result<String, DesignError> {
    if raw
        .chars()
        .any(|c| !matches!(c, '\n' | '\r' | '\t') && is_unsafe_char(c))
    {
        return Err(bad(refused));
    }
    Ok(raw.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The optional note on a count: typed prose, up to 500 characters, whitespace collapsed. It goes
/// through the redaction gate's BARE check exactly as a correction's text does (a secret word
/// within two words before a value, or a crypt, hex or base64 shape), so ordinary prose with
/// `key` or `secret` in it may be refused; that is the direction of error chosen.
pub fn clean_note(raw: &str) -> Result<String, DesignError> {
    let t = collapse(
        raw,
        "a note must not contain control or invisible characters",
    )?;
    if t.chars().count() > MAX_NOTE_CHARS {
        return Err(bad("a note takes up to 500 characters"));
    }
    if fathom_ingest::redact::looks_like_credential_bare(&t) {
        return Err(DesignError::CountTextRefused(NOTE_SECRET_REFUSED));
    }
    Ok(t)
}

/// What a camera or a person read off a label: 1 to 200 characters of barcode or QR text,
/// whitespace collapsed, no control or invisible characters.
///
/// **Not corrections' check, on purpose.** Corrections' text is prose a person typed, and
/// [`clean_note`] still runs the redaction gate's bare check over it. A scan is a serial or a
/// code, and that check's two SHAPE rules (a piece of 24 or more letters and digits is "base64",
/// one of 32 or more hex digits is "a key") refuse real labels: a ULID is 26 characters, so every
/// Fathom label address, the first thing Verify scans, is refused by it. The test
/// `the_bare_check_refuses_a_fathom_label` pins that, and `real_labels_are_accepted` is the list
/// this check was written against (CLAUDE.md rule 2: a gate is tested against what real labels
/// carry, not against what the detector needs).
///
/// So this check refuses, in order:
/// 1. text starting `WIFI:` in any case: a Wi-Fi join code names the network's password
///    (`WIFI:T:WPA;S:closet;P:hunter2-pass;;`) and the gate has no rule that sees it;
/// 2. text starting `otpauth` in any case: an authenticator app's set-up code,
///    `otpauth://TYPE/LABEL?secret=...` with the shared secret in Base32 (Google Authenticator's
///    "Key Uri Format", github.com/google/google-authenticator/wiki/Key-Uri-Format, as quoted by
///    the libreauth crate's `key_uri.rs` and draft-linuxgemini-otpauth-uri-03, read 2026-11-30),
///    and its export form `otpauth-migration://`. The gate's `word=value` rule does not see
///    `?secret=` because the word is not a separate token there;
/// 3. what the gate's bare check refuses once every run of 24 or more letters, digits, `+` and `/`
///    is set aside: a secret word (key, secret, password, community, psk...) within two words
///    before a value as device syntax writes it (`enable secret cisco123`), `word: value` and
///    `word=value` forms, a URL carrying a password, a crypt hash prefix. The bare check is the
///    gate's own function, called, not copied.
///
/// What this lets through that corrections' check would not: a bare run of 24 or more letters and
/// digits, and a bare 32-digit hex string. A value of that kind that sits beside a secret word is
/// still refused (3). The text is sealed under the organisation content key and is emptied when a
/// count is dismissed; it is not shown to anyone without `read` on the design.
pub fn clean_read(raw: &str) -> Result<String, DesignError> {
    let t = collapse(
        raw,
        "what was read must not contain control or invisible characters",
    )?;
    if t.is_empty() || t.chars().count() > MAX_READ_CHARS {
        return Err(bad("what was read is 1 to 200 characters"));
    }
    if t.get(..5).is_some_and(|h| h.eq_ignore_ascii_case("wifi:")) {
        return Err(DesignError::CountTextRefused(WIFI_REFUSED));
    }
    if t.get(..7)
        .is_some_and(|h| h.eq_ignore_ascii_case("otpauth"))
    {
        return Err(DesignError::CountTextRefused(OTP_REFUSED));
    }
    if fathom_ingest::redact::looks_like_credential_bare(&without_bare_shapes(&t)) {
        return Err(DesignError::CountTextRefused(READ_SECRET_REFUSED));
    }
    Ok(t)
}

/// `text` with each run of 24 or more of `A-Z a-z 0-9 + /` replaced by `X`. That is exactly where
/// the bare check's two shape rules (`base64ish`, `long_hex`) can fire, and nothing else about the
/// text changes, so every other rule of the check sees what it would have seen.
fn without_bare_shapes(text: &str) -> String {
    fn flush(out: &mut String, run: &mut String) {
        if run.chars().count() >= 24 {
            out.push('X');
        } else {
            out.push_str(run);
        }
        run.clear();
    }
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '+' || c == '/' {
            run.push(c);
        } else {
            flush(&mut out, &mut run);
            out.push(c);
        }
    }
    flush(&mut out, &mut run);
    out
}

// ---- Sealing ----

fn count_aad(
    tenant: &str,
    id: &str,
    design: &str,
    scope_kind: &str,
    scope: &str,
    started_by: &str,
    epoch: i32,
) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_COUNT);
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, id.as_bytes());
    crypto::lp(&mut a, design.as_bytes());
    crypto::lp(&mut a, scope_kind.as_bytes());
    crypto::lp(&mut a, scope.as_bytes());
    crypto::lp(&mut a, started_by.as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    a
}

pub(crate) fn scan_aad(
    tenant: &str,
    id: &str,
    count: &str,
    scanned_by: &str,
    bucket: &str,
    node: Option<&str>,
    epoch: i32,
) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_SCAN);
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, id.as_bytes());
    crypto::lp(&mut a, count.as_bytes());
    crypto::lp(&mut a, scanned_by.as_bytes());
    crypto::lp(&mut a, bucket.as_bytes());
    crypto::lp(&mut a, node.unwrap_or("").as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    a
}

/// `{field: text}` as canonical JSON: the whole of a sealed body.
pub(crate) fn body_bytes(field: &str, text: &str) -> Vec<u8> {
    let mut body = BTreeMap::new();
    body.insert(field.to_string(), Json::Str(text.to_string()));
    Json::Obj(body).to_canonical_bytes()
}

/// Seals under the CURRENT organisation content key. The key is fetched once, so a dismissal that
/// re-seals many scans does not fetch it for each.
pub(crate) struct Sealer {
    key: keys::DataKey,
}

impl Sealer {
    pub(crate) async fn new(
        tx: &Transaction<'_>,
        auth: &Authority<'_>,
    ) -> Result<Self, DesignError> {
        Ok(Self {
            key: keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?,
        })
    }

    pub(crate) fn epoch(&self) -> i32 {
        self.key.epoch
    }

    /// Ciphertext and nonce for `plain`, bound to `aad` (built with [`Sealer::epoch`]).
    pub(crate) async fn seal(
        &self,
        tx: &Transaction<'_>,
        tenant: &str,
        aad: &[u8],
        plain: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), DesignError> {
        let nonce = crypto::random_nonce()?;
        let ciphertext = crypto::seal(&self.key.key, &nonce, plain, aad)?;
        keys::count_write_under_org_content_key(tx, tenant, self.key.epoch).await?;
        Ok((ciphertext, nonce.to_vec()))
    }
}

const COUNT_COLUMNS: &str = "c.id, c.design_id, c.scope_kind, c.scope, c.started_by, c.state, \
     c.decided_by, c.version, c.ciphertext, c.nonce, c.key_epoch, \
     (extract(epoch from c.created_at) * 1000)::bigint, \
     (extract(epoch from c.finished_at) * 1000)::bigint, \
     (extract(epoch from c.decided_at) * 1000)::bigint, \
     (SELECT a.display_name FROM accounts a WHERE a.id = c.started_by), \
     (SELECT count(*) FROM verify_scans n \
      WHERE n.organisation_id = c.organisation_id AND n.count_id = c.id)";

const SCAN_COLUMNS: &str = "s.id, s.count_id, s.scanned_by, s.bucket, s.node, \
     s.ciphertext, s.nonce, s.key_epoch, \
     (extract(epoch from s.created_at) * 1000)::bigint, \
     (SELECT a.display_name FROM accounts a WHERE a.id = s.scanned_by)";

/// Opens count and scan rows (and Unsorted's, `crate::unsorted`), fetching each key epoch once
/// per request.
pub(crate) struct Opener<'a> {
    auth: &'a Authority<'a>,
    keys: BTreeMap<i32, crypto::Key32>,
}

impl<'a> Opener<'a> {
    pub(crate) fn new(auth: &'a Authority<'a>) -> Self {
        Self {
            auth,
            keys: BTreeMap::new(),
        }
    }

    /// The plaintext of one body sealed under the organisation content key at `epoch`, bound to
    /// `aad`. A body that does not open is `Refused`, never a partial answer.
    pub(crate) async fn open_bytes(
        &mut self,
        tx: &Transaction<'_>,
        epoch: i32,
        nonce: Vec<u8>,
        ciphertext: &[u8],
        aad: &[u8],
        what: &'static str,
    ) -> Result<Vec<u8>, DesignError> {
        if !self.keys.contains_key(&epoch) {
            let key =
                keys::org_content_key_at_epoch(tx, self.auth.ctx, self.auth.tenant_key, epoch)
                    .await?;
            self.keys.insert(epoch, key);
        }
        let nonce: [u8; crypto::NONCE_LEN] =
            nonce.try_into().map_err(|_| DesignError::Corrupt(what))?;
        crypto::open(&self.keys[&epoch], &nonce, ciphertext, aad).map_err(|_| DesignError::Refused)
    }

    /// The one text in a sealed body, `field` of the stored `{field: text}`. `columns` are the row's
    /// (ciphertext, nonce, key epoch) column positions.
    async fn open_body(
        &mut self,
        tx: &Transaction<'_>,
        row: &tokio_postgres::Row,
        columns: (usize, usize, usize),
        aad: &(dyn Fn(i32) -> Vec<u8> + Sync),
        field: &str,
        what: &'static str,
    ) -> Result<String, DesignError> {
        let epoch: i32 = row.get(columns.2);
        let ciphertext: Vec<u8> = row.get(columns.0);
        let plain = self
            .open_bytes(
                tx,
                epoch,
                row.get(columns.1),
                &ciphertext,
                &aad(epoch),
                what,
            )
            .await?;
        let Ok(Json::Obj(mut m)) = Json::parse_canonical(&plain) else {
            return Err(DesignError::Corrupt(what));
        };
        match m.remove(field) {
            Some(Json::Str(text)) => Ok(text),
            _ => Err(DesignError::Corrupt(what)),
        }
    }

    async fn open_count(
        &mut self,
        tx: &Transaction<'_>,
        row: &tokio_postgres::Row,
    ) -> Result<Count, DesignError> {
        let id: String = row.get(0);
        let design: String = row.get(1);
        let scope_kind: String = row.get(2);
        let scope: String = row.get(3);
        let started_by: String = row.get(4);
        let tenant = self.auth.ctx.tenant().to_string();
        let aad = |epoch| {
            count_aad(
                &tenant,
                &id,
                &design,
                &scope_kind,
                &scope,
                &started_by,
                epoch,
            )
        };
        let note = self
            .open_body(tx, row, (8, 9, 10), &aad, "note", "count")
            .await?;
        Ok(Count {
            id,
            design,
            scope_kind,
            scope,
            note,
            started_by,
            started_by_name: row.get::<_, Option<String>>(14).unwrap_or_default(),
            created_ms: row.get(11),
            state: row.get(5),
            finished_ms: row.get(12),
            decided_by: row.get(6),
            decided_ms: row.get(13),
            version: row.get(7),
            scan_count: row.get(15),
            scans: None,
        })
    }

    async fn open_scan(
        &mut self,
        tx: &Transaction<'_>,
        row: &tokio_postgres::Row,
    ) -> Result<Scan, DesignError> {
        let id: String = row.get(0);
        let count: String = row.get(1);
        let scanned_by: String = row.get(2);
        let bucket: String = row.get(3);
        let node: Option<String> = row.get(4);
        let tenant = self.auth.ctx.tenant().to_string();
        let aad = |epoch| {
            scan_aad(
                &tenant,
                &id,
                &count,
                &scanned_by,
                &bucket,
                node.as_deref(),
                epoch,
            )
        };
        let read = self
            .open_body(tx, row, (5, 6, 7), &aad, "read", "scan")
            .await?;
        Ok(Scan {
            id,
            count,
            bucket,
            node,
            read,
            scanned_by,
            scanned_by_name: row.get::<_, Option<String>>(9).unwrap_or_default(),
            created_ms: row.get(8),
        })
    }
}

// ---- Access ----

/// For a route `read` or `draw` may both call: whether the caller holds `draw`; otherwise `read`
/// is required, and a caller with neither gets the same `NotAuthorised` as for a design that is
/// not there. A caller who cleared it is told when the design is not there.
pub(crate) async fn reach(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<bool, DesignError> {
    let scope = design_scope(tx, auth, design).await?;
    let verified = grants::verify_authority_state(tx, auth)
        .await
        .map_err(DesignError::Authority)?;
    let draws = grants::holds_in_verified_state(tx, auth, &verified, scope, Capability::Draw)
        .await
        .map_err(DesignError::Authority)?;
    if !draws {
        grants::authorise_in_verified_state(tx, auth, &verified, scope, Capability::Read)
            .await
            .map_err(DesignError::Authority)?;
    }
    require_design(tx, auth, design).await?;
    Ok(draws)
}

async fn count_row(
    tx: &Transaction<'_>,
    tenant: &str,
    id: &str,
) -> Result<tokio_postgres::Row, DesignError> {
    Ok(tx
        .query_one(
            &format!(
                "SELECT {COUNT_COLUMNS} FROM verify_counts c \
                 WHERE c.organisation_id = $1 AND c.id = $2"
            ),
            &[&tenant, &id],
        )
        .await?)
}

/// One count's row, locked for update, on this design; `NoSuchCount` when there is none.
async fn lock_count(
    tx: &Transaction<'_>,
    tenant: &str,
    design: &str,
    id: &str,
) -> Result<tokio_postgres::Row, DesignError> {
    tx.query_opt(
        &format!(
            "SELECT {COUNT_COLUMNS} FROM verify_counts c \
             WHERE c.organisation_id = $1 AND c.design_id = $2 AND c.id = $3 \
             FOR UPDATE OF c"
        ),
        &[&tenant, &design, &id],
    )
    .await?
    .ok_or(DesignError::NoSuchCount)
}

// ---- The operations ----

/// Start a count. Needs `read` on the design's place.
pub async fn start(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    scope_kind: &str,
    scope: &str,
    note: &str,
) -> Result<Count, DesignError> {
    authorise(tx, auth, design, Capability::Read).await?;
    require_design(tx, auth, design).await?;
    let (scope_kind, scope) = clean_scope(scope_kind, scope)?;
    let note = clean_note(note)?;

    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let starter = auth.ctx.actor().to_string();
    lock_list(tx, "verify_counts", &tenant, &design_text).await?;
    let tallies = tx
        .query_one(
            "SELECT count(*) FILTER (WHERE state = 'open'), \
                    count(*) FILTER (WHERE state = 'open' AND started_by = $3), \
                    count(*) \
             FROM verify_counts \
             WHERE organisation_id = $1 AND design_id = $2 AND state IN ('open', 'finished')",
            &[&tenant, &design_text, &starter],
        )
        .await?;
    let (open, mine, waiting): (i64, i64, i64) = (tallies.get(0), tallies.get(1), tallies.get(2));
    if mine >= MAX_OPEN_PER_STARTER_PER_DESIGN {
        return Err(DesignError::CountCap(
            "you already have 5 counts open on this design; finish one first",
        ));
    }
    if open >= MAX_OPEN_PER_DESIGN {
        return Err(DesignError::CountCap(
            "this design has as many counts open as it takes; some need finishing first",
        ));
    }
    if waiting >= MAX_WAITING_PER_DESIGN {
        return Err(DesignError::CountCap(
            "this design has as many counts waiting as it takes; they need deciding first",
        ));
    }

    let id = crate::ids::new_ulid().to_string();
    let sealer = Sealer::new(tx, auth).await?;
    let epoch = sealer.epoch();
    let (ciphertext, nonce) = sealer
        .seal(
            tx,
            &tenant,
            &count_aad(
                &tenant,
                &id,
                &design_text,
                &scope_kind,
                &scope,
                &starter,
                epoch,
            ),
            &body_bytes("note", &note),
        )
        .await?;
    tx.execute(
        "INSERT INTO verify_counts \
         (organisation_id, id, design_id, scope_kind, scope, started_by, ciphertext, nonce, \
          key_epoch) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        &[
            &tenant,
            &id,
            &design_text,
            &scope_kind,
            &scope,
            &starter,
            &ciphertext,
            &nonce,
            &epoch,
        ],
    )
    .await?;
    let row = count_row(tx, &tenant, &id).await?;
    Opener::new(auth).open_count(tx, &row).await
}

/// Add a scan to an open count. Needs `read` on the design's place; the caller need not be the
/// one who started the count.
pub async fn add_scan(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    count: &str,
    read: &str,
    bucket: &str,
    node: Option<&str>,
) -> Result<Scan, DesignError> {
    authorise(tx, auth, design, Capability::Read).await?;
    require_design(tx, auth, design).await?;
    let (bucket, node) = clean_bucket_and_node(bucket, node)?;
    let read = clean_read(read)?;

    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let scanner = auth.ctx.actor().to_string();
    // A shared lock on the count's row: a finish at the same moment waits for this scan or this
    // scan waits for it, so a scan never lands in a count that has just been finished.
    let row = tx
        .query_opt(
            "SELECT state, version FROM verify_counts \
             WHERE organisation_id = $1 AND design_id = $2 AND id = $3 FOR SHARE",
            &[&tenant, &design_text, &count],
        )
        .await?
        .ok_or(DesignError::NoSuchCount)?;
    let (state, version): (String, i64) = (row.get(0), row.get(1));
    if state != "open" {
        return Err(DesignError::CountConflict { state, version });
    }
    lock_list(tx, "verify_scans", &tenant, count).await?;
    let have: i64 = tx
        .query_one(
            "SELECT count(*) FROM verify_scans WHERE organisation_id = $1 AND count_id = $2",
            &[&tenant, &count],
        )
        .await?
        .get(0);
    if have >= MAX_SCANS_PER_COUNT {
        return Err(DesignError::CountCap(
            "this count already holds 2000 scans; finish it and start another",
        ));
    }

    let id = crate::ids::new_ulid().to_string();
    let sealer = Sealer::new(tx, auth).await?;
    let epoch = sealer.epoch();
    let (ciphertext, nonce) = sealer
        .seal(
            tx,
            &tenant,
            &scan_aad(
                &tenant,
                &id,
                count,
                &scanner,
                &bucket,
                node.as_deref(),
                epoch,
            ),
            &body_bytes("read", &read),
        )
        .await?;
    tx.execute(
        "INSERT INTO verify_scans \
         (organisation_id, id, count_id, scanned_by, bucket, node, ciphertext, nonce, key_epoch) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        &[
            &tenant,
            &id,
            &count,
            &scanner,
            &bucket,
            &node,
            &ciphertext,
            &nonce,
            &epoch,
        ],
    )
    .await?;
    let row = tx
        .query_one(
            &format!(
                "SELECT {SCAN_COLUMNS} FROM verify_scans s \
                 WHERE s.organisation_id = $1 AND s.id = $2"
            ),
            &[&tenant, &id],
        )
        .await?;
    Opener::new(auth).open_scan(tx, &row).await
}

/// Finish an open count at `if_version`. The starter may, and anyone with `draw`; for anyone
/// else the count is not there.
pub async fn finish(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    id: &str,
    if_version: i64,
) -> Result<Count, DesignError> {
    let draws = reach(tx, auth, design).await?;
    let tenant = auth.ctx.tenant().to_string();
    let actor = auth.ctx.actor().to_string();
    let row = lock_count(tx, &tenant, &design.to_string(), id).await?;
    let mut opener = Opener::new(auth);
    let c = opener.open_count(tx, &row).await?;
    if !draws && c.started_by != actor {
        return Err(DesignError::NoSuchCount);
    }
    if c.state != "open" || c.version != if_version {
        return Err(DesignError::CountConflict {
            state: c.state,
            version: c.version,
        });
    }
    let changed = tx
        .execute(
            "UPDATE verify_counts SET state = 'finished', finished_at = now(), \
             version = version + 1 \
             WHERE organisation_id = $1 AND id = $2 AND version = $3 AND state = 'open'",
            &[&tenant, &id, &if_version],
        )
        .await?;
    if changed != 1 {
        return Err(DesignError::Refused);
    }
    let row = count_row(tx, &tenant, id).await?;
    opener.open_count(tx, &row).await
}

/// What a decision does to a finished count.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Accept,
    Dismiss,
}

/// Accept or dismiss a FINISHED count at `if_version`. Needs `draw`, and a person with it may
/// decide their own count. The decider and the time are recorded. Accepting changes nothing else
/// here: the edit itself is the accepter's, made in the client. A dismissal re-seals the note and
/// every scan's text as empty in the same transaction, so what was read is not kept.
pub async fn decide(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    id: &str,
    if_version: i64,
    verb: Verb,
) -> Result<Count, DesignError> {
    authorise(tx, auth, design, Capability::Draw).await?;
    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let row = lock_count(tx, &tenant, &design_text, id).await?;
    let mut opener = Opener::new(auth);
    let c = opener.open_count(tx, &row).await?;
    if c.state != "finished" || c.version != if_version {
        return Err(DesignError::CountConflict {
            state: c.state,
            version: c.version,
        });
    }
    let actor = auth.ctx.actor().to_string();
    let changed = match verb {
        Verb::Accept => {
            let changed = tx
                .execute(
                    "UPDATE verify_counts SET state = 'accepted', decided_by = $4, \
                     decided_at = now(), version = version + 1 \
                     WHERE organisation_id = $1 AND id = $2 AND version = $3 \
                       AND state = 'finished'",
                    &[&tenant, &id, &if_version, &actor],
                )
                .await?;
            // Not in Fathom goes to Unsorted (ADR-0094 decision 3; VER-5), and the scan's own
            // text is emptied, so what was read is held in one place.
            let rows = tx
                .query(
                    &format!(
                        "SELECT {SCAN_COLUMNS} FROM verify_scans s \
                         WHERE s.organisation_id = $1 AND s.count_id = $2 \
                           AND s.bucket = 'unknown' \
                         ORDER BY s.created_at, s.id FOR UPDATE OF s"
                    ),
                    &[&tenant, &id],
                )
                .await?;
            let mut unknown = Vec::with_capacity(rows.len());
            for row in &rows {
                let scan = opener.open_scan(tx, row).await?;
                if !scan.read.is_empty() {
                    unknown.push(scan);
                }
            }
            if !unknown.is_empty() {
                let sealer = Sealer::new(tx, auth).await?;
                let epoch = sealer.epoch();
                let moving: Vec<(String, String)> = unknown
                    .iter()
                    .map(|s| (s.id.clone(), s.read.clone()))
                    .collect();
                crate::unsorted::take_from_count(
                    tx,
                    &sealer,
                    auth,
                    &design_text,
                    id,
                    &c.scope,
                    &moving,
                )
                .await?;
                for s in &unknown {
                    let (ciphertext, nonce) = sealer
                        .seal(
                            tx,
                            &tenant,
                            &scan_aad(&tenant, &s.id, id, &s.scanned_by, "unknown", None, epoch),
                            &body_bytes("read", ""),
                        )
                        .await?;
                    tx.execute(
                        "UPDATE verify_scans SET ciphertext = $3, nonce = $4, key_epoch = $5 \
                         WHERE organisation_id = $1 AND id = $2",
                        &[&tenant, &s.id, &ciphertext, &nonce, &epoch],
                    )
                    .await?;
                }
            }
            changed
        }
        Verb::Dismiss => {
            let sealer = Sealer::new(tx, auth).await?;
            let epoch = sealer.epoch();
            let (ciphertext, nonce) = sealer
                .seal(
                    tx,
                    &tenant,
                    &count_aad(
                        &tenant,
                        id,
                        &design_text,
                        &c.scope_kind,
                        &c.scope,
                        &c.started_by,
                        epoch,
                    ),
                    &body_bytes("note", ""),
                )
                .await?;
            let changed = tx
                .execute(
                    "UPDATE verify_counts SET state = 'dismissed', decided_by = $4, \
                     decided_at = now(), version = version + 1, \
                     ciphertext = $5, nonce = $6, key_epoch = $7 \
                     WHERE organisation_id = $1 AND id = $2 AND version = $3 \
                       AND state = 'finished'",
                    &[
                        &tenant,
                        &id,
                        &if_version,
                        &actor,
                        &ciphertext,
                        &nonce,
                        &epoch,
                    ],
                )
                .await?;
            let scans = tx
                .query(
                    "SELECT id, scanned_by, bucket, node FROM verify_scans \
                     WHERE organisation_id = $1 AND count_id = $2 FOR UPDATE",
                    &[&tenant, &id],
                )
                .await?;
            for scan in &scans {
                let sid: String = scan.get(0);
                let scanned_by: String = scan.get(1);
                let bucket: String = scan.get(2);
                let node: Option<String> = scan.get(3);
                let (ciphertext, nonce) = sealer
                    .seal(
                        tx,
                        &tenant,
                        &scan_aad(
                            &tenant,
                            &sid,
                            id,
                            &scanned_by,
                            &bucket,
                            node.as_deref(),
                            epoch,
                        ),
                        &body_bytes("read", ""),
                    )
                    .await?;
                tx.execute(
                    "UPDATE verify_scans SET ciphertext = $3, nonce = $4, key_epoch = $5 \
                     WHERE organisation_id = $1 AND id = $2",
                    &[&tenant, &sid, &ciphertext, &nonce, &epoch],
                )
                .await?;
            }
            changed
        }
    };
    if changed != 1 {
        return Err(DesignError::Refused);
    }
    let row = count_row(tx, &tenant, id).await?;
    opener.open_count(tx, &row).await
}

/// `draw`: every open and finished count on the design, oldest first, and the 100 most recently
/// decided. `read` only: the counts the caller started, any state, newest 200. Neither: refused as
/// for a design that is not there.
pub async fn list(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Vec<Count>, DesignError> {
    let draws = reach(tx, auth, design).await?;
    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let rows = if draws {
        tx.query(
            &format!(
                "SELECT {COUNT_COLUMNS} FROM verify_counts c \
                 WHERE c.organisation_id = $1 AND c.design_id = $2 \
                   AND (c.state IN ('open', 'finished') \
                        OR c.id IN (SELECT d.id FROM verify_counts d \
                                    WHERE d.organisation_id = $1 AND d.design_id = $2 \
                                      AND d.state IN ('accepted', 'dismissed') \
                                    ORDER BY d.decided_at DESC, d.id DESC LIMIT $3)) \
                 ORDER BY c.created_at, c.id"
            ),
            &[&tenant, &design_text, &MAX_DECIDED_LISTED],
        )
        .await?
    } else {
        let me = auth.ctx.actor().to_string();
        let mut rows = tx
            .query(
                &format!(
                    "SELECT {COUNT_COLUMNS} FROM verify_counts c \
                     WHERE c.organisation_id = $1 AND c.design_id = $2 AND c.started_by = $3 \
                     ORDER BY c.created_at DESC, c.id DESC LIMIT $4"
                ),
                &[&tenant, &design_text, &me, &MAX_OWN_LISTED],
            )
            .await?;
        rows.reverse();
        rows
    };
    let mut opener = Opener::new(auth);
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(opener.open_count(tx, row).await?);
    }
    Ok(out)
}

/// One count with its scans, oldest first. The same visibility as [`list`]: `draw` sees any count
/// on the design, `read` only one it started; for anyone else it is not there.
pub async fn get(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    id: &str,
) -> Result<Count, DesignError> {
    let draws = reach(tx, auth, design).await?;
    let tenant = auth.ctx.tenant().to_string();
    let row = tx
        .query_opt(
            &format!(
                "SELECT {COUNT_COLUMNS} FROM verify_counts c \
                 WHERE c.organisation_id = $1 AND c.design_id = $2 AND c.id = $3"
            ),
            &[&tenant, &design.to_string(), &id],
        )
        .await?
        .ok_or(DesignError::NoSuchCount)?;
    let mut opener = Opener::new(auth);
    let mut count = opener.open_count(tx, &row).await?;
    if !draws && count.started_by != auth.ctx.actor().to_string() {
        return Err(DesignError::NoSuchCount);
    }
    let rows = tx
        .query(
            &format!(
                "SELECT {SCAN_COLUMNS} FROM verify_scans s \
                 WHERE s.organisation_id = $1 AND s.count_id = $2 \
                 ORDER BY s.created_at, s.id"
            ),
            &[&tenant, &id],
        )
        .await?;
    let mut scans = Vec::with_capacity(rows.len());
    for row in &rows {
        scans.push(opener.open_scan(tx, row).await?);
    }
    count.scans = Some(scans);
    Ok(count)
}

/// For each node, the newest `found` or `elsewhere` scan among the scans of ACCEPTED counts on this
/// design. `read` or `draw`. A scan of a count that is open, finished or dismissed counts for
/// nothing, and neither does an `unknown` or `repeat` one.
pub async fn last_verified(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Vec<Verified>, DesignError> {
    reach(tx, auth, design).await?;
    let rows = tx
        .query(
            "SELECT DISTINCT ON (s.node) s.node, \
                    (extract(epoch from s.created_at) * 1000)::bigint, s.scanned_by, \
                    (SELECT a.display_name FROM accounts a WHERE a.id = s.scanned_by) \
             FROM verify_scans s \
             JOIN verify_counts c ON c.organisation_id = s.organisation_id AND c.id = s.count_id \
             WHERE s.organisation_id = $1 AND c.design_id = $2 AND c.state = 'accepted' \
               AND s.bucket IN ('found', 'elsewhere') AND s.node IS NOT NULL \
             ORDER BY s.node, s.created_at DESC, s.id DESC",
            &[&auth.ctx.tenant().to_string(), &design.to_string()],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| Verified {
            node: r.get(0),
            at_ms: r.get(1),
            by: r.get(2),
            by_name: r.get::<_, Option<String>>(3).unwrap_or_default(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What real labels carry, written down BEFORE the check, as CLAUDE.md rule 2 asks. Each of
    /// these must be accepted as read.
    const REAL_LABELS: [&str; 10] = [
        // Cisco chassis serials.
        "FOC2145X0AB",
        "FDO21470LKQ",
        // Juniper.
        "CW0216AF0123",
        // A Dell service tag.
        "7XK9Q53",
        // A MAC address, with and without separators.
        "00:1A:2B:3C:4D:5E",
        "001A2B3C4D5E",
        // A UPC/EAN.
        "012345678905",
        // Part numbers.
        "SFP-10G-LR",
        "WS-C3850-48P",
        // A Fathom label: the address of this server's scan page, a design and a node.
        "https://fathom.example.org/scan#01JQZ0000000000000000000D1/rack:01JQZ0000000000000000000R1",
    ];

    #[test]
    fn real_labels_are_accepted() {
        for t in REAL_LABELS {
            assert_eq!(clean_read(t).unwrap(), t, "{t}");
        }
        // Prefixed and decorated as printed labels are.
        for t in [
            "S/N: FOC2145X0AB",
            "SN FDO21470LKQ",
            "PN: WS-C3850-48P",
            "J9772A#ABA",
            "DELL 7XK9Q53 EXPRESS 15642347723",
            "1234567890123456",
            "FOC2145X0AB-2",
        ] {
            assert!(clean_read(t).is_ok(), "{t}");
        }
    }

    /// The evidence that a counts-specific check exists: the gate's bare check, which corrections
    /// use, refuses a Fathom label. A ULID is 26 letters and digits, which its base64 rule reads
    /// as a key, and so is any 32-digit hex identifier. If this stops being true, `clean_read`
    /// may go back to the bare check and its comment must change.
    #[test]
    fn the_bare_check_refuses_a_fathom_label() {
        let label = REAL_LABELS[9];
        assert!(fathom_ingest::redact::looks_like_credential_bare(label));
        assert!(fathom_ingest::redact::looks_like_credential_bare(
            "0123456789ABCDEF0123456789ABCDEF"
        ));
        // And it accepts the other nine, so they are no evidence either way.
        for t in &REAL_LABELS[..9] {
            assert!(!fathom_ingest::redact::looks_like_credential_bare(t), "{t}");
        }
    }

    #[test]
    fn a_wifi_sign_in_code_is_refused_in_any_case_and_says_so() {
        for t in [
            "WIFI:T:WPA;S:closet;P:hunter2-pass;;",
            "wifi:T:WPA;S:closet;P:hunter2-pass;;",
            "Wifi:S:guest;T:nopass;;",
            "WiFi:T:WEP;S:x;P:abcde;;",
        ] {
            let e = clean_read(t).unwrap_err();
            assert!(
                matches!(&e, DesignError::CountTextRefused(w) if w.contains("Wi-Fi")),
                "{t}: {e:?}"
            );
        }
        // Only a code that STARTS so; a part number that merely holds the letters is a label.
        assert!(clean_read("WIFI-AP-6E").is_ok());
        assert!(clean_read("AP WIFI:6E").is_ok());
    }

    #[test]
    fn an_authenticator_set_up_code_is_refused_and_says_so() {
        for t in [
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP",
            "otpauth://totp/GitHub:user@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY&issuer=GitHub",
            "OTPAUTH://hotp/x?secret=JBSWY3DPEHPK3PXP&counter=1",
            "otpauth-migration://offline?data=CjEKCkhlbGxvId6tvu8SGA",
        ] {
            let e = clean_read(t).unwrap_err();
            assert!(
                matches!(&e, DesignError::CountTextRefused(w) if w.contains("authenticator")),
                "{t}: {e:?}"
            );
        }
        // A part number that only holds the letters further in is a label.
        assert!(clean_read("KIT-OTPAUTH-2").is_ok());
    }

    #[test]
    fn a_credential_in_device_syntax_is_refused() {
        for t in [
            "enable secret cisco123",
            "snmp-server community public RO",
            "username admin password 0 Cisco123!",
            "tacacs-server key 7 0822455D0A16",
            "wpa-psk Tr0ub4dor&3",
            "password: hunter2",
            "psk=Tr0ub4dor",
            "ftp://admin:s3cr3t@10.0.0.1/config",
            "$1$abc$uSdbQMFUF1x4W3MXQT2RM.",
        ] {
            assert!(
                matches!(clean_read(t), Err(DesignError::CountTextRefused(_))),
                "{t}"
            );
        }
        // A secret word does not hide behind a long value either.
        let long = format!("enable secret {}", "a1B2c3D4".repeat(8));
        assert!(matches!(
            clean_read(&long),
            Err(DesignError::CountTextRefused(_))
        ));
        let colon = format!("password:{}", "a1B2c3D4".repeat(8));
        assert!(matches!(
            clean_read(&colon),
            Err(DesignError::CountTextRefused(_))
        ));
    }

    #[test]
    fn what_was_read_is_cleaned_and_bounded() {
        assert_eq!(clean_read("  FOC2145X0AB \n").unwrap(), "FOC2145X0AB");
        assert_eq!(clean_read("a\t b\r\nc").unwrap(), "a b c");
        assert!(clean_read("").is_err());
        assert!(clean_read("   \n").is_err());
        assert!(clean_read(&"1".repeat(200)).is_ok());
        assert!(clean_read(&"1".repeat(201)).is_err());
        assert!(clean_read("a\u{202e}b").is_err(), "bidi override");
        assert!(clean_read("a\u{0}b").is_err(), "NUL");
        assert!(clean_read("a\u{7}b").is_err(), "bell");
        assert!(clean_read("a\u{200b}b").is_err(), "zero-width space");
        // Characters, not bytes, are counted.
        assert!(clean_read(&"é".repeat(200)).is_ok());
        assert!(clean_read(&"é".repeat(201)).is_err());
    }

    #[test]
    fn long_runs_are_set_aside_and_nothing_else_is_touched() {
        let run = "A1".repeat(12);
        assert_eq!(without_bare_shapes(&run), "X");
        assert_eq!(without_bare_shapes("PN-"), "PN-");
        assert_eq!(without_bare_shapes(&format!("a:{run}/z")), "a:X");
        assert_eq!(without_bare_shapes(&"b".repeat(23)), "b".repeat(23));
        assert_eq!(without_bare_shapes(&"b".repeat(24)), "X");
        assert_eq!(without_bare_shapes(&format!("{run}==")), "X==");
        assert_eq!(without_bare_shapes(""), "");
    }

    #[test]
    fn a_note_is_prose_and_goes_through_the_bare_check() {
        assert_eq!(clean_note("  second shelf \n").unwrap(), "second shelf");
        assert_eq!(clean_note("").unwrap(), "", "a note is optional");
        let prose = |n: usize| format!("{}{}", "ab ".repeat(166), "a".repeat(n));
        assert!(clean_note(&prose(2)).is_ok(), "500 characters");
        assert!(clean_note(&prose(3)).is_err(), "501 characters");
        assert!(clean_note("a\u{202e}b").is_err());
        for t in [
            "enable secret cisco123",
            "replaced the key switch in rack 4",
        ] {
            assert!(
                matches!(clean_note(t), Err(DesignError::CountTextRefused(_))),
                "{t}"
            );
        }
        assert!(clean_note("Quarterly count of IDF-2").is_ok());
    }

    #[test]
    fn a_scope_is_the_node_kind_its_scope_kind_names() {
        let u = "01JABCDEFGHJKMNPQRSTVWXYZ0";
        for (kind, prefix) in [
            ("room", "room"),
            ("rack", "rack"),
            ("store", "store"),
            ("site", "premises"),
        ] {
            let s = format!("{prefix}:{u}");
            assert_eq!(clean_scope(kind, &s).unwrap(), (kind.to_string(), s));
        }
        for (kind, scope) in [
            ("site", format!("site:{u}")),
            ("site", format!("room:{u}")),
            ("room", format!("rack:{u}")),
            ("rack", format!("room:{u}")),
            ("store", format!("stock-item:{u}")),
            ("rack", format!("Rack:{u}")),
            ("rack", format!("rack:{}", u.to_lowercase())),
            ("rack", format!("rack:{u} ")),
            ("rack", format!("rack:{}I", &u[..25])),
            ("rack", "rack:".to_string()),
            ("rack", String::new()),
            ("rack", u.to_string()),
            ("floor", format!("room:{u}")),
            ("", format!("room:{u}")),
        ] {
            assert!(clean_scope(kind, &scope).is_err(), "{kind} {scope:?}");
        }
    }

    #[test]
    fn a_bucket_and_its_node_agree() {
        let n = "chassis:01JABCDEFGHJKMNPQRSTVWXYZ0";
        for b in ["found", "elsewhere", "repeat"] {
            assert_eq!(
                clean_bucket_and_node(b, Some(n)).unwrap(),
                (b.to_string(), Some(n.to_string()))
            );
            assert!(clean_bucket_and_node(b, None).is_err(), "{b} needs a node");
        }
        assert_eq!(
            clean_bucket_and_node("unknown", None).unwrap(),
            ("unknown".to_string(), None)
        );
        assert!(clean_bucket_and_node("unknown", Some(n)).is_err());
        for bad in ["", "Found", "missing", "found ", "unsorted"] {
            assert!(clean_bucket_and_node(bad, Some(n)).is_err(), "{bad:?}");
        }
        for node in [
            "",
            "chassis:",
            "chassis:x",
            "nonsense:01JABCDEFGHJKMNPQRSTVWXYZ0",
            "chassis:01jabcdefghjkmnpqrstvwxyz0",
            "chassis:01JABCDEFGHJKMNPQRSTVWXYZ0 ",
            "01JABCDEFGHJKMNPQRSTVWXYZ0",
            // An edge's id is not a node's.
            "has-chassis:01JABCDEFGHJKMNPQRSTVWXYZ0",
        ] {
            assert!(
                clean_bucket_and_node("found", Some(node)).is_err(),
                "{node:?}"
            );
        }
        // A kind with a hyphen.
        assert!(
            clean_bucket_and_node("found", Some("stock-item:01JABCDEFGHJKMNPQRSTVWXYZ0")).is_ok()
        );
    }

    #[test]
    fn each_sealed_body_is_bound_to_its_row() {
        let c = |tenant: &str, id: &str, scope: &str, by: &str, epoch: i32| {
            count_aad(tenant, id, "d", "rack", scope, by, epoch)
        };
        let base = c("t", "1", "rack:a", "u", 1);
        assert_eq!(base, c("t", "1", "rack:a", "u", 1));
        for other in [
            c("t2", "1", "rack:a", "u", 1),
            c("t", "2", "rack:a", "u", 1),
            c("t", "1", "rack:b", "u", 1),
            c("t", "1", "rack:a", "v", 1),
            c("t", "1", "rack:a", "u", 2),
            count_aad("t", "1", "d2", "rack", "rack:a", "u", 1),
            count_aad("t", "1", "d", "room", "rack:a", "u", 1),
        ] {
            assert_ne!(base, other);
        }
        let s = |id: &str, count: &str, by: &str, bucket: &str, node: Option<&str>, epoch: i32| {
            scan_aad("t", id, count, by, bucket, node, epoch)
        };
        let base = s("1", "c", "u", "found", Some("n"), 1);
        for other in [
            s("2", "c", "u", "found", Some("n"), 1),
            s("1", "d", "u", "found", Some("n"), 1),
            s("1", "c", "v", "found", Some("n"), 1),
            s("1", "c", "u", "elsewhere", Some("n"), 1),
            s("1", "c", "u", "found", Some("m"), 1),
            s("1", "c", "u", "found", None, 1),
            s("1", "c", "u", "found", Some("n"), 2),
        ] {
            assert_ne!(base, other);
        }
        // A scan's bytes do not open as a count's: the labels differ.
        assert_ne!(
            count_aad("t", "1", "d", "rack", "n", "u", 1),
            scan_aad("t", "1", "d", "u", "rack", Some("n"), 1)
        );
    }

    #[test]
    fn the_sealed_body_holds_one_named_field() {
        assert_eq!(body_bytes("read", "x"), b"{\"read\":\"x\"}\n".to_vec());
        assert_eq!(body_bytes("note", ""), b"{\"note\":\"\"}\n".to_vec());
    }
}
