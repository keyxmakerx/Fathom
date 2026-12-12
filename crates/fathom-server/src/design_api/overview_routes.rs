//! The estate overview's folder facts (ADR-0095 decisions 7 and 10): where a Steward put a
//! folder's box on the stop above it, and the hub a Customer folder folds behind.
//!
//! - `POST /organisations/{organisation}/scopes/{scope}/overview`, body
//!   `{"at": [x, y] | null, "servedBy": scope | null}`, either key optional: an absent key leaves
//!   that fact as it is, `null` clears it. Steward on the folder, as for its kind and role
//!   (`set_scope_place_handler`); a hub the caller cannot read is refused as if it did not exist.
//!   Answers in the shape of the folder list's rows.
//!
//! Both facts are plaintext columns on `scopes` (migration 0210), beside `place_role`.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use deadpool_postgres::Transaction;
use fathom_canon::Json;

use super::{
    begin_org_keep, json_response, object_body, parse_scope, scope_json, DesignApiState,
    DesignError, RouteError, Signed,
};
use crate::authority::Capability;
use crate::grants::{self, Authority};
use crate::repo::{self, OrganisationId, ScopeId};
use crate::sessions::SessionError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new().route(
        "/organisations/{organisation}/scopes/{scope}/overview",
        post(overview_handler),
    )
}

/// The furthest a box may sit from the stop's origin, either way (migration 0210's CHECK).
pub(super) const SPOT_LIMIT: i64 = 100_000;

/// A folder's overview facts as stored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Spot {
    pub at: Option<(i32, i32)>,
    pub served_by: Option<String>,
}

impl Spot {
    /// From `map_x`, `map_y`, `served_by` as selected.
    pub(super) fn from_columns(x: Option<i32>, y: Option<i32>, served_by: Option<String>) -> Self {
        Self {
            at: x.zip(y),
            served_by,
        }
    }

    /// Adds `map_at` and `served_by` to a folder row from [`scope_json`].
    pub(super) fn add_to(&self, row: &mut Json) {
        let Json::Obj(m) = row else { return };
        m.insert(
            "map_at".into(),
            match self.at {
                Some((x, y)) => Json::Arr(vec![Json::Int(x.into()), Json::Int(y.into())]),
                None => Json::Null,
            },
        );
        m.insert(
            "served_by".into(),
            self.served_by.clone().map_or(Json::Null, Json::Str),
        );
    }
}

/// One folder as the list answers it, read in `tx`: [`scope_json`] plus its [`Spot`]. A hub the caller
/// may not read is left out, as the list leaves it out, so the answer never names a folder they cannot see.
pub(super) async fn scope_answer(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    tenant: OrganisationId,
    scope: ScopeId,
    capability: Capability,
) -> Result<Json, RouteError> {
    let row = tx
        .query_opt(
            "SELECT parent_scope_id, kind, display_name, path, depth, place_form, place_role, \
                    map_x, map_y, served_by \
             FROM scopes WHERE id = $1 AND organisation_id = $2",
            &[&scope.to_string(), &tenant.to_string()],
        )
        .await
        .map_err(SessionError::Db)?
        .ok_or(DesignError::NoSuchScope)?;
    let parent_text: Option<String> = row.get(0);
    let kind_text: String = row.get(1);
    let folder = repo::Scope {
        id: scope,
        organisation_id: tenant,
        parent_scope_id: parent_text
            .map(|p| p.parse())
            .transpose()
            .map_err(|_| SessionError::Corrupt("parent scope id"))?,
        kind: repo::ScopeKind::parse(&kind_text).ok_or(SessionError::Corrupt("scope kind"))?,
        display_name: row.get(2),
        path: row.get(3),
        depth: row.get(4),
        place_form: row.get(5),
        place_role: row.get(6),
    };
    let mut json = scope_json(&folder, capability);
    let mut spot = Spot::from_columns(row.get(7), row.get(8), row.get(9));
    if let Some(hub) = spot.served_by.as_deref() {
        let readable = match hub.parse::<ScopeId>() {
            Ok(hub) => grants::authorise_account(tx, auth, Some(hub), Capability::Read)
                .await
                .is_ok(),
            Err(_) => false,
        };
        if !readable {
            spot.served_by = None;
        }
    }
    spot.add_to(&mut json);
    Ok(json)
}

/// What a request asks to change: `None` leaves a fact alone, `Some(None)` clears it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Change {
    at: Option<Option<(i32, i32)>>,
    served_by: Option<Option<ScopeId>>,
}

fn read_change(body: &[u8]) -> Result<Change, SessionError> {
    let mut m: BTreeMap<String, Json> = object_body(body, &["at", "servedBy"])?;
    let mut change = Change::default();
    match m.remove("at") {
        None => {}
        Some(Json::Null) => change.at = Some(None),
        Some(Json::Arr(pair)) => match pair.as_slice() {
            // `unsigned_abs`, not `abs`: `i64::MIN.abs()` overflows, and a panic on a body nobody
            // has signed yet is a crash anyone can ask for.
            [Json::Int(x), Json::Int(y)]
                if x.unsigned_abs() <= SPOT_LIMIT.unsigned_abs()
                    && y.unsigned_abs() <= SPOT_LIMIT.unsigned_abs() =>
            {
                change.at = Some(Some((*x as i32, *y as i32)));
            }
            _ => return Err(SessionError::Malformed("at")),
        },
        Some(_) => return Err(SessionError::Malformed("at")),
    }
    match m.remove("servedBy") {
        None => {}
        Some(Json::Null) => change.served_by = Some(None),
        Some(Json::Str(id)) => change.served_by = Some(Some(parse_scope(&id)?)),
        Some(_) => return Err(SessionError::Malformed("servedBy")),
    }
    Ok(change)
}

async fn overview_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let scope_id = parse_scope(&scope)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key, _session) =
        begin_org_keep(&state, &signed, &mut client, &organisation).await?;
    // The body is read only once its signature is checked: nothing an unsigned caller sends is parsed.
    let change = read_change(&signed.body)?;
    let tenant = ctx.tenant();
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let answer = grants::authorise_account(&tx, &auth, Some(scope_id), Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    let row = tx
        .query_opt(
            "SELECT kind, place_role FROM scopes WHERE id = $1 AND organisation_id = $2 FOR UPDATE",
            &[&scope_id.to_string(), &tenant.to_string()],
        )
        .await
        .map_err(SessionError::Db)?
        .ok_or(DesignError::NoSuchScope)?;
    let role: Option<String> = row.get(1);

    if let Some(at) = change.at {
        let (x, y) = (at.map(|a| a.0), at.map(|a| a.1));
        tx.execute(
            "UPDATE scopes SET map_x = $1, map_y = $2 WHERE id = $3 AND organisation_id = $4",
            &[&x, &y, &scope_id.to_string(), &tenant.to_string()],
        )
        .await
        .map_err(SessionError::Db)?;
    }
    if let Some(hub) = change.served_by {
        if let Some(hub) = hub {
            if role.as_deref() != Some("customer") {
                return Err(
                    SessionError::Malformed("servedBy on a folder that is not a customer").into(),
                );
            }
            if hub == scope_id {
                return Err(SessionError::Malformed("servedBy").into());
            }
            // A hub the caller cannot read is answered as missing, so this never says it exists.
            grants::authorise_account(&tx, &auth, Some(hub), Capability::Read)
                .await
                .map_err(|_| DesignError::NoSuchScope)?;
            let hub_role: Option<Option<String>> = tx
                .query_opt(
                    "SELECT place_role FROM scopes WHERE id = $1 AND organisation_id = $2",
                    &[&hub.to_string(), &tenant.to_string()],
                )
                .await
                .map_err(SessionError::Db)?
                .map(|r| r.get(0));
            match hub_role {
                None => return Err(DesignError::NoSuchScope.into()),
                Some(r) if r.as_deref() != Some("hub") => {
                    return Err(SessionError::Malformed("servedBy is not a hub").into())
                }
                Some(_) => {}
            }
        }
        let hub_text = hub.map(|h| h.to_string());
        tx.execute(
            "UPDATE scopes SET served_by = $1 WHERE id = $2 AND organisation_id = $3",
            &[&hub_text, &scope_id.to_string(), &tenant.to_string()],
        )
        .await
        .map_err(SessionError::Db)?;
    }
    let json = scope_answer(&tx, &auth, tenant, scope_id, answer.capability).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_reads_each_key_or_leaves_it() {
        assert_eq!(read_change(b"{}\n").unwrap(), Change::default());
        let c = read_change(concat!(r#"{"at":[120,-40]}"#, "\n").as_bytes()).unwrap();
        assert_eq!(c.at, Some(Some((120, -40))));
        assert_eq!(c.served_by, None);
        let c = read_change(concat!(r#"{"at":null,"servedBy":null}"#, "\n").as_bytes()).unwrap();
        assert_eq!(c.at, Some(None));
        assert_eq!(c.served_by, Some(None));
    }

    #[test]
    fn a_change_refuses_what_the_column_cannot_hold() {
        assert!(read_change(concat!(r#"{"at":[100001,0]}"#, "\n").as_bytes()).is_err());
        // The furthest an i64 goes either way is refused, never a panic (overflow checks are on).
        for at in [
            "-9223372036854775808,0",
            "0,-9223372036854775808",
            "9223372036854775807,0",
            "-100001,0",
        ] {
            let body = format!("{{\"at\":[{at}]}}\n");
            assert!(read_change(body.as_bytes()).is_err(), "{at}");
        }
        assert!(read_change(concat!(r#"{"at":[-100000,100000]}"#, "\n").as_bytes()).is_ok());
        assert!(read_change(concat!(r#"{"at":[1]}"#, "\n").as_bytes()).is_err());
        assert!(read_change(concat!(r#"{"at":"1,2"}"#, "\n").as_bytes()).is_err());
        assert!(read_change(concat!(r#"{"servedBy":"not-a-scope"}"#, "\n").as_bytes()).is_err());
        assert!(read_change(concat!(r#"{"where":[1,2]}"#, "\n").as_bytes()).is_err());
    }
}
