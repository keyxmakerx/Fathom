//! **A design marked "never to a model"** (ADR-0109 decision 4; migration `0331`).
//!
//! A marked design is not read for any AI: a connected app or Fathom's own. It is left out of the
//! list of designs and answers *not found* like one the key does not reach, so its existence is not
//! confirmed. While any design in an organisation is marked, the organisation's order jobs stay
//! hidden from AI too, as with a folder kept from AI: a job can name a device in any design.
//!
//! **Who.** Anyone who can Draw on the design marks it (the tightening direction). Only a Steward
//! clears it (the loosening one). Both go on the organisation chain, naming the design and the
//! actor and never any text.
//!
//! Nothing here reads a design.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::Capability;
use crate::chain::EntryType;
use crate::chains;
use crate::corrections::{authorise, require_design};
use crate::designs::DesignError;
use crate::grants::{self, Authority, AuthorityError};
use crate::repo::DesignId;

#[derive(Debug)]
pub enum BlockError {
    Design(DesignError),
    /// Only a Steward clears the mark.
    NotSteward,
}

impl From<DesignError> for BlockError {
    fn from(e: DesignError) -> Self {
        Self::Design(e)
    }
}

impl From<tokio_postgres::Error> for BlockError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Design(DesignError::Db(e))
    }
}

impl From<AuthorityError> for BlockError {
    fn from(e: AuthorityError) -> Self {
        Self::Design(DesignError::Authority(e))
    }
}

impl BlockError {
    /// A refusal in words. Anything else is the design API's own mapping.
    pub fn response(&self) -> Option<Response> {
        match self {
            Self::NotSteward => {
                let mut m = BTreeMap::new();
                m.insert(
                    "error".to_owned(),
                    Json::Str("only a Steward can let AI read a design again".to_owned()),
                );
                Some(
                    (
                        StatusCode::FORBIDDEN,
                        [
                            (axum::http::header::CONTENT_TYPE, "application/json"),
                            (axum::http::header::CACHE_CONTROL, "no-store"),
                        ],
                        Json::Obj(m).to_canonical_bytes(),
                    )
                        .into_response(),
                )
            }
            Self::Design(_) => None,
        }
    }
}

/// Held by every AI read of a design until its transaction ends, so a mark made meanwhile waits for
/// the read to finish and a read that starts after the mark sees it. The lock is per design and
/// shared among readers.
pub async fn lock_for_read(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<(), tokio_postgres::Error> {
    tx.execute(
        "SELECT pg_advisory_xact_lock_shared(hashtextextended('design_ai_block:' || $1::text || $2::text, 0))",
        &[&auth.ctx.tenant().to_string(), &design.to_string()],
    )
    .await?;
    Ok(())
}

/// Whether `design` is marked. The caller's tenant context scopes the read.
pub async fn is_blocked(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<bool, tokio_postgres::Error> {
    Ok(tx
        .query_opt(
            "SELECT 1 FROM design_ai_blocks WHERE organisation_id = $1 AND design_id = $2",
            &[&auth.ctx.tenant().to_string(), &design.to_string()],
        )
        .await?
        .is_some())
}

/// Every marked design's id in the organisation.
pub async fn blocked_ids(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<BTreeSet<String>, tokio_postgres::Error> {
    Ok(tx
        .query(
            "SELECT design_id FROM design_ai_blocks WHERE organisation_id = $1",
            &[&auth.ctx.tenant().to_string()],
        )
        .await?
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect())
}

/// Whether any design in the organisation is marked.
pub async fn any_blocked(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<bool, tokio_postgres::Error> {
    Ok(tx
        .query_opt(
            "SELECT 1 FROM design_ai_blocks WHERE organisation_id = $1 LIMIT 1",
            &[&auth.ctx.tenant().to_string()],
        )
        .await?
        .is_some())
}

/// `{ "blocked": bool, "mayClear": bool }` for a caller who can Read the design.
pub async fn status(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Json, BlockError> {
    // Permission first, so a member without Read cannot tell a missing design from a forbidden one.
    authorise(tx, auth, design, Capability::Read).await?;
    require_design(tx, auth, design).await?;
    let blocked = is_blocked(tx, auth, design).await?;
    let steward = grants::is_steward(tx, auth).await?;
    Ok(answer(blocked, steward))
}

fn answer(blocked: bool, may_clear: bool) -> Json {
    let mut m = BTreeMap::new();
    m.insert("blocked".to_owned(), Json::Bool(blocked));
    m.insert("mayClear".to_owned(), Json::Bool(may_clear));
    Json::Obj(m)
}

/// Mark (`blocked`) or clear. Marking needs Draw on the design; clearing needs a Steward. Setting
/// what is already set changes nothing and files nothing.
pub async fn set(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    blocked: bool,
) -> Result<Json, BlockError> {
    authorise(tx, auth, design, Capability::Draw).await?;
    require_design(tx, auth, design).await?;
    let steward = grants::is_steward(tx, auth).await?;
    if !blocked && !steward {
        return Err(BlockError::NotSteward);
    }
    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    // One mark or clear at a time per design, and none while an AI read of it is in flight.
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('design_ai_block:' || $1::text || $2::text, 0))",
        &[&tenant, &design_text],
    )
    .await?;
    let now_blocked = is_blocked(tx, auth, design).await?;
    if now_blocked == blocked {
        return Ok(answer(blocked, steward));
    }
    if blocked {
        tx.execute(
            "INSERT INTO design_ai_blocks (organisation_id, design_id, set_by) VALUES ($1, $2, $3)",
            &[&tenant, &design_text, &auth.ctx.actor().to_string()],
        )
        .await?;
    } else {
        tx.execute(
            "DELETE FROM design_ai_blocks WHERE organisation_id = $1 AND design_id = $2",
            &[&tenant, &design_text],
        )
        .await?;
    }
    let entry = if blocked {
        EntryType::DesignAiBlocked
    } else {
        EntryType::DesignAiUnblocked
    };
    let mut meta = BTreeMap::new();
    meta.insert(
        "entry_type".to_owned(),
        Json::Str(entry.as_str().to_owned()),
    );
    meta.insert("organisation".to_owned(), Json::Str(tenant));
    meta.insert("design".to_owned(), Json::Str(design_text));
    meta.insert("actor".to_owned(), Json::Str(auth.ctx.actor().to_string()));
    chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        entry,
        &Json::Obj(meta).to_canonical_bytes(),
    )
    .await
    .map_err(AuthorityError::Chain)?;
    Ok(answer(blocked, steward))
}
