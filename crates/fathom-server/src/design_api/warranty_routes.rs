//! Warranties ending, the Work tab's list (ADR-0110), from the estate index.
//!
//! `POST /organisations/{organisation}/work/warranties`, body `{"after": [end, design, element,
//! open]?}`: every item whose warranty ends within 90 days, or ended in the last 30 (both by the
//! UTC date, both inclusive), in the designs the caller may read. Written-off and missing items
//! are not listed.
//!
//! Answers `{"items": [...], "next": [end, design, element, open] | null, "designs": n,
//! "behind": n}`. Items are sorted by end date, then design, element and open, a page of
//! [`estate::PAGE`] at a time; send `next` back as `after`. `designs` and `behind` are as Search
//! gives them. Each item is `{"design", "designName": text | null, "element", "kind": "spare" |
//! "device" | "card" | "power_supply", "open", "name", "model", "place", "end": "YYYY-MM-DD"}`.
//! `element` and `open` are as an estate row's; a device with several dated chassis is one item
//! for each, told apart by `open`, the chassis. No prices and no serials.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use fathom_canon::Json;

use super::estate_routes::{catch_up, readable};
use super::{begin_org_keep, json_response, object_body, DesignApiState, RouteError, Signed};
use crate::crypto::now_unix;
use crate::estate::{self, Dated, IndexKeys};
use crate::grants::Authority;
use crate::mail::warranty::date_of;
use crate::sessions::SessionError;

/// How far ahead the list looks, and how long an ended warranty stays on it, in days.
const AHEAD: i64 = 90;
const BEHIND: i64 = 30;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new().route(
        "/organisations/{organisation}/work/warranties",
        post(warranties_handler),
    )
}

/// Where a page stops: an item's place in the sort.
type Cursor = (String, String, String, String);

fn cursor(item: &Dated) -> Cursor {
    (
        item.warranty.end.clone(),
        item.design.clone(),
        item.element.clone(),
        item.warranty.open.clone(),
    )
}

async fn warranties_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["after"])?;
    let after: Option<Cursor> = match body.remove("after") {
        None | Some(Json::Null) => None,
        Some(Json::Arr(parts)) => match parts.as_slice() {
            [Json::Str(end), Json::Str(design), Json::Str(element), Json::Str(open)] => {
                Some((end.clone(), design.clone(), element.clone(), open.clone()))
            }
            _ => return Err(SessionError::Malformed("after").into()),
        },
        Some(_) => return Err(SessionError::Malformed("after").into()),
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key, session) =
        begin_org_keep(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let readable = readable(&tx, &auth).await?;
    let tenant = ctx.tenant();
    let org = tenant.to_string();
    let keys = IndexKeys::derive(&tenant_key, &org);
    let mut items = estate::dated_items(&tx, &keys, &org, &readable.ids)
        .await
        .map_err(|_| SessionError::Corrupt("estate index"))?;
    let behind = catch_up(&state, &tx, tenant, &session, &readable).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let today = now_unix().div_euclid(86_400);
    let (from, to) = (date_of(today - BEHIND), date_of(today + AHEAD));
    items.retain(|i| i.warranty.end >= from && i.warranty.end <= to);
    if let Some(after) = &after {
        items.retain(|i| cursor(i) > *after);
    }
    items.sort_by_cached_key(cursor);
    let page = estate::PAGE as usize;
    let next = (items.len() > page).then(|| {
        let (end, design, element, open) = cursor(&items[page - 1]);
        Json::Arr([end, design, element, open].map(Json::Str).to_vec())
    });
    items.truncate(page);

    let list = items
        .into_iter()
        .map(|i| {
            let name = readable.names.get(&i.design).cloned().flatten();
            let mut m: BTreeMap<String, Json> = [
                ("design", i.design),
                ("element", i.element),
                ("kind", i.kind),
                ("open", i.warranty.open),
                ("name", i.warranty.name),
                ("model", i.warranty.model),
                ("place", i.warranty.place),
                ("end", i.warranty.end),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), Json::Str(v)))
            .collect();
            m.insert("designName".into(), name.map_or(Json::Null, Json::Str));
            Json::Obj(m)
        })
        .collect();
    let mut m = BTreeMap::new();
    m.insert("items".into(), Json::Arr(list));
    m.insert("next".into(), next.unwrap_or(Json::Null));
    m.insert("designs".into(), Json::Int(readable.ids.len() as i64));
    m.insert("behind".into(), Json::Int(behind as i64));
    Ok(json_response(Json::Obj(m)))
}
