//! **Who reads a design's trail** (sign-off d49, issue #49; migration 0150 part C).
//!
//! By default everyone who can read a design reads its trail, as before. A Steward of a folder
//! can narrow that to Draw and Steward for every design in the folder and in the folders under it.
//! The rule is read up the folder tree: a design is narrowed when its own folder or any folder
//! above it says so. Every change to the rule is sealed on the organisation chain as
//! `trail_reading_set`.
//!
//! # What the rule does, and what it does not
//!
//! The rule decides whether the Trail panel is shown: [`hidden_for`] answers it, and the design's
//! open answer carries it as the `fathom-trail: hidden` header. It does **not** remove the
//! change history from what a view-only reader's browser receives, because the canvas is built
//! from that history: who made each change still travels with the design. Its wording says
//! "hide the trail", never "restrict" or "protect" it, for that reason.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::Capability;
use crate::chain::EntryType;
use crate::chains;
use crate::grants::{self, Authority, AuthorityError};
use crate::invitations::InviteError;
use crate::repo::ScopeId;

/// Whether `scope` or any folder above it narrows trail reading to Draw and Steward. A design with
/// no folder is never narrowed.
pub async fn narrowed(
    tx: &Transaction<'_>,
    organisation: &str,
    scope: Option<ScopeId>,
) -> Result<bool, tokio_postgres::Error> {
    let Some(scope) = scope else {
        return Ok(false);
    };
    let row = tx
        .query_one(
            "WITH RECURSIVE up(id, parent) AS ( \
                 SELECT id, parent_scope_id FROM scopes \
                  WHERE id = $2 AND organisation_id = $1 \
               UNION ALL \
                 SELECT s.id, s.parent_scope_id FROM scopes s JOIN up ON s.id = up.parent \
                  WHERE s.organisation_id = $1 \
             ) \
             SELECT EXISTS ( \
                 SELECT 1 FROM scope_trail_reading r JOIN up ON r.scope_id = up.id \
                  WHERE r.organisation_id = $1 AND r.draw_and_up \
             )",
            &[&organisation, &scope.to_string()],
        )
        .await?;
    Ok(row.get(0))
}

/// Whether the caller's Trail panel is hidden for a design in `scope`: the folder narrows it and
/// the caller holds no Draw there.
pub async fn hidden_for(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    scope: Option<ScopeId>,
) -> Result<bool, AuthorityError> {
    let organisation = auth.ctx.tenant().to_string();
    if !narrowed(tx, &organisation, scope)
        .await
        .map_err(AuthorityError::Db)?
    {
        return Ok(false);
    }
    Ok(!grants::holds(tx, auth, scope, Capability::Draw).await?)
}

/// The folder's row, when it has one: `(draw_and_up, set_by, set_at in ms)`.
async fn own_rule(
    tx: &Transaction<'_>,
    organisation: &str,
    scope: ScopeId,
) -> Result<Option<(bool, String, i64)>, tokio_postgres::Error> {
    let row = tx
        .query_opt(
            "SELECT draw_and_up, set_by, \
                    (extract(epoch FROM set_at) * 1000)::bigint \
               FROM scope_trail_reading WHERE organisation_id = $1 AND scope_id = $2",
            &[&organisation, &scope.to_string()],
        )
        .await?;
    Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
}

async fn scope_exists(
    tx: &Transaction<'_>,
    organisation: &str,
    scope: ScopeId,
) -> Result<Option<Option<ScopeId>>, InviteError> {
    let row = tx
        .query_opt(
            "SELECT parent_scope_id FROM scopes WHERE id = $2 AND organisation_id = $1",
            &[&organisation, &scope.to_string()],
        )
        .await?;
    match row {
        None => Ok(None),
        Some(r) => {
            let parent: Option<String> = r.get(0);
            match parent {
                None => Ok(Some(None)),
                Some(p) => p
                    .parse()
                    .map(|p| Some(Some(p)))
                    .map_err(|_| InviteError::Unverifiable("a folder's parent id")),
            }
        }
    }
}

/// What a folder's Steward sees: `{"drawAndUp", "fromAbove", "setBy", "setAt"}`. `fromAbove` is
/// true when a folder above already narrows it, so this folder's own switch changes nothing.
pub async fn view(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    scope: ScopeId,
) -> Result<Json, InviteError> {
    grants::authorise_account(tx, auth, Some(scope), Capability::Steward).await?;
    let organisation = auth.ctx.tenant().to_string();
    let Some(parent) = scope_exists(tx, &organisation, scope).await? else {
        return Err(InviteError::NotFound);
    };
    let own = own_rule(tx, &organisation, scope).await?;
    let from_above = narrowed(tx, &organisation, parent).await?;
    let mut m = BTreeMap::new();
    m.insert(
        "drawAndUp".to_string(),
        Json::Bool(own.as_ref().is_some_and(|o| o.0)),
    );
    m.insert("fromAbove".to_string(), Json::Bool(from_above));
    m.insert(
        "setBy".to_string(),
        own.as_ref().map_or(Json::Null, |o| Json::Str(o.1.clone())),
    );
    m.insert(
        "setAt".to_string(),
        own.as_ref().map_or(Json::Null, |o| Json::Int(o.2)),
    );
    Ok(Json::Obj(m))
}

/// A folder's Steward sets the rule. Answers `{"changed", "changed_seq"}`; a change is a
/// `trail_reading_set` entry naming the folder and the new rule.
pub async fn set(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    scope: ScopeId,
    draw_and_up: bool,
) -> Result<Json, InviteError> {
    grants::authorise_account(tx, auth, Some(scope), Capability::Steward).await?;
    let organisation = auth.ctx.tenant().to_string();
    let actor = auth.ctx.actor().to_string();
    if scope_exists(tx, &organisation, scope).await?.is_none() {
        return Err(InviteError::NotFound);
    }
    let before = own_rule(tx, &organisation, scope)
        .await?
        .is_some_and(|o| o.0);
    let mut answer = BTreeMap::new();
    if before == draw_and_up {
        answer.insert("changed".to_string(), Json::Bool(false));
        answer.insert("changed_seq".to_string(), Json::Null);
        return Ok(Json::Obj(answer));
    }
    let meta = Json::Obj(BTreeMap::from([
        ("actor".to_string(), Json::Str(actor.clone())),
        ("drawAndUp".to_string(), Json::Bool(draw_and_up)),
        (
            "entry_type".to_string(),
            Json::Str(EntryType::TrailReadingSet.as_str().to_string()),
        ),
        ("organisation".to_string(), Json::Str(organisation.clone())),
        ("scope".to_string(), Json::Str(scope.to_string())),
    ]));
    let appended = chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::TrailReadingSet,
        &meta.to_canonical_bytes(),
    )
    .await?;
    tx.execute(
        "INSERT INTO scope_trail_reading (organisation_id, scope_id, draw_and_up, set_by) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (organisation_id, scope_id) DO UPDATE SET \
             draw_and_up = EXCLUDED.draw_and_up, set_by = EXCLUDED.set_by, set_at = now()",
        &[&organisation, &scope.to_string(), &draw_and_up, &actor],
    )
    .await?;
    answer.insert("changed".to_string(), Json::Bool(true));
    answer.insert("changed_seq".to_string(), Json::Int(appended.seq));
    Ok(Json::Obj(answer))
}

/// Every folder whose own rule narrows the trail, for the Folders page: `{"scopes": [id, ..]}`.
/// Any member may read it; it says which folders hide the trail, nothing about their designs.
pub async fn list(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<Json, InviteError> {
    let rows = tx
        .query(
            "SELECT scope_id FROM scope_trail_reading \
              WHERE organisation_id = $1 AND draw_and_up ORDER BY scope_id",
            &[&auth.ctx.tenant().to_string()],
        )
        .await?;
    Ok(Json::Obj(BTreeMap::from([(
        "scopes".to_string(),
        Json::Arr(rows.iter().map(|r| Json::Str(r.get(0))).collect()),
    )])))
}
