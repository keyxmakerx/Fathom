//! **The engine version each design reads with** (ADR-0044 Rule 4, second half: "a design
//! records the engine versions it was drawn against"; migration `0172`, the shape the director
//! accepted on 2026-12-12).
//!
//! - **Set at a first reading.** A design with no pin for an engine is served the version in
//!   use. The first paste that reads with it pins that version, by whoever pasted ([`Why::Read`],
//!   which needs `draw` on the design).
//! - **Never holds back redaction.** A paste is read and redacted with one dictionary
//!   (`fathom_ingest::ingest`), so the pinned version is the gate too. It is served only while
//!   it keeps every secret its engine has ever named and every secret the image ships
//!   ([`engines::resolve`]); otherwise the version in use is served, and the next paste moves the
//!   pin to it ([`Why::Followed`]).
//! - **Moved by a Steward.** Anything else, reading with a newer version (the upgrade offer) or
//!   going back to a kept one, is a Steward's choice ([`Why::Chosen`]), checked with
//!   [`grants::is_steward`].
//!
//! Every change is an organisation chain entry (`design_engine_pinned`) in the same transaction
//! as the row, naming the design, the engine, the version and the one before.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::Capability;
use crate::chain::EntryType;
use crate::chains;
use crate::corrections::{authorise, require_design};
use crate::designs::DesignError;
use crate::engines::{self, EngineContext, EngineError, Hold};
use crate::grants::{self, Authority, AuthorityError};
use crate::repo::DesignId;

/// Why a pin is set or moved: the word on its chain entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A paste read with the version this design was served, and the design had no pin.
    Read,
    /// A paste read with the version in use because the pinned one is no longer served.
    Followed,
    /// A Steward chose the version.
    Chosen,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Followed => "followed",
            Self::Chosen => "chosen",
        }
    }
}

#[derive(Debug)]
pub enum PinError {
    Design(DesignError),
    Engine(EngineError),
    /// Not allowed, in words.
    NotSteward,
    /// The design is served another version than the caller read with, or the engine is not in
    /// use: load again.
    Stale(String),
    /// A version that may not be chosen, and why.
    Refused(String),
}

impl From<DesignError> for PinError {
    fn from(e: DesignError) -> Self {
        Self::Design(e)
    }
}

impl From<EngineError> for PinError {
    fn from(e: EngineError) -> Self {
        Self::Engine(e)
    }
}

impl From<tokio_postgres::Error> for PinError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Design(DesignError::from(e))
    }
}

impl From<AuthorityError> for PinError {
    fn from(e: AuthorityError) -> Self {
        Self::Design(DesignError::Authority(e))
    }
}

/// Only a Steward moves a design to another version: what anyone else is told.
pub const ONLY_A_STEWARD: &str =
    "only a Steward chooses which version of an engine a design reads with";

impl PinError {
    /// The answer for every refusal but [`PinError::Design`], which the caller renders as every
    /// design route does.
    pub fn response(&self) -> Response {
        let (status, sentence) = match self {
            Self::NotSteward => (StatusCode::FORBIDDEN, ONLY_A_STEWARD.to_owned()),
            Self::Stale(why) => (StatusCode::CONFLICT, why.clone()),
            Self::Refused(why) => (StatusCode::UNPROCESSABLE_ENTITY, why.clone()),
            Self::Engine(e) => {
                tracing::error!(error = %e, "the engines a design reads with could not be read");
                (StatusCode::INTERNAL_SERVER_ERROR, "refused".to_owned())
            }
            Self::Design(e) => {
                tracing::error!(error = %e, "a design's engines could not be read");
                (StatusCode::INTERNAL_SERVER_ERROR, "refused".to_owned())
            }
        };
        let mut m = BTreeMap::new();
        m.insert("error".to_owned(), Json::Str(sentence));
        (
            status,
            [
                (axum::http::header::CONTENT_TYPE, "application/json"),
                (axum::http::header::CACHE_CONTROL, "no-store"),
            ],
            Json::Obj(m).to_canonical_bytes(),
        )
            .into_response()
    }
}

/// One pin as stored, with who set it and when.
struct PinRow {
    version: i32,
    by_name: String,
    at_unix: i64,
}

async fn pin_rows(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<BTreeMap<String, PinRow>, PinError> {
    let rows = tx
        .query(
            "SELECT p.engine_id, p.version, \
                    coalesce((SELECT a.display_name FROM accounts a WHERE a.id = p.pinned_by), ''), \
                    extract(epoch FROM p.pinned_at)::bigint \
             FROM design_engine_pins p \
             WHERE p.organisation_id = $1 AND p.design_id = $2",
            &[&auth.ctx.tenant().to_string(), &design.to_string()],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get::<_, String>(0),
                PinRow {
                    version: r.get(1),
                    by_name: r.get(2),
                    at_unix: r.get(3),
                },
            )
        })
        .collect())
}

fn versions_of(pins: &BTreeMap<String, PinRow>) -> BTreeMap<String, i32> {
    pins.iter().map(|(e, p)| (e.clone(), p.version)).collect()
}

/// `GET …/designs/{d}/engines`: what this design is served (as `GET /engines/dictionaries`,
/// with each engine's pin, the newest version and, when held to an older one, what the newest
/// would change), who set each pin and when, and whether the caller may choose. Needs `read`.
pub async fn page(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    ctx: &EngineContext,
    design: DesignId,
) -> Result<Json, PinError> {
    require_design(tx, auth, design).await?;
    authorise(tx, auth, design, Capability::Read).await?;
    let pins = pin_rows(tx, auth, design).await?;
    let mut page = engines::served(tx, auth.ring, ctx, Some(&versions_of(&pins))).await?;
    if let Json::Obj(m) = &mut page {
        if let Some(Json::Arr(list)) = m.get_mut("engines") {
            for e in list.iter_mut() {
                let Json::Obj(e) = e else { continue };
                let Some(Json::Str(id)) = e.get("engine") else {
                    continue;
                };
                if let Some(p) = pins.get(id) {
                    e.insert("pinned_by".into(), Json::Str(p.by_name.clone()));
                    e.insert("pinned_at_unix".into(), Json::Int(p.at_unix));
                }
            }
        }
        m.insert(
            "steward".into(),
            Json::Bool(grants::is_steward(tx, auth).await?),
        );
    }
    Ok(page)
}

/// `GET …/designs/{d}/engines/stamp`: only [`page`]'s `stamp`, which a tab checks before each paste.
/// Needs `read`.
pub async fn stamp(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    ctx: &EngineContext,
    design: DesignId,
) -> Result<Json, PinError> {
    require_design(tx, auth, design).await?;
    authorise(tx, auth, design, Capability::Read).await?;
    let pins = pin_rows(tx, auth, design).await?;
    let page = engines::served(tx, auth.ring, ctx, Some(&versions_of(&pins))).await?;
    let mut m = BTreeMap::new();
    if let Json::Obj(p) = page {
        if let Some(s) = p.get("stamp") {
            m.insert("stamp".to_owned(), s.clone());
        }
    }
    Ok(Json::Obj(m))
}

/// What a pin call did.
#[derive(Debug, PartialEq, Eq)]
pub struct Pinned {
    pub engine: String,
    pub version: i32,
    pub from: Option<i32>,
    /// `None` when the design already read with that version: nothing written.
    pub why: Option<Why>,
}

impl Pinned {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("engine".into(), Json::Str(self.engine.clone()));
        m.insert("version".into(), Json::Int(self.version.into()));
        m.insert(
            "from".into(),
            self.from.map_or(Json::Null, |v| Json::Int(v.into())),
        );
        m.insert(
            "why".into(),
            self.why.map_or(Json::Null, |w| Json::Str(w.word().into())),
        );
        Json::Obj(m)
    }
}

/// After a paste read with `version` of `engine`: pin it if the design had no pin, or follow the
/// version in use if the pinned one is no longer served. Needs `draw`. Refused (stale) unless
/// `version` is what the design is served now, so a paste never pins a version it did not read
/// with.
pub async fn after_reading(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    ctx: &EngineContext,
    design: DesignId,
    engine: &str,
    version: i32,
) -> Result<Pinned, PinError> {
    require_design(tx, auth, design).await?;
    authorise(tx, auth, design, Capability::Draw).await?;
    let pins = pin_rows(tx, auth, design).await?;
    let resolved = engines::resolve(tx, auth.ring, ctx, &versions_of(&pins)).await?;
    let Some(r) = resolved.iter().find(|r| r.engine() == engine) else {
        return Err(PinError::Stale(format!(
            "{engine} is not an engine in use; load the page again"
        )));
    };
    let served = r.served.manifest.version;
    if served != version {
        return Err(PinError::Stale(format!(
            "this design reads with version {served} of {engine} now; load the page again"
        )));
    }
    let (from, why) = match &r.hold {
        Hold::Unpinned => (None, Why::Read),
        Hold::Moved { from, .. } => (Some(*from), Why::Followed),
        Hold::Current(_) | Hold::Held(_) => {
            return Ok(Pinned {
                engine: engine.to_owned(),
                version,
                from: Some(version),
                why: None,
            })
        }
    };
    write(tx, auth, design, engine, version, from, why).await
}

/// A Steward chooses the version `design` reads `engine` with: the version in use (the upgrade
/// offer), or a kept one that may still be served to it ([`engines::resolve`]'s rule).
pub async fn choose(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    ctx: &EngineContext,
    design: DesignId,
    engine: &str,
    version: i32,
) -> Result<Pinned, PinError> {
    require_design(tx, auth, design).await?;
    authorise(tx, auth, design, Capability::Read).await?;
    if !grants::is_steward(tx, auth).await? {
        return Err(PinError::NotSteward);
    }
    let pins = pin_rows(tx, auth, design).await?;
    let from = pins.get(engine).map(|p| p.version);
    // What the design would be served if pinned to `version`: the same rule as serving.
    let mut asked = versions_of(&pins);
    asked.insert(engine.to_owned(), version);
    let resolved = engines::resolve(tx, auth.ring, ctx, &asked).await?;
    let Some(r) = resolved.iter().find(|r| r.engine() == engine) else {
        return Err(PinError::Stale(format!(
            "{engine} is not an engine in use; load the page again"
        )));
    };
    if let Hold::Moved { why, .. } = &r.hold {
        return Err(PinError::Refused(format!(
            "this design cannot read with version {version}: {why}"
        )));
    }
    if from == Some(version) {
        return Ok(Pinned {
            engine: engine.to_owned(),
            version,
            from,
            why: None,
        });
    }
    write(tx, auth, design, engine, version, from, Why::Chosen).await
}

async fn write(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    engine: &str,
    version: i32,
    from: Option<i32>,
    why: Why,
) -> Result<Pinned, PinError> {
    let tenant = auth.ctx.tenant().to_string();
    let actor = auth.ctx.actor().to_string();
    let design_text = design.to_string();
    let changed = if from.is_none() {
        tx.execute(
            "INSERT INTO design_engine_pins (organisation_id, design_id, engine_id, version, pinned_by) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
            &[&tenant, &design_text, &engine, &version, &actor],
        )
        .await?
    } else {
        tx.execute(
            "UPDATE design_engine_pins SET version = $4, pinned_by = $5, pinned_at = now() \
             WHERE organisation_id = $1 AND design_id = $2 AND engine_id = $3 AND version = $6",
            &[&tenant, &design_text, &engine, &version, &actor, &from],
        )
        .await?
    };
    if changed != 1 {
        return Err(PinError::Stale(
            "someone else changed this design's engines just now; load the page again".into(),
        ));
    }
    let mut meta = BTreeMap::new();
    meta.insert("actor".to_owned(), Json::Str(actor));
    meta.insert(
        "entry_type".to_owned(),
        Json::Str(EntryType::DesignEnginePinned.as_str().to_owned()),
    );
    meta.insert("organisation".to_owned(), Json::Str(tenant));
    meta.insert("design".to_owned(), Json::Str(design_text));
    meta.insert("engine".to_owned(), Json::Str(engine.to_owned()));
    meta.insert("version".to_owned(), Json::Int(version.into()));
    meta.insert(
        "from".to_owned(),
        from.map_or(Json::Null, |v| Json::Int(v.into())),
    );
    meta.insert("why".to_owned(), Json::Str(why.word().to_owned()));
    chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::DesignEnginePinned,
        &Json::Obj(meta).to_canonical_bytes(),
    )
    .await
    .map_err(|e| PinError::from(AuthorityError::Chain(e)))?;
    Ok(Pinned {
        engine: engine.to_owned(),
        version,
        from,
        why: Some(why),
    })
}

/// ADR-0044 Rule 2 at the server: a capture read as a platform whose dictionary, as this design
/// is served it, names no secret is refused at the write, as the browser refuses its paste
/// (`fathom_ingest::dict::Dictionary::redaction_unproven`, the one rule both ask). `design` is
/// `None` for a design not yet made, which is served with no pins. The image's dictionaries all
/// name secrets, so only an installed engine can make a platform unproven.
pub async fn refuse_unproven(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    ctx: &EngineContext,
    design: Option<DesignId>,
    platforms: &std::collections::BTreeSet<String>,
) -> Result<(), PinError> {
    if platforms.is_empty() {
        return Ok(());
    }
    let pins = match design {
        Some(d) => versions_of(&pin_rows(tx, auth, d).await?),
        None => BTreeMap::new(),
    };
    let unproven = engines::resolve(tx, auth.ring, ctx, &pins)
        .await?
        .iter()
        .flat_map(|r| r.served.dictionaries.iter())
        .find(|d| platforms.contains(&d.platform) && d.compiled.redaction_unproven())
        .map(|d| d.platform.clone());
    match unproven {
        Some(platform) => Err(PinError::Refused(format!(
            "a {platform} capture cannot be stored: this platform's engine declares no secrets; \
             a config cannot be accepted until it does"
        ))),
        None => Ok(()),
    }
}
