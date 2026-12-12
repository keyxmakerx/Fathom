//! **Installed engines and the trusted author list** — the database side of ADR-0044 Phase 5
//! (migration `0170`; card `research-engines-pastes`, approved 2026-12-11).
//!
//! `engine_pack.rs` is the format and the rules; this file stores packs, seals each row under the
//! site row key bound to the chain entry that wrote it, and answers two readers:
//!
//! - **Everyone signed in**, `GET /engines/dictionaries`: the enabled engines' dictionaries, which
//!   the browser hands to the redaction gate (`OP_DICT`). So what the gate knows is what the
//!   operator installed (ADR-0044 Rule 2: "a consequence to state, not a flaw"). Each pack is
//!   re-checked as it is read (framing, signature, every dictionary gate) and a row whose seal
//!   does not verify is not served.
//! - **The operator**, Admin › Engines ([`admin_router`], behind the console's own gate): every
//!   engine with its trust, version and what each platform names as secret; the trusted author
//!   keys; the sealed history.
//!
//! Every act is a site chain entry naming the engine, its version and its signer's fingerprint
//! (ADR-0044 Rule 4), written in the same transaction as the row.
//!
//! # The image's engines
//!
//! On every start the server builds the image's engines from the tree (`corpus/engines/`,
//! `corpus/dict/`) and installs any this server has never had, as `image`. An engine the image
//! installed is kept in step with the image when a newer image starts; one an operator installed
//! or removed is never touched. On a new install the image's trusted author keys
//! (`corpus/engines/trusted-authors.yaml`) are listed too, and an operator may remove them.
//!
//! # What this does not do yet
//!
//! # Pinned per design
//!
//! Every version installed is kept (`engine_versions`, migration `0171`), and a design reads with
//! the version it was first read with (`design_engine_pins`, `0172`; `engine_pins.rs` sets and
//! moves them). [`resolve`] decides what each design is served: the pinned version while it
//! keeps every secret its engine has ever named and every secret the image ships, and the version
//! in use otherwise. A paste is read and redacted with one dictionary (`fathom_ingest::ingest`),
//! so the pinned version is the gate too, and a pin never holds back redaction.
//!
//! # What this does not do yet
//!
//! - **The redaction-unproven refusal** (ADR-0044 §7): the page shows which platforms name no
//!   secret; the paste sheet does not yet refuse them, because four of the image's dictionaries
//!   name none today and refusing would stop those pastes. A follow-up, with its own card.
//! - **The catalogue and teaching corpus** stay files in the tree (ADR-0044 §5 Phase 6).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::api::{Refusal, Signed};
use crate::authority::{self, RowFacts};
use crate::chain::EntryType;
use crate::chains::{self, ChainStoreError};
use crate::client_address::ClientAddress;
use crate::crypto;
use crate::engine_pack::{self, Checked, InstallKind, PackRefused, SchemaFacts, Ticks, Trust};
use crate::grants::{self, AuthorityError};
use crate::keys::KeyRing;
use crate::sessions::{SessionError, SessionStore};

/// Who installed an engine the image brought.
pub const BY_IMAGE: &str = "image";

/// How far back Admin › Engines reads the site chain for its history.
const HISTORY_SCAN: i64 = 500;
const HISTORY_TYPES: [&str; 3] = ["engine_installed", "engine_set", "engine_author_key_set"];

/// The most packs whose check is remembered at once (see [`EngineContext::checked`]).
const CHECKED_CACHE: usize = 64;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum EngineError {
    /// The pack or the act was refused, with the sentence the operator reads. 400.
    Refused(PackRefused),
    /// The row changed since the page read it. 409.
    Conflict,
    /// No such engine or key. 400 (see `into_response`).
    NotFound,
    /// A stored row does not verify under its seal: an integrity alarm, never a permission one.
    Unverifiable(&'static str),
    /// Not an operator, a disabled one, or the operator plane's own failure: rendered exactly
    /// as every other console route renders it (`admin::AdminRefusal`).
    Operator(crate::operators::OperatorError),
    /// The request's session did not verify: rendered as every route renders it.
    Session(Refusal),
    Db(tokio_postgres::Error),
    Chain(ChainStoreError),
    Authority(AuthorityError),
}

impl core::fmt::Display for EngineError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "{why}"),
            Self::Conflict => {
                f.write_str("that changed since the page read it; reload and try again")
            }
            Self::NotFound => f.write_str("no such engine or key"),
            Self::Unverifiable(what) => write!(f, "{what} does not verify under its seal"),
            Self::Db(e) => write!(f, "database: {e}"),
            Self::Chain(e) => write!(f, "site chain: {e}"),
            Self::Authority(e) => write!(f, "site row key: {e}"),
            Self::Operator(e) => write!(f, "{e}"),
            Self::Session(_) => f.write_str("the session did not verify"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<tokio_postgres::Error> for EngineError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Db(e)
    }
}
impl From<ChainStoreError> for EngineError {
    fn from(e: ChainStoreError) -> Self {
        Self::Chain(e)
    }
}
impl From<AuthorityError> for EngineError {
    fn from(e: AuthorityError) -> Self {
        Self::Authority(e)
    }
}
impl From<crate::operators::OperatorError> for EngineError {
    fn from(e: crate::operators::OperatorError) -> Self {
        Self::Operator(e)
    }
}
impl From<deadpool_postgres::PoolError> for EngineError {
    fn from(e: deadpool_postgres::PoolError) -> Self {
        Self::Operator(crate::operators::OperatorError::Pool(e))
    }
}
impl From<Refusal> for EngineError {
    fn from(e: Refusal) -> Self {
        Self::Session(e)
    }
}
impl From<PackRefused> for EngineError {
    fn from(e: PackRefused) -> Self {
        Self::Refused(e)
    }
}

fn refused(why: impl Into<String>) -> EngineError {
    EngineError::Refused(PackRefused::Rule(why.into()))
}

// ---------------------------------------------------------------------------
// What the server knows at start
// ---------------------------------------------------------------------------

/// The schema facts every pack is checked against, the image's engines, and what the shipped
/// dictionaries name as secret (the floor no installed engine may go below).
pub struct EngineContext {
    schema: SchemaFacts,
    /// `(engine id, the pack as the tree builds it)`, every one already checked.
    image: Vec<(String, Vec<u8>)>,
    seed_authors: Vec<engine_pack::SeedAuthor>,
    /// Platform → what the image's dictionary names as secret.
    shipped: BTreeMap<String, BTreeSet<String>>,
    /// Packs already checked, by SHA-256 of their exact bytes. A check is a pure function of
    /// the bytes (framing, signature, dictionary gates), so the answer for the same bytes is the
    /// same answer; the seal of the row they were read from is still verified on every read.
    checked: Mutex<BTreeMap<[u8; 32], Arc<Checked>>>,
    /// [`short_of`]'s answers, by the dictionary's text and the floor it was held to.
    short: Mutex<BTreeMap<[u8; 32], Vec<String>>>,
}

impl EngineContext {
    /// Build the image's engines from `corpus_root` (the directory holding `corpus/` and
    /// `schema/`). A pack the tree cannot build, or one that fails its own check, is a start
    /// failure: the image would otherwise ship an engine it cannot serve.
    pub fn load(
        corpus_root: &std::path::Path,
        tree: &fathom_schema::SchemaTree,
    ) -> Result<(Self, Vec<String>), String> {
        let schema = SchemaFacts::from_tree(tree)?;
        let mut image = Vec::new();
        let mut shipped = BTreeMap::new();
        let mut warnings = Vec::new();
        for id in engine_pack::tree_engine_ids(corpus_root)? {
            let (bundle, stale) = engine_pack::build_from_tree(corpus_root, &id, &schema)?;
            if let Some(w) = stale {
                warnings.push(w);
            }
            let checked = engine_pack::check(&bundle, &schema)
                .map_err(|e| format!("corpus/engines/{id}: {e}"))?;
            for d in &checked.dictionaries {
                if shipped
                    .insert(d.platform.clone(), d.secret_shapes.clone())
                    .is_some()
                {
                    return Err(format!(
                        "{} is served by two of the image's engines",
                        d.platform
                    ));
                }
            }
            image.push((id, bundle));
        }
        let seed_authors = engine_pack::read_seed_authors(corpus_root)?;
        Ok((
            Self {
                schema,
                image,
                seed_authors,
                shipped,
                checked: Mutex::new(BTreeMap::new()),
                short: Mutex::new(BTreeMap::new()),
            },
            warnings,
        ))
    }

    /// The redaction floor: every dictionary the image ships that names a secret, for each
    /// platform no enabled engine serves (`served`; a dictionary that names fewer secrets than it
    /// must does not count as serving, see [`short_of`]). Turning an engine off or removing it must
    /// never take a secret out of the browser's gate that Fathom shipped with (ADR-0044 Rule 2),
    /// so those pastes fall back to the shipped dictionary. Returns `(image engine id, dictionary)`.
    pub fn floor(
        &self,
        served: &BTreeSet<String>,
    ) -> Result<Vec<(String, engine_pack::PlatformDict)>, EngineError> {
        let mut out = Vec::new();
        for (id, bundle) in &self.image {
            for d in &self.checked(bundle)?.dictionaries {
                if !d.secret_shapes.is_empty() && !served.contains(&d.platform) {
                    out.push((id.clone(), d.clone()));
                }
            }
        }
        Ok(out)
    }

    /// [`engine_pack::check`], remembered by the bytes' digest.
    fn checked(&self, bundle: &[u8]) -> Result<Arc<Checked>, PackRefused> {
        use sha2::{Digest, Sha256};
        let digest: [u8; 32] = Sha256::digest(bundle).into();
        if let Some(hit) = self.cache().get(&digest) {
            return Ok(Arc::clone(hit));
        }
        let checked = Arc::new(engine_pack::check(bundle, &self.schema)?);
        let mut cache = self.cache();
        if cache.len() >= CHECKED_CACHE {
            cache.clear();
        }
        cache.insert(digest, Arc::clone(&checked));
        Ok(checked)
    }

    fn short_cache(&self) -> std::sync::MutexGuard<'_, BTreeMap<[u8; 32], Vec<String>>> {
        // Like `cache`: only answers a pure function gave.
        self.short
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, BTreeMap<[u8; 32], Arc<Checked>>> {
        // A poisoned cache holds only answers a pure function gave; keep using it.
        self.checked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineState {
    Enabled,
    Disabled,
    Removed,
}

impl EngineState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Removed => "removed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "enabled" => Some(Self::Enabled),
            "disabled" => Some(Self::Disabled),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct EngineRow {
    id: String,
    state: EngineState,
    version: Option<i32>,
    highest_version: i32,
    bundle: Option<Vec<u8>>,
    sha256: Option<[u8; 32]>,
    /// The digest of every version ever installed under this id, kept through Remove.
    version_digests: BTreeMap<i32, [u8; 32]>,
    /// Who signed the last version installed, kept through Remove (`None`: unsigned).
    signer: Option<[u8; 32]>,
    /// Per platform, every shape any version under this id has named as secret.
    secret_floor: SecretShapes,
    installed_by: String,
    changed_by: String,
    changed_unix: i64,
    changed_seq: i64,
    row_version: i32,
}

type SecretShapes = BTreeMap<String, BTreeSet<String>>;

const ENGINE_COLUMNS: &str = "engine_id, state, version, highest_version, bundle, bundle_sha256, \
     signer_fpr, installed_by, changed_by, extract(epoch FROM changed_at)::bigint, changed_seq, \
     row_version, secret_floor, version_digests, row_seal";

/// `secret_floor` as stored: one `platform<TAB>shape` per line, sorted.
fn floor_text(floor: &SecretShapes) -> String {
    floor
        .iter()
        .flat_map(|(p, shapes)| shapes.iter().map(move |s| format!("{p}\t{s}\n")))
        .collect()
}

fn floor_parse(text: &str) -> Result<SecretShapes, EngineError> {
    let mut out = SecretShapes::new();
    for line in text.lines() {
        let (p, shape) = line
            .split_once('\t')
            .ok_or(EngineError::Unverifiable("engines.secret_floor"))?;
        out.entry(p.to_owned())
            .or_default()
            .insert(shape.to_owned());
    }
    Ok(out)
}

/// `version_digests` as stored: one `version<TAB>hex` per line, by version.
fn digests_text(d: &BTreeMap<i32, [u8; 32]>) -> String {
    d.iter()
        .map(|(v, h)| format!("{v}\t{}\n", crypto::hex(h)))
        .collect()
}

fn digests_parse(text: &str) -> Result<BTreeMap<i32, [u8; 32]>, EngineError> {
    let bad = || EngineError::Unverifiable("engines.version_digests");
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let (v, h) = line.split_once('\t').ok_or_else(bad)?;
        let v: i32 = v.parse().map_err(|_| bad())?;
        let h: [u8; 32] = crypto::unhex(h)
            .and_then(|b| b.try_into().ok())
            .ok_or_else(bad)?;
        out.insert(v, h);
    }
    Ok(out)
}

/// `a` with everything `b` names added.
fn floor_union(mut a: SecretShapes, b: &SecretShapes) -> SecretShapes {
    for (p, shapes) in b {
        a.entry(p.clone())
            .or_default()
            .extend(shapes.iter().cloned());
    }
    a
}

/// What a checked pack names as secret, per platform.
fn shapes_of(c: &Checked) -> SecretShapes {
    c.dictionaries
        .iter()
        .map(|d| (d.platform.clone(), d.secret_shapes.clone()))
        .collect()
}

fn opt_hex(b: Option<&[u8; 32]>) -> Json {
    b.map_or(Json::Null, |b| Json::Str(crypto::hex(b)))
}

impl EngineRow {
    fn from_row(row: &tokio_postgres::Row) -> Result<(Self, Vec<u8>), EngineError> {
        let fixed =
            |v: Option<Vec<u8>>, what: &'static str| -> Result<Option<[u8; 32]>, EngineError> {
                v.map(|b| b.try_into().map_err(|_| EngineError::Unverifiable(what)))
                    .transpose()
            };
        Ok((
            Self {
                id: row.get(0),
                state: EngineState::parse(row.get::<_, &str>(1))
                    .ok_or(EngineError::Unverifiable("engines.state"))?,
                version: row.get(2),
                highest_version: row.get(3),
                bundle: row.get(4),
                sha256: fixed(row.get(5), "engines.bundle_sha256")?,
                signer: fixed(row.get(6), "engines.signer_fpr")?,
                secret_floor: floor_parse(row.get::<_, &str>(12))?,
                version_digests: digests_parse(row.get::<_, &str>(13))?,
                installed_by: row.get(7),
                changed_by: row.get(8),
                changed_unix: row.get(9),
                changed_seq: row.get(10),
                row_version: row.get(11),
            },
            row.get(14),
        ))
    }

    /// The row's own fields, canonical. The bundle is bound by its digest, which is itself
    /// checked against the bytes on every read.
    fn state_bytes(&self) -> Vec<u8> {
        let mut m = BTreeMap::new();
        m.insert("engine".into(), Json::Str(self.id.clone()));
        m.insert("state".into(), Json::Str(self.state.as_str().into()));
        m.insert(
            "version".into(),
            self.version.map_or(Json::Null, |v| Json::Int(v.into())),
        );
        m.insert(
            "highest_version".into(),
            Json::Int(self.highest_version.into()),
        );
        m.insert("sha256".into(), opt_hex(self.sha256.as_ref()));
        m.insert("signer".into(), opt_hex(self.signer.as_ref()));
        m.insert(
            "version_digests".into(),
            Json::Str(digests_text(&self.version_digests)),
        );
        m.insert(
            "secret_floor".into(),
            Json::Str(floor_text(&self.secret_floor)),
        );
        m.insert("installed_by".into(), Json::Str(self.installed_by.clone()));
        m.insert("changed_by".into(), Json::Str(self.changed_by.clone()));
        Json::Obj(m).to_canonical_bytes()
    }

    async fn seal(&self, tx: &Transaction<'_>, ring: &KeyRing) -> Result<[u8; 32], EngineError> {
        let key = grants::site_row_key(tx, ring).await?;
        Ok(authority::row_seal(
            &key,
            &RowFacts {
                table: "engines",
                row_id: &self.id,
                chain_seq: self.changed_seq,
                row_version: self.row_version,
                row_state: &self.state_bytes(),
            },
        ))
    }

    /// Whether the stored bundle is the one the sealed digest names.
    fn bundle_matches(&self) -> bool {
        use sha2::{Digest, Sha256};
        match (&self.bundle, &self.sha256) {
            (Some(b), Some(d)) => crypto::ct_eq(&Sha256::digest(b), d),
            (None, None) => true,
            _ => false,
        }
    }

    async fn write(
        &self,
        tx: &Transaction<'_>,
        ring: &KeyRing,
        insert: bool,
    ) -> Result<(), EngineError> {
        let seal = self.seal(tx, ring).await?.to_vec();
        let sha = self.sha256.map(|d| d.to_vec());
        let signer = self.signer.map(|d| d.to_vec());
        let floor = floor_text(&self.secret_floor);
        let digests = digests_text(&self.version_digests);
        let changed = if insert {
            tx.execute(
                "INSERT INTO engines (engine_id, state, version, highest_version, bundle, \
                     bundle_sha256, signer_fpr, installed_by, changed_by, changed_seq, \
                     row_version, row_seal, secret_floor, version_digests) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
                 ON CONFLICT (engine_id) DO NOTHING",
                &[
                    &self.id,
                    &self.state.as_str(),
                    &self.version,
                    &self.highest_version,
                    &self.bundle,
                    &sha,
                    &signer,
                    &self.installed_by,
                    &self.changed_by,
                    &self.changed_seq,
                    &self.row_version,
                    &seal,
                    &floor,
                    &digests,
                ],
            )
            .await?
        } else {
            tx.execute(
                "UPDATE engines SET state = $2, version = $3, highest_version = $4, bundle = $5, \
                     bundle_sha256 = $6, signer_fpr = $7, installed_by = $8, changed_by = $9, \
                     changed_at = now(), changed_seq = $10, row_version = $11, row_seal = $12, \
                     secret_floor = $13, version_digests = $14 \
                 WHERE engine_id = $1 AND row_version = $11 - 1",
                &[
                    &self.id,
                    &self.state.as_str(),
                    &self.version,
                    &self.highest_version,
                    &self.bundle,
                    &sha,
                    &signer,
                    &self.installed_by,
                    &self.changed_by,
                    &self.changed_seq,
                    &self.row_version,
                    &seal,
                    &floor,
                    &digests,
                ],
            )
            .await?
        };
        if changed != 1 {
            return Err(EngineError::Conflict);
        }
        Ok(())
    }
}

/// Every engine row, each with whether it verifies (seal and bundle digest).
async fn read_rows(
    tx: &Transaction<'_>,
    ring: &KeyRing,
) -> Result<Vec<(EngineRow, bool)>, EngineError> {
    let rows = tx
        .query(
            &format!("SELECT {ENGINE_COLUMNS} FROM engines ORDER BY engine_id"),
            &[],
        )
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let (r, stored) = EngineRow::from_row(row)?;
        let ok = crypto::ct_eq(&r.seal(tx, ring).await?, &stored) && r.bundle_matches();
        if !ok {
            tracing::error!(engine = %r.id, "an engines row does not verify under its seal; it is not served");
        }
        out.push((r, ok));
    }
    Ok(out)
}

/// One engine row, locked for an act, refused unless it verifies.
async fn read_row_for_update(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    id: &str,
) -> Result<Option<EngineRow>, EngineError> {
    let Some(row) = tx
        .query_opt(
            &format!("SELECT {ENGINE_COLUMNS} FROM engines WHERE engine_id = $1 FOR UPDATE"),
            &[&id],
        )
        .await?
    else {
        return Ok(None);
    };
    let (r, stored) = EngineRow::from_row(&row)?;
    if !crypto::ct_eq(&r.seal(tx, ring).await?, &stored) || !r.bundle_matches() {
        return Err(EngineError::Unverifiable("engines row"));
    }
    Ok(Some(r))
}

#[derive(Clone, Debug)]
struct AuthorKey {
    fingerprint: [u8; 32],
    public_key: Vec<u8>,
    name: String,
    added_by: String,
    added_unix: i64,
    added_seq: i64,
}

impl AuthorKey {
    fn state_bytes(&self) -> Vec<u8> {
        let mut m = BTreeMap::new();
        m.insert(
            "fingerprint".into(),
            Json::Str(crypto::hex(&self.fingerprint)),
        );
        m.insert(
            "public_key".into(),
            Json::Str(crypto::hex(&self.public_key)),
        );
        m.insert("name".into(), Json::Str(self.name.clone()));
        m.insert("added_by".into(), Json::Str(self.added_by.clone()));
        Json::Obj(m).to_canonical_bytes()
    }

    async fn seal(&self, tx: &Transaction<'_>, ring: &KeyRing) -> Result<[u8; 32], EngineError> {
        let key = grants::site_row_key(tx, ring).await?;
        Ok(authority::row_seal(
            &key,
            &RowFacts {
                table: "engine_author_keys",
                row_id: &crypto::hex(&self.fingerprint),
                chain_seq: self.added_seq,
                row_version: 1,
                row_state: &self.state_bytes(),
            },
        ))
    }
}

/// The trusted author keys that verify. A key row that does not is left out, so it vouches for
/// nothing, and logged as the alarm it is.
async fn read_keys(tx: &Transaction<'_>, ring: &KeyRing) -> Result<Vec<AuthorKey>, EngineError> {
    let rows = tx
        .query(
            "SELECT fingerprint, public_key, name, added_by, \
                 extract(epoch FROM added_at)::bigint, added_seq, row_seal \
             FROM engine_author_keys ORDER BY name, fingerprint",
            &[],
        )
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let fpr: Vec<u8> = row.get(0);
        let Ok(fingerprint) = <[u8; 32]>::try_from(fpr.as_slice()) else {
            continue;
        };
        let key = AuthorKey {
            fingerprint,
            public_key: row.get(1),
            name: row.get(2),
            added_by: row.get(3),
            added_unix: row.get(4),
            added_seq: row.get(5),
        };
        let stored: Vec<u8> = row.get(6);
        let ok = crypto::ct_eq(&key.seal(tx, ring).await?, &stored)
            && authority::key_fingerprint(&key.public_key) == key.fingerprint;
        if ok {
            out.push(key);
        } else {
            tracing::error!(
                fingerprint = %crypto::hex(&fingerprint),
                "a trusted author key row does not verify under its seal; it vouches for nothing"
            );
        }
    }
    Ok(out)
}

fn trusted_map(keys: &[AuthorKey]) -> BTreeMap<[u8; 32], String> {
    keys.iter()
        .map(|k| (k.fingerprint, k.name.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// Acts. The caller holds operator custody (or is the image seeding on start).
// ---------------------------------------------------------------------------

fn kind_word(kind: InstallKind) -> &'static str {
    match kind {
        InstallKind::New => "new",
        InstallKind::Upgrade { .. } => "upgrade",
        InstallKind::Downgrade { .. } => "downgrade",
        InstallKind::Reinstall => "reinstall",
    }
}

/// The platforms each OTHER enabled engine serves, from rows that verify.
async fn platforms_served_elsewhere(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    ctx: &EngineContext,
    except: &str,
) -> Result<BTreeMap<String, String>, EngineError> {
    let mut served = BTreeMap::new();
    for (row, ok) in read_rows(tx, ring).await? {
        if !ok || row.id == except || row.state != EngineState::Enabled {
            continue;
        }
        if let Some(Ok(c)) = row.bundle.as_deref().map(|b| ctx.checked(b)) {
            for d in &c.dictionaries {
                served.insert(d.platform.clone(), row.id.clone());
            }
        }
    }
    Ok(served)
}

fn clash(checked: &Checked, served: &BTreeMap<String, String>) -> Option<String> {
    checked
        .dictionaries
        .iter()
        .find_map(|d| {
            served
                .get(&d.platform)
                .map(|other| (d.platform.clone(), other.clone()))
        })
        .map(|(platform, other)| {
            format!("the {other} engine already serves {platform}; disable it first")
        })
}

/// What an install did, for the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallOutcome {
    pub engine: String,
    pub version: i32,
    pub kind: &'static str,
    pub state: EngineState,
    /// Why a new engine came in disabled: another enabled engine serves one of its platforms.
    pub note: Option<String>,
}

/// A row as the install rule reads it. Its floor is what any version under this id has named as
/// secret, plus the installed version's own shapes from its (re-checked) pack, in case the row
/// predates its floor.
fn installed_of(ctx: &EngineContext, r: &EngineRow) -> Result<engine_pack::Installed, EngineError> {
    let current_shapes = match r.bundle.as_deref() {
        Some(b) => shapes_of(&*ctx.checked(b)?),
        None => SecretShapes::new(),
    };
    Ok(engine_pack::Installed {
        version: r.version,
        highest_version: r.highest_version,
        sha256: r.sha256,
        digests: r.version_digests.clone(),
        signer: r.signer,
        secret_shapes: floor_union(r.secret_floor.clone(), &current_shapes),
    })
}

/// Install a pack, or refuse it. `by` is the operator's id, or [`BY_IMAGE`].
pub async fn install(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    ctx: &EngineContext,
    by: &str,
    bundle: &[u8],
    ticks: Ticks,
) -> Result<InstallOutcome, EngineError> {
    let checked = ctx.checked(bundle)?;
    let id = checked.manifest.id.clone();
    let current = read_row_for_update(tx, ring, &id).await?;
    let installed = current.as_ref().map(|r| installed_of(ctx, r)).transpose()?;
    let kind = engine_pack::install_kind(&checked, installed.as_ref(), &ctx.shipped, ticks)?;

    // An upgrade keeps the engine's state; anything new comes in enabled unless another enabled
    // engine already serves one of its platforms.
    let served = platforms_served_elsewhere(tx, ring, ctx, &id).await?;
    let conflict = clash(&checked, &served);
    let keep = current
        .as_ref()
        .map(|r| r.state)
        .filter(|s| *s != EngineState::Removed);
    let state = match (keep, &conflict) {
        (Some(EngineState::Disabled), _) | (_, Some(_)) => EngineState::Disabled,
        _ => EngineState::Enabled,
    };
    record_install(
        tx,
        ring,
        deployment,
        by,
        &checked,
        bundle,
        kind,
        state,
        current.as_ref(),
    )
    .await?;
    Ok(InstallOutcome {
        engine: id,
        version: checked.manifest.version,
        kind: kind_word(kind),
        state,
        note: if state == EngineState::Disabled && keep != Some(EngineState::Disabled) {
            conflict
        } else {
            None
        },
    })
}

/// The chain entry and the row an install writes, in the caller's transaction: shared by an
/// operator's install and the image keeping its own engines in step.
#[allow(clippy::too_many_arguments)]
async fn record_install(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    by: &str,
    checked: &Checked,
    bundle: &[u8],
    kind: InstallKind,
    state: EngineState,
    current: Option<&EngineRow>,
) -> Result<(), EngineError> {
    let id = &checked.manifest.id;
    let version = checked.manifest.version;
    let from = match kind {
        InstallKind::Upgrade { from } | InstallKind::Downgrade { from } => Json::Int(from.into()),
        _ => Json::Null,
    };
    let fingerprint = checked.signer.as_ref().map(|s| s.fingerprint);
    let appended = chains::append_site(
        tx,
        ring,
        deployment,
        EntryType::EngineInstalled,
        &grants::entry_metadata(
            EntryType::EngineInstalled,
            &[
                ("engine", Json::Str(id.clone())),
                ("version", Json::Int(version.into())),
                ("kind", Json::Str(kind_word(kind).into())),
                ("from", from),
                ("sha256", Json::Str(crypto::hex(&checked.sha256))),
                ("fingerprint", opt_hex(fingerprint.as_ref())),
                ("state", Json::Str(state.as_str().into())),
                ("by", Json::Str(by.to_owned())),
            ],
        ),
    )
    .await?;
    let row = EngineRow {
        id: id.clone(),
        state,
        version: Some(version),
        highest_version: current.map_or(version, |r| r.highest_version.max(version)),
        bundle: Some(bundle.to_vec()),
        sha256: Some(checked.sha256),
        version_digests: {
            let mut d = current
                .map(|r| r.version_digests.clone())
                .unwrap_or_default();
            d.insert(version, checked.sha256);
            d
        },
        signer: fingerprint,
        secret_floor: floor_union(
            current.map(|r| r.secret_floor.clone()).unwrap_or_default(),
            &shapes_of(checked),
        ),
        installed_by: by.to_owned(),
        changed_by: by.to_owned(),
        changed_unix: crypto::now_unix(),
        changed_seq: appended.seq,
        row_version: current.map_or(1, |r| r.row_version + 1),
    };
    row.write(tx, ring, current.is_none()).await?;
    // Kept for a design that reads with it. A version number used here only ever comes back
    // byte for byte (`version_digests`), so a row already kept is this one.
    tx.execute(
        "INSERT INTO engine_versions (engine_id, version, bundle, bundle_sha256) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (engine_id, version) DO NOTHING",
        &[id, &version, &bundle, &checked.sha256.as_slice()],
    )
    .await?;
    Ok(())
}

/// Enable, disable or remove an engine. `if_version` is the row version the page read.
#[allow(clippy::too_many_arguments)]
pub async fn set_state(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    ctx: &EngineContext,
    by: &str,
    id: &str,
    state: EngineState,
    if_version: i32,
) -> Result<(), EngineError> {
    let current = read_row_for_update(tx, ring, id)
        .await?
        .ok_or(EngineError::NotFound)?;
    if current.row_version != if_version {
        return Err(EngineError::Conflict);
    }
    if current.state == EngineState::Removed {
        return Err(refused(
            "that engine was removed; install it again to bring it back",
        ));
    }
    if current.state == state {
        return Ok(());
    }
    if state == EngineState::Enabled {
        let bundle = current.bundle.as_deref().ok_or(EngineError::Conflict)?;
        // Re-checked before it is served again: framing, signature and every gate.
        let checked = ctx.checked(bundle)?;
        // The image may have grown since this was installed: Enable is held to the rule an
        // install is, against what ships now and what this id has ever named.
        engine_pack::must_grow(
            &checked.dictionaries,
            &ctx.shipped,
            Some(&current.secret_floor),
        )?;
        let served = platforms_served_elsewhere(tx, ring, ctx, id).await?;
        if let Some(why) = clash(&checked, &served) {
            return Err(refused(why));
        }
    }
    let appended = chains::append_site(
        tx,
        ring,
        deployment,
        EntryType::EngineSet,
        &grants::entry_metadata(
            EntryType::EngineSet,
            &[
                ("engine", Json::Str(id.to_owned())),
                (
                    "version",
                    current.version.map_or(Json::Null, |v| Json::Int(v.into())),
                ),
                ("state", Json::Str(state.as_str().into())),
                ("by", Json::Str(by.to_owned())),
            ],
        ),
    )
    .await?;
    let removed = state == EngineState::Removed;
    let row = EngineRow {
        state,
        version: if removed { None } else { current.version },
        bundle: if removed {
            None
        } else {
            current.bundle.clone()
        },
        sha256: if removed { None } else { current.sha256 },
        // `signer`, `version_digests` and `secret_floor` come through Remove unchanged: removing
        // an engine must not reset whose it is, which bytes each version had, or what it named
        // as secret, or Remove then install would skip the rule.
        changed_by: by.to_owned(),
        changed_seq: appended.seq,
        row_version: current.row_version + 1,
        ..current
    };
    row.write(tx, ring, false).await
}

/// The pack exactly as it was installed, for Export, with its version.
pub async fn export(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    id: &str,
) -> Result<(Vec<u8>, i32), EngineError> {
    let row = read_rows(tx, ring)
        .await?
        .into_iter()
        .find(|(r, _)| r.id == id)
        .ok_or(EngineError::NotFound)?;
    if !row.1 {
        return Err(EngineError::Unverifiable("engines row"));
    }
    match (row.0.bundle, row.0.version) {
        (Some(b), Some(v)) => Ok((b, v)),
        _ => Err(EngineError::NotFound),
    }
}

/// Add a key to the trusted author list. `typed` is the public key as the operator pasted it.
pub async fn trust_key(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    by: &str,
    name: &str,
    typed: &str,
) -> Result<[u8; 32], EngineError> {
    let name = name.trim();
    if !engine_pack::line_ok(name, 80) {
        return Err(refused("give the key a name of 1 to 80 characters"));
    }
    let public_key = engine_pack::parse_public_key(typed).ok_or_else(|| {
        refused(
            "that is not a P-256 public key: paste the 130 hex characters `fathom-server engine \
             keygen` printed, starting 04",
        )
    })?;
    let fingerprint = authority::key_fingerprint(&public_key);
    let exists = tx
        .query_opt(
            "SELECT 1 FROM engine_author_keys WHERE fingerprint = $1",
            &[&fingerprint.as_slice()],
        )
        .await?
        .is_some();
    if exists {
        return Err(refused("that key is already on the list"));
    }
    let appended = chains::append_site(
        tx,
        ring,
        deployment,
        EntryType::EngineAuthorKeySet,
        &grants::entry_metadata(
            EntryType::EngineAuthorKeySet,
            &[
                ("fingerprint", Json::Str(crypto::hex(&fingerprint))),
                ("added", Json::Bool(true)),
                ("by", Json::Str(by.to_owned())),
            ],
        ),
    )
    .await?;
    let key = AuthorKey {
        fingerprint,
        public_key: public_key.to_vec(),
        name: name.to_owned(),
        added_by: by.to_owned(),
        added_unix: crypto::now_unix(),
        added_seq: appended.seq,
    };
    let seal = key.seal(tx, ring).await?.to_vec();
    tx.execute(
        "INSERT INTO engine_author_keys (fingerprint, public_key, name, added_by, added_seq, \
             row_seal) VALUES ($1, $2, $3, $4, $5, $6)",
        &[
            &key.fingerprint.as_slice(),
            &key.public_key,
            &key.name,
            &key.added_by,
            &key.added_seq,
            &seal,
        ],
    )
    .await?;
    Ok(fingerprint)
}

/// Remove a key from the trusted author list. What it signed becomes unvouched at once.
pub async fn untrust_key(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    by: &str,
    fingerprint_hex: &str,
) -> Result<(), EngineError> {
    let fingerprint: [u8; 32] = crypto::unhex(fingerprint_hex)
        .and_then(|b| b.try_into().ok())
        .ok_or(EngineError::NotFound)?;
    let gone = tx
        .execute(
            "DELETE FROM engine_author_keys WHERE fingerprint = $1",
            &[&fingerprint.as_slice()],
        )
        .await?;
    if gone != 1 {
        return Err(EngineError::NotFound);
    }
    chains::append_site(
        tx,
        ring,
        deployment,
        EntryType::EngineAuthorKeySet,
        &grants::entry_metadata(
            EntryType::EngineAuthorKeySet,
            &[
                ("fingerprint", Json::Str(crypto::hex(&fingerprint))),
                ("added", Json::Bool(false)),
                ("by", Json::Str(by.to_owned())),
            ],
        ),
    )
    .await?;
    Ok(())
}

/// Bring the image's engines in on start (see the module header). Runs in the caller's
/// transaction, which holds operator custody. Returns one line per thing it did, for the log.
pub async fn seed_from_image(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    ctx: &EngineContext,
) -> Result<Vec<String>, EngineError> {
    let mut did = Vec::new();
    let first_run = tx
        .query_one("SELECT count(*) FROM engines", &[])
        .await?
        .get::<_, i64>(0)
        == 0;
    for (id, bundle) in &ctx.image {
        let current = read_row_for_update(tx, ring, id).await?;
        match current {
            None => {
                let out = install(tx, ring, deployment, ctx, BY_IMAGE, bundle, Ticks::NONE).await?;
                did.push(format!(
                    "installed {id} version {} ({})",
                    out.version,
                    out.state.as_str()
                ));
            }
            // Kept in step with the image only while the image is what installed it, and never
            // backwards: an operator's install or removal is theirs.
            Some(row)
                if row.installed_by == BY_IMAGE
                    && row.state != EngineState::Removed
                    && row.bundle.as_deref() != Some(bundle.as_slice()) =>
            {
                let checked = ctx.checked(bundle)?;
                let version = checked.manifest.version;
                // Held to the rule an operator's install is, with no ticks: never backwards,
                // never new contents under a version number already used, never another signer,
                // and never fewer secrets than this id has named.
                let kind = match engine_pack::install_kind(
                    &checked,
                    Some(&installed_of(ctx, &row)?),
                    &ctx.shipped,
                    Ticks::NONE,
                ) {
                    Ok(kind @ InstallKind::Upgrade { .. }) => kind,
                    Ok(_) => continue,
                    Err(why) => {
                        did.push(format!("kept {id}: {why}"));
                        continue;
                    }
                };
                record_install(
                    tx,
                    ring,
                    deployment,
                    BY_IMAGE,
                    &checked,
                    bundle,
                    kind,
                    row.state,
                    Some(&row),
                )
                .await?;
                did.push(format!("updated {id} to the image's version {version}"));
            }
            Some(_) => {}
        }
    }
    if first_run {
        for author in &ctx.seed_authors {
            match trust_key(
                tx,
                ring,
                deployment,
                BY_IMAGE,
                &author.name,
                &crypto::hex(&author.public_key),
            )
            .await
            {
                Ok(fpr) => did.push(format!(
                    "listed {} as a trusted author ({})",
                    author.name,
                    engine_pack::fingerprint_words(&fpr)
                )),
                Err(EngineError::Refused(_)) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(did)
}

/// [`seed_from_image`] in its own transaction under operator custody, for `main.rs` on start.
pub async fn seed_on_start(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
    deployment: &str,
    ctx: &EngineContext,
) -> Result<Vec<String>, String> {
    let run = async {
        let mut client = pool.get().await?;
        let tx = client.transaction().await?;
        crate::operators::enter_operator_custody(&tx).await?;
        let did = seed_from_image(&tx, ring, deployment, ctx).await?;
        crate::operators::leave_custody(&tx).await?;
        tx.commit().await?;
        Ok::<_, EngineError>(did)
    };
    run.await.map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

fn trust_json(m: &mut BTreeMap<String, Json>, trust: &Trust) {
    m.insert("trust".into(), Json::Str(trust.word().into()));
    let (author, fpr) = match trust {
        Trust::Vouched {
            author,
            fingerprint,
        } => (Json::Str(author.clone()), Some(fingerprint)),
        Trust::UnvouchedSigned { fingerprint } => (Json::Null, Some(fingerprint)),
        Trust::Unsigned => (Json::Null, None),
    };
    m.insert("author".into(), author);
    m.insert(
        "fingerprint".into(),
        fpr.map_or(Json::Null, |f| Json::Str(engine_pack::fingerprint_words(f))),
    );
}

/// `GET /engines/dictionaries`' answer: every enabled engine that verifies, and its
/// dictionaries, sorted by platform.
/// One dictionary as the browser's gate takes it. `floor` marks a shipped dictionary served
/// because no enabled engine covers its platform (see [`EngineContext::floor`]).
fn dictionary_json(d: &engine_pack::PlatformDict, engine: &str, floor: bool) -> Json {
    let mut m = BTreeMap::new();
    m.insert("platform".into(), Json::Str(d.platform.clone()));
    m.insert("engine".into(), Json::Str(engine.to_owned()));
    m.insert("floor".into(), Json::Bool(floor));
    m.insert(
        "files".into(),
        Json::Arr(
            d.files
                .iter()
                .map(|(name, source)| {
                    let mut f = BTreeMap::new();
                    f.insert("name".into(), Json::Str(name.clone()));
                    f.insert("source".into(), Json::Str(source.clone()));
                    Json::Obj(f)
                })
                .collect(),
        ),
    );
    Json::Obj(m)
}

/// What a dictionary of `row`'s pack leaves out of what it must name as secret: what the image
/// ships for its platform and what this id has ever named. Installs, Enable and the image are all
/// held to this already; serving checks it again, so a dictionary that falls short is never what
/// guards its platform: it is left out, and the shipped one (the floor) guards it instead.
fn short_of(ctx: &EngineContext, row: &EngineRow, d: &engine_pack::PlatformDict) -> Vec<String> {
    use sha2::{Digest, Sha256};
    // Remembered by the dictionary's own text and what it is held to: the answer is a pure
    // function of the two, and serving asks it on every page load.
    let mut h = Sha256::new();
    for (name, text) in &d.files {
        h.update(name.as_bytes());
        h.update([0]);
        h.update(text.as_bytes());
        h.update([0]);
    }
    h.update(floor_text(&row.secret_floor).as_bytes());
    let key: [u8; 32] = h.finalize().into();
    if let Some(hit) = ctx.short_cache().get(&key) {
        return hit.clone();
    }
    let missing = engine_pack::secrets_missing(d, &ctx.shipped, Some(&row.secret_floor));
    let mut cache = ctx.short_cache();
    if cache.len() >= CHECKED_CACHE {
        cache.clear();
    }
    cache.insert(key, missing.clone());
    missing
}

/// How one engine stands for one design: the version it is served, and why that one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hold {
    /// No pin: the version in use (and no design asked, or this design never read with it).
    Unpinned,
    /// Pinned to the version in use.
    Current(i32),
    /// Pinned to an older kept version, which is what this design is served.
    Held(i32),
    /// Pinned to a version it is not served, and why: the version in use is served instead.
    Moved { from: i32, why: String },
}

/// One enabled engine as a design is served it.
#[derive(Clone)]
pub struct Resolved {
    row: EngineRow,
    /// The version in use.
    pub current: Arc<Checked>,
    /// What this design reads with: `current`, or the version it is held to.
    pub served: Arc<Checked>,
    pub hold: Hold,
}

impl Resolved {
    pub fn engine(&self) -> &str {
        &self.row.id
    }
}

/// A kept version's pack, if it may still be served to a design pinned to it: kept, the bytes
/// the sealed row's `version_digests` names, passing every check, reading the same platforms as
/// the version in use, older than it, and destroying every secret the engine has ever named and
/// the image ships ([`short_of`], the rule serving already holds every dictionary to). `Err`
/// says, in a sentence for the design's people, why the version in use is served instead.
async fn hold(
    tx: &Transaction<'_>,
    ctx: &EngineContext,
    row: &EngineRow,
    current: &Checked,
    version: i32,
) -> Result<Result<Arc<Checked>, String>, EngineError> {
    use sha2::{Digest, Sha256};
    let in_use = current.manifest.version;
    if version > in_use {
        return Ok(Err(format!(
            "the operator set this engine back to version {in_use}"
        )));
    }
    let Some(found) = tx
        .query_opt(
            "SELECT bundle FROM engine_versions WHERE engine_id = $1 AND version = $2",
            &[&row.id, &version],
        )
        .await?
    else {
        return Ok(Err(format!("version {version} is no longer kept")));
    };
    let bundle: Vec<u8> = found.get(0);
    let named = row.version_digests.get(&version);
    if !named.is_some_and(|d| crypto::ct_eq(&Sha256::digest(&bundle), d)) {
        tracing::error!(engine = %row.id, version, "a kept engine version is not the one its sealed row names; it is not served");
        return Ok(Err(format!(
            "the kept copy of version {version} is not the one installed"
        )));
    }
    let old = match ctx.checked(&bundle) {
        Ok(c) => c,
        Err(e) => {
            return Ok(Err(format!(
                "version {version} no longer passes its check: {e}"
            )))
        }
    };
    let platforms = |c: &Checked| -> BTreeSet<String> {
        c.dictionaries.iter().map(|d| d.platform.clone()).collect()
    };
    if platforms(&old) != platforms(current) {
        return Ok(Err(format!(
            "version {in_use} reads other platforms than version {version}"
        )));
    }
    if old
        .dictionaries
        .iter()
        .any(|d| !short_of(ctx, row, d).is_empty())
    {
        return Ok(Err(format!(
            "version {in_use} destroys secrets version {version} does not, and a design never \
             redacts less than the newest"
        )));
    }
    Ok(Ok(old))
}

/// Every enabled engine that verifies, and the version each is served to a design with these
/// `pins` (engine → version; empty for no design). Sorted by engine id.
pub async fn resolve(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    ctx: &EngineContext,
    pins: &BTreeMap<String, i32>,
) -> Result<Vec<Resolved>, EngineError> {
    let mut out = Vec::new();
    for (row, ok) in read_rows(tx, ring).await? {
        if !ok || row.state != EngineState::Enabled {
            continue;
        }
        let Some(bundle) = row.bundle.as_deref() else {
            continue;
        };
        let current = match ctx.checked(bundle) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(engine = %row.id, error = %e, "an installed engine no longer passes its check; it is not served");
                continue;
            }
        };
        let in_use = current.manifest.version;
        let (served, hold_is) = match pins.get(&row.id).copied() {
            None => (Arc::clone(&current), Hold::Unpinned),
            Some(v) if v == in_use => (Arc::clone(&current), Hold::Current(v)),
            Some(v) => match hold(tx, ctx, &row, &current, v).await? {
                Ok(old) => (old, Hold::Held(v)),
                Err(why) => (Arc::clone(&current), Hold::Moved { from: v, why }),
            },
        };
        out.push(Resolved {
            row,
            current,
            served,
            hold: hold_is,
        });
    }
    Ok(out)
}

/// At most this many statements are named each way in an upgrade offer; the rest are counted.
const OFFER_NAMED: usize = 12;

/// What reading with the version in use would change for a design held to an older one, by
/// statement: what it reads that the older does not, and the other way. Both are
/// dictionary-to-dictionary (raw configs are not kept to read again). Every statement is shown
/// only as plain words, never with a character the browser could take as markup or a control.
fn offer_json(old: &Checked, new: &Checked) -> Json {
    let paths = |c: &Checked| -> BTreeSet<String> {
        c.dictionaries
            .iter()
            .flat_map(|d| {
                d.compiled
                    .entry_paths()
                    .into_iter()
                    .map(move |p| format!("{}: {p}", d.platform))
            })
            .collect()
    };
    let (was, now) = (paths(old), paths(new));
    let named = |set: Vec<&String>| -> Json {
        let mut m = BTreeMap::new();
        m.insert("count".into(), Json::Int(set.len() as i64));
        m.insert(
            "named".into(),
            Json::Arr(
                set.into_iter()
                    .filter(|p| !p.chars().any(crate::field_defs::is_unsafe_char))
                    .take(OFFER_NAMED)
                    .map(|p| Json::Str(p.clone()))
                    .collect(),
            ),
        );
        Json::Obj(m)
    };
    let mut m = BTreeMap::new();
    m.insert("reads_more".into(), named(now.difference(&was).collect()));
    m.insert("reads_fewer".into(), named(was.difference(&now).collect()));
    Json::Obj(m)
}

/// `GET /engines/dictionaries`' answer (no design) and a design's (`pins`): every enabled engine
/// that verifies and the dictionaries of the version it is served, then the image's dictionary
/// for any platform none of those guards (the floor), sorted by platform. For a design, each
/// engine also says its pin and, when held to an older version, what the version in use would
/// change.
pub async fn served(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    ctx: &EngineContext,
    pins: Option<&BTreeMap<String, i32>>,
) -> Result<Json, EngineError> {
    let trusted = trusted_map(&read_keys(tx, ring).await?);
    let none = BTreeMap::new();
    let mut engines = Vec::new();
    let mut dictionaries = Vec::new();
    for r in resolve(tx, ring, ctx, pins.unwrap_or(&none)).await? {
        let checked = &r.served;
        let mut e = BTreeMap::new();
        e.insert("engine".into(), Json::Str(r.row.id.clone()));
        e.insert("name".into(), Json::Str(checked.manifest.name.clone()));
        e.insert("version".into(), Json::Int(checked.manifest.version.into()));
        e.insert(
            "platforms".into(),
            Json::Arr(
                checked
                    .manifest
                    .platforms
                    .iter()
                    .map(|p| Json::Str(p.clone()))
                    .collect(),
            ),
        );
        trust_json(&mut e, &Trust::of(checked.signer.as_ref(), &trusted));
        if pins.is_some() {
            e.insert(
                "newest".into(),
                Json::Int(r.current.manifest.version.into()),
            );
            let (pinned, held, moved) = match &r.hold {
                Hold::Unpinned => (Json::Null, false, Json::Null),
                Hold::Current(v) => (Json::Int((*v).into()), false, Json::Null),
                Hold::Held(v) => (Json::Int((*v).into()), true, Json::Null),
                Hold::Moved { from, why } => {
                    (Json::Int((*from).into()), false, Json::Str(why.clone()))
                }
            };
            e.insert("pinned".into(), pinned);
            e.insert("held".into(), Json::Bool(held));
            e.insert("moved".into(), moved);
            if held {
                e.insert("offer".into(), offer_json(checked, &r.current));
            }
        }
        engines.push(Json::Obj(e));
        for d in &checked.dictionaries {
            let missing = short_of(ctx, &r.row, d);
            if !missing.is_empty() {
                tracing::error!(engine = %r.row.id, platform = %d.platform, missing = %missing.join("; "), "an enabled engine's dictionary destroys fewer secrets than it must; the shipped one guards its platform");
                continue;
            }
            let mut j = dictionary_json(d, &r.row.id, false);
            if let Json::Obj(m) = &mut j {
                m.insert("version".into(), Json::Int(checked.manifest.version.into()));
            }
            dictionaries.push((d.platform.clone(), j));
        }
    }
    let served: BTreeSet<String> = dictionaries.iter().map(|(p, _)| p.clone()).collect();
    for (engine, d) in ctx.floor(&served)? {
        dictionaries.push((d.platform.clone(), dictionary_json(&d, &engine, true)));
    }
    dictionaries.sort_by(|a, b| a.0.cmp(&b.0));
    let dictionaries: Vec<Json> = dictionaries.into_iter().map(|(_, j)| j).collect();
    let mut out = BTreeMap::new();
    out.insert("stamp".into(), Json::Str(stamp_of(&dictionaries)));
    out.insert("engines".into(), Json::Arr(engines));
    out.insert("dictionaries".into(), Json::Arr(dictionaries));
    Ok(Json::Obj(out))
}

/// What the browser's gate would load, in one digest: the dictionaries exactly as served (platform,
/// engine, version, floor, every file). A tab compares it with the one it booted with before each
/// paste, and boots again when they differ, so it never reads with dictionaries the server no longer
/// serves (a newer version that destroys more, an engine turned off, a Steward's choice elsewhere).
fn stamp_of(dictionaries: &[Json]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for d in dictionaries {
        let bytes = d.to_canonical_bytes();
        h.update((bytes.len() as u64).to_be_bytes());
        h.update(&bytes);
    }
    crypto::hex(&h.finalize())
}

/// Admin › Engines: every engine (removed and unverifiable ones included, said so), the
/// trusted author keys, and the sealed history.
pub async fn overview(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    ctx: &EngineContext,
) -> Result<Json, EngineError> {
    let keys = read_keys(tx, ring).await?;
    let trusted = trusted_map(&keys);
    let mut engines = Vec::new();
    let mut served = BTreeSet::new();
    for (row, ok) in read_rows(tx, ring).await? {
        let mut e = BTreeMap::new();
        e.insert("engine".into(), Json::Str(row.id.clone()));
        e.insert("state".into(), Json::Str(row.state.as_str().into()));
        e.insert(
            "version".into(),
            row.version.map_or(Json::Null, |v| Json::Int(v.into())),
        );
        e.insert(
            "highest_version".into(),
            Json::Int(row.highest_version.into()),
        );
        e.insert("row_version".into(), Json::Int(row.row_version.into()));
        e.insert("installed_by".into(), Json::Str(row.installed_by.clone()));
        e.insert("changed_by".into(), Json::Str(row.changed_by.clone()));
        e.insert("changed_at_unix".into(), Json::Int(row.changed_unix));
        let checked = match (ok, row.bundle.as_deref()) {
            (true, Some(b)) => Some(ctx.checked(b)),
            _ => None,
        };
        let short: Vec<String> = match &checked {
            Some(Ok(c)) => c
                .dictionaries
                .iter()
                .filter(|d| !short_of(ctx, &row, d).is_empty())
                .map(|d| d.platform.clone())
                .collect(),
            _ => Vec::new(),
        };
        let problem = match (&checked, ok) {
            (_, false) => {
                Some("this row does not verify under its seal, so it is not served".to_owned())
            }
            (Some(Err(e)), _) => Some(e.to_string()),
            _ if !short.is_empty() => Some(format!(
                "its dictionary for {} names fewer secrets than Fathom ships, so it is not \
                 served; the shipped one guards that platform",
                short.join(", ")
            )),
            _ => None,
        };
        e.insert("problem".into(), problem.map_or(Json::Null, Json::Str));
        // Every version kept, and how many designs read with each (counts only: the operator
        // is not shown which designs).
        let kept = tx
            .query(
                "SELECT v.version, count(p.design_id) FROM engine_versions v \
                 LEFT JOIN design_engine_pins p \
                   ON p.engine_id = v.engine_id AND p.version = v.version \
                 WHERE v.engine_id = $1 GROUP BY v.version ORDER BY v.version",
                &[&row.id],
            )
            .await?;
        e.insert(
            "kept".into(),
            Json::Arr(
                kept.iter()
                    .map(|k| {
                        let mut m = BTreeMap::new();
                        m.insert("version".into(), Json::Int(k.get::<_, i32>(0).into()));
                        m.insert("designs".into(), Json::Int(k.get::<_, i64>(1)));
                        Json::Obj(m)
                    })
                    .collect(),
            ),
        );
        if let Some(Ok(c)) = &checked {
            if row.state == EngineState::Enabled {
                served.extend(
                    c.dictionaries
                        .iter()
                        .map(|d| d.platform.clone())
                        .filter(|p| !short.contains(p)),
                );
            }
            e.insert("name".into(), Json::Str(c.manifest.name.clone()));
            e.insert("vendor".into(), Json::Str(c.manifest.vendor.clone()));
            e.insert(
                "claimed_author".into(),
                Json::Str(c.manifest.author.clone()),
            );
            e.insert("licence".into(), Json::Str(c.manifest.licence.clone()));
            e.insert("sha256".into(), Json::Str(crypto::hex(&c.sha256)));
            e.insert(
                "bytes".into(),
                Json::Int(row.bundle.as_ref().map_or(0, |b| b.len() as i64)),
            );
            e.insert(
                "platforms".into(),
                Json::Arr(
                    c.dictionaries
                        .iter()
                        .map(|d| {
                            let mut p = BTreeMap::new();
                            p.insert("platform".into(), Json::Str(d.platform.clone()));
                            p.insert("secrets".into(), Json::Int(d.secret_shapes.len() as i64));
                            p.insert("files".into(), Json::Int(d.files.len() as i64));
                            Json::Obj(p)
                        })
                        .collect(),
                ),
            );
            trust_json(&mut e, &Trust::of(c.signer.as_ref(), &trusted));
        }
        engines.push(Json::Obj(e));
    }
    let keys_json = keys
        .iter()
        .map(|k| {
            let mut m = BTreeMap::new();
            m.insert("fingerprint".into(), Json::Str(crypto::hex(&k.fingerprint)));
            m.insert(
                "fingerprint_words".into(),
                Json::Str(engine_pack::fingerprint_words(&k.fingerprint)),
            );
            m.insert("name".into(), Json::Str(k.name.clone()));
            m.insert("added_by".into(), Json::Str(k.added_by.clone()));
            m.insert("added_at_unix".into(), Json::Int(k.added_unix));
            Json::Obj(m)
        })
        .collect();
    let history = chains::site_history(tx, ring, &HISTORY_TYPES, HISTORY_SCAN).await?;
    let floor = ctx
        .floor(&served)?
        .into_iter()
        .map(|(_, d)| Json::Str(d.platform))
        .collect();
    let mut out = BTreeMap::new();
    out.insert("engines".into(), Json::Arr(engines));
    out.insert("floor".into(), Json::Arr(floor));
    out.insert("keys".into(), Json::Arr(keys_json));
    out.insert("history".into(), Json::Arr(history));
    out.insert(
        "max_bytes".into(),
        Json::Int(engine_pack::MAX_BUNDLE_BYTES as i64),
    );
    Ok(Json::Obj(out))
}

// ---------------------------------------------------------------------------
// The account-plane route: the dictionaries the browser's gate loads
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct EnginesState {
    pub sessions: Arc<SessionStore>,
    pub client_address: ClientAddress,
    pub ring: Arc<KeyRing>,
    pub ctx: Arc<EngineContext>,
}

impl axum::extract::FromRequest<EnginesState> for Signed {
    type Rejection = Refusal;

    async fn from_request(request: Request, state: &EnginesState) -> Result<Self, Self::Rejection> {
        Signed::from_request_for(request, &state.sessions, &state.client_address).await
    }
}

/// `GET /engines/dictionaries`, anyone signed in (an account or an operator).
pub fn router(state: EnginesState) -> Router {
    Router::new()
        .route("/engines/dictionaries", get(dictionaries))
        .with_state(state)
}

async fn dictionaries(
    State(state): State<EnginesState>,
    signed: Signed,
) -> Result<Response, Refusal> {
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(|e| Refusal::from(SessionError::Pool(e)))?;
    let tx = client
        .transaction()
        .await
        .map_err(|e| Refusal::from(SessionError::Db(e)))?;
    let verified: Result<(), Refusal> = signed.verify_with(&state.sessions, &tx).await.map(|_| ());
    let answer = match verified {
        Ok(()) => Some(served(&tx, &state.ring, &state.ctx, None).await),
        Err(_) => None,
    };
    tx.commit()
        .await
        .map_err(|e| Refusal::from(SessionError::Db(e)))?;
    verified?;
    let page = answer.expect("set when verified").map_err(|e| {
        tracing::error!(error = %e, "the installed engines could not be read");
        Refusal::from(SessionError::Corrupt("engines"))
    })?;
    Ok((
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        page.to_canonical_bytes(),
    )
        .into_response())
}

// ---------------------------------------------------------------------------
// The operator routes: Admin › Engines
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct EnginesAdminState {
    pub sessions: Arc<SessionStore>,
    pub operators: Arc<crate::operators::OperatorStore>,
    pub client_address: ClientAddress,
    pub ctx: Arc<EngineContext>,
}

impl axum::extract::FromRequest<EnginesAdminState> for Signed {
    type Rejection = Refusal;

    async fn from_request(
        request: Request,
        state: &EnginesAdminState,
    ) -> Result<Self, Self::Rejection> {
        Signed::from_request_for(request, &state.sessions, &state.client_address).await
    }
}

/// The console's engine routes, merged inside the console's exposure gate in `main.rs`:
///
/// - `GET  /admin/engines` — [`overview`] as JSON.
/// - `POST /admin/engines` — install: `LP(pack) ‖ LP("yes"|"no")`, the second field the
///   Downgrade tick.
/// - `POST /admin/engines/{engine}/state` — `LP("enabled"|"disabled"|"removed") ‖
///   LP(row_version read)`.
/// - `GET  /admin/engines/{engine}/export` — the pack's bytes, exactly as installed.
/// - `POST /admin/engines/keys` — `LP(name) ‖ LP(public key, hex)`.
/// - `POST /admin/engines/keys/{fingerprint}/remove` — empty body.
pub fn admin_router(state: EnginesAdminState) -> Router {
    use axum::routing::post;
    Router::new()
        .route("/admin/engines", get(admin_overview).post(admin_install))
        .route("/admin/engines/{engine}/state", post(admin_set_state))
        .route("/admin/engines/{engine}/export", get(admin_export))
        .route("/admin/engines/keys", post(admin_trust_key))
        .route(
            "/admin/engines/keys/{fingerprint}/remove",
            post(admin_untrust_key),
        )
        .with_state(state)
}

/// Open an operator act: the request's session verified, the acting operator live, the
/// transaction in operator custody. The caller ends it with [`close`].
async fn custody<'c>(
    state: &EnginesAdminState,
    client: &'c mut deadpool_postgres::Object,
    session: &crate::sessions::VerifiedSession,
) -> Result<(Transaction<'c>, String), EngineError> {
    let acting = state.operators.acting_operator(session)?;
    let tx = client.transaction().await?;
    crate::operators::enter_operator_custody(&tx).await?;
    state.operators.check_operator_live(&tx, &acting).await?;
    Ok((tx, acting))
}

async fn close(tx: Transaction<'_>) -> Result<(), EngineError> {
    crate::operators::leave_custody(&tx).await?;
    tx.commit().await?;
    Ok(())
}

fn json_ok(page: &Json) -> Response {
    (
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        page.to_canonical_bytes(),
    )
        .into_response()
}

async fn admin_overview(State(state): State<EnginesAdminState>, signed: Signed) -> Response {
    let run = async {
        let session = crate::admin::verify_session(&state.sessions, &signed).await?;
        state.operators.record_read(&session, "engines").await?;
        let mut client = state.operators.pool().get().await?;
        let (tx, _) = custody(&state, &mut client, &session).await?;
        let page = overview(&tx, state.operators.ring(), &state.ctx).await?;
        close(tx).await?;
        Ok::<_, EngineError>(json_ok(&page))
    };
    respond(run.await)
}

/// A route's outcome: a page, a session refusal (rendered as every other route renders it),
/// or an engine refusal with its sentence.
fn respond(outcome: Result<Response, EngineError>) -> Response {
    match outcome {
        Ok(r) => r,
        Err(e) => e.into_response(),
    }
}

async fn act<F, T>(state: &EnginesAdminState, signed: &Signed, f: F) -> Result<T, EngineError>
where
    F: for<'t> FnOnce(
        &'t Transaction<'t>,
        &'t KeyRing,
        &'t str,
        &'t str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<T, EngineError>> + Send + 't>,
    >,
{
    let session = crate::admin::verify_session(&state.sessions, signed).await?;
    let mut client = state.operators.pool().get().await?;
    let (tx, acting) = custody(state, &mut client, &session).await?;
    let out = f(
        &tx,
        state.operators.ring(),
        state.operators.deployment(),
        &acting,
    )
    .await?;
    close(tx).await?;
    Ok(out)
}

fn field_text(field: &[u8], what: &'static str) -> Result<String, EngineError> {
    Ok(crate::admin::text(field, what)?)
}

async fn admin_install(State(state): State<EnginesAdminState>, signed: Signed) -> Response {
    let fields = match crate::admin::read_fields(&signed.body, 3) {
        Ok(f) => f,
        Err(r) => return r.into_response(),
    };
    let tick = |i: usize, what: &'static str| match field_text(&fields[i], what).as_deref() {
        Ok("yes") => Ok(true),
        Ok("no") => Ok(false),
        _ => Err(Refusal::from(SessionError::Malformed(what))),
    };
    let ticks = match (tick(1, "downgrade"), tick(2, "new_signer")) {
        (Ok(downgrade), Ok(new_signer)) => Ticks {
            downgrade,
            new_signer,
        },
        (Err(r), _) | (_, Err(r)) => return r.into_response(),
    };
    let bundle = fields[0].clone();
    let ctx = Arc::clone(&state.ctx);
    let outcome = act(&state, &signed, move |tx, ring, deployment, acting| {
        Box::pin(async move { install(tx, ring, deployment, &ctx, acting, &bundle, ticks).await })
    })
    .await
    .map(|out| {
        let mut m = BTreeMap::new();
        m.insert("engine".into(), Json::Str(out.engine));
        m.insert("version".into(), Json::Int(out.version.into()));
        m.insert("kind".into(), Json::Str(out.kind.into()));
        m.insert("state".into(), Json::Str(out.state.as_str().into()));
        m.insert("note".into(), out.note.map_or(Json::Null, Json::Str));
        json_ok(&Json::Obj(m))
    });
    respond(outcome)
}

async fn admin_set_state(
    State(state): State<EnginesAdminState>,
    axum::extract::Path(engine): axum::extract::Path<String>,
    signed: Signed,
) -> Response {
    let parsed = (|| {
        let fields = crate::admin::read_fields(&signed.body, 2)?;
        let next = EngineState::parse(&field_text(&fields[0], "state")?).ok_or(
            EngineError::Session(Refusal::from(SessionError::Malformed("state"))),
        )?;
        let if_version: i32 = field_text(&fields[1], "version")?
            .parse()
            .map_err(|_| EngineError::Session(Refusal::from(SessionError::Malformed("version"))))?;
        Ok::<_, EngineError>((next, if_version))
    })();
    let (next, if_version) = match parsed {
        Ok(p) => p,
        Err(e) => return respond(Err(e)),
    };
    let ctx = Arc::clone(&state.ctx);
    let outcome = act(&state, &signed, move |tx, ring, deployment, acting| {
        Box::pin(async move {
            set_state(
                tx, ring, deployment, &ctx, acting, &engine, next, if_version,
            )
            .await
        })
    })
    .await
    .map(|()| StatusCode::NO_CONTENT.into_response());
    respond(outcome)
}

async fn admin_export(
    State(state): State<EnginesAdminState>,
    axum::extract::Path(engine): axum::extract::Path<String>,
    signed: Signed,
) -> Response {
    let id = engine.clone();
    let outcome = act(&state, &signed, move |tx, ring, _, _| {
        Box::pin(async move { export(tx, ring, &id).await })
    })
    .await
    .map(|(bytes, version)| {
        // The id passed the manifest's shape when it was installed: letters, digits, hyphens.
        let disposition = format!("attachment; filename=\"{engine}-{version}.fathom-engine\"");
        (
            StatusCode::OK,
            [
                (
                    axum::http::header::CONTENT_TYPE,
                    "application/octet-stream".to_owned(),
                ),
                (axum::http::header::CONTENT_DISPOSITION, disposition),
                (axum::http::header::CACHE_CONTROL, "no-store".to_owned()),
            ],
            bytes,
        )
            .into_response()
    });
    respond(outcome)
}

async fn admin_trust_key(State(state): State<EnginesAdminState>, signed: Signed) -> Response {
    let parsed = (|| {
        let fields = crate::admin::read_fields(&signed.body, 2)?;
        Ok::<_, EngineError>((
            field_text(&fields[0], "name")?,
            field_text(&fields[1], "public key")?,
        ))
    })();
    let (name, typed) = match parsed {
        Ok(p) => p,
        Err(e) => return respond(Err(e)),
    };
    let outcome = act(&state, &signed, move |tx, ring, deployment, acting| {
        Box::pin(async move { trust_key(tx, ring, deployment, acting, &name, &typed).await })
    })
    .await
    .map(|fpr| {
        let mut m = BTreeMap::new();
        m.insert("fingerprint".into(), Json::Str(crypto::hex(&fpr)));
        m.insert(
            "fingerprint_words".into(),
            Json::Str(engine_pack::fingerprint_words(&fpr)),
        );
        json_ok(&Json::Obj(m))
    });
    respond(outcome)
}

async fn admin_untrust_key(
    State(state): State<EnginesAdminState>,
    axum::extract::Path(fingerprint): axum::extract::Path<String>,
    signed: Signed,
) -> Response {
    if !signed.body.is_empty() {
        return Refusal::from(SessionError::Malformed("request body")).into_response();
    }
    let outcome = act(&state, &signed, move |tx, ring, deployment, acting| {
        Box::pin(async move { untrust_key(tx, ring, deployment, acting, &fingerprint).await })
    })
    .await
    .map(|()| StatusCode::NO_CONTENT.into_response());
    respond(outcome)
}

/// An engine refusal as the console reads it: a sentence and a status. Everything that is not
/// the operator's to fix renders as the server's own failure, never as a permission answer.
impl IntoResponse for EngineError {
    fn into_response(self) -> Response {
        match &self {
            Self::Refused(_) => {
                tracing::info!(reason = %self, "engine act refused");
                (StatusCode::BAD_REQUEST, sentence(&self)).into_response()
            }
            Self::Conflict => (StatusCode::CONFLICT, sentence(&self)).into_response(),
            // 400, not 404: on a console route 404 is what the exposure gate answers, and the
            // console reads it as "this host does not serve the console".
            Self::NotFound => (StatusCode::BAD_REQUEST, sentence(&self)).into_response(),
            Self::Unverifiable(what) => {
                tracing::error!(reason = %self, "integrity check failed");
                Refusal::from(SessionError::Unverifiable(what)).into_response()
            }
            Self::Operator(_) | Self::Session(_) => match self {
                Self::Operator(e) => crate::admin::AdminRefusal(e).into_response(),
                Self::Session(r) => r.into_response(),
                _ => unreachable!("matched above"),
            },
            _ => {
                tracing::error!(reason = %self, "engine act failed");
                Refusal::from(SessionError::Corrupt("engines")).into_response()
            }
        }
    }
}

/// An error as the page shows it: a capital first letter and a full stop. `Display` keeps the
/// lower-case form the log and the command line use.
fn sentence(e: &EngineError) -> String {
    let text = e.to_string();
    let mut chars = text.chars();
    let mut out: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    if !out.ends_with(['.', '?', '!']) {
        out.push('.');
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_reads_a_sentence() {
        assert_eq!(sentence(&EngineError::NotFound), "No such engine or key.\n");
        assert_eq!(
            sentence(&refused("this is juniper version 1, older. Tick Downgrade")),
            "This is juniper version 1, older. Tick Downgrade.\n"
        );
    }

    #[test]
    fn the_seal_covers_every_field_but_the_bundle_itself() {
        let row = EngineRow {
            id: "juniper".into(),
            state: EngineState::Enabled,
            version: Some(2),
            highest_version: 3,
            bundle: Some(vec![1, 2, 3]),
            sha256: Some([9; 32]),
            version_digests: [(2, [9; 32])].into(),
            signer: None,
            secret_floor: SecretShapes::new(),
            installed_by: "image".into(),
            changed_by: "op_1".into(),
            changed_unix: 0,
            changed_seq: 5,
            row_version: 2,
        };
        let base = row.state_bytes();
        let mut other = row.clone();
        other.highest_version = 2;
        assert_ne!(other.state_bytes(), base);
        let mut other = row.clone();
        other.signer = Some([1; 32]);
        assert_ne!(other.state_bytes(), base);
        let mut other = row.clone();
        other.version_digests.insert(1, [7; 32]);
        assert_ne!(other.state_bytes(), base);
        let mut other = row.clone();
        other.state = EngineState::Disabled;
        assert_ne!(other.state_bytes(), base);
        let mut other = row.clone();
        other
            .secret_floor
            .entry("junos-srx".into())
            .or_default()
            .insert("x $".into());
        assert_ne!(other.state_bytes(), base);
        // The digest binds the bytes; a bundle that does not match it is caught on read.
        assert!(!row.bundle_matches());
    }

    #[test]
    fn the_secret_floor_round_trips_and_only_grows() {
        let mut a = SecretShapes::new();
        a.entry("junos-srx".into())
            .or_default()
            .insert("system root-authentication encrypted-password $".into());
        let mut b = SecretShapes::new();
        b.entry("junos-ex".into())
            .or_default()
            .insert("snmp community $".into());
        let both = floor_union(a.clone(), &b);
        assert_eq!(floor_parse(&floor_text(&both)).unwrap(), both);
        assert_eq!(floor_union(both.clone(), &a), both);
        assert!(floor_parse("no tab here").is_err());
        assert_eq!(floor_parse("").unwrap(), SecretShapes::new());
    }

    #[test]
    fn states_round_trip() {
        for s in [
            EngineState::Enabled,
            EngineState::Disabled,
            EngineState::Removed,
        ] {
            assert_eq!(EngineState::parse(s.as_str()), Some(s));
        }
        assert_eq!(EngineState::parse("on"), None);
    }
}
