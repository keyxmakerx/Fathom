//! Work that clashes across designs (sign-off r105 part 2, ADR-0107); the check itself is
//! `crate::work_clashes`.
//!
//! - `POST /organisations/{organisation}/work/clashes`, body `{"design": id, "plan": id}`: other
//!   open work in other designs on the devices the plan could touch, as of the plan's last index
//!   rebuild (`behind` says when the design has changed since). Work in the plan's own design is
//!   the engine's answer, in the browser.
//! - The same, body `{"things": [[design, device, port|null], ...]}`: what open work, in any
//!   design, meets things an order holds (ADR-0084 decision 18). Each design named must be one
//!   the caller may read; any other is passed over.
//!
//! Both answer `{"clashes": [...], "people": {...}, "behind": bool}`. A clash in a design the
//! caller may read is named in full; one in a design they can't is a single `unseen` entry naming
//! only their own devices. The Work tab's marks are [`mark_clashes`], called from its route.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use fathom_canon::Json;

use super::estate_routes::{names_of, people_json, readable, Readable};
use super::{begin_org_keep, json_response, object_body, DesignApiState, RouteError, Signed};
use crate::estate::{self, Hit, IndexKeys};
use crate::grants::{self, Authority};
use crate::sessions::SessionError;
use crate::work_clashes::{self, Entry, Found, When};

/// The most things one question may name.
const THINGS_PER_REQUEST: usize = 64;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new().route(
        "/organisations/{organisation}/work/clashes",
        post(clashes_handler),
    )
}

fn assignees(found: &[Found]) -> impl Iterator<Item = String> + '_ {
    found.iter().filter_map(|f| match f {
        Found::Named { other, .. } if !other.assigned.is_empty() => Some(other.assigned.clone()),
        _ => None,
    })
}

async fn clashes_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["design", "plan", "things"])?;
    let str_of = |v: Option<Json>, what: &'static str| match v {
        Some(Json::Str(s)) if !s.is_empty() && s.len() <= 200 => Ok(s),
        _ => Err(RouteError::from(SessionError::Malformed(what))),
    };
    enum Ask {
        Plan(String, String),
        Things(Vec<(String, String, Option<String>)>),
    }
    let ask = match body.remove("things") {
        Some(Json::Arr(items)) if items.len() <= THINGS_PER_REQUEST => {
            let mut things = Vec::new();
            for item in items {
                let Json::Arr(parts) = item else {
                    return Err(SessionError::Malformed("things").into());
                };
                match parts.as_slice() {
                    [Json::Str(d), Json::Str(dev)] | [Json::Str(d), Json::Str(dev), Json::Null] => {
                        things.push((d.clone(), dev.clone(), None))
                    }
                    [Json::Str(d), Json::Str(dev), Json::Str(p)] => {
                        things.push((d.clone(), dev.clone(), Some(p.clone())))
                    }
                    _ => return Err(SessionError::Malformed("things").into()),
                }
            }
            if body.contains_key("design") || body.contains_key("plan") {
                return Err(SessionError::Malformed("things").into());
            }
            Ask::Things(things)
        }
        Some(_) => return Err(SessionError::Malformed("things").into()),
        None => Ask::Plan(
            str_of(body.remove("design"), "design")?,
            str_of(body.remove("plan"), "plan")?,
        ),
    };

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key, _session) =
        begin_org_keep(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let readable = readable(&tx, &auth).await?;
    let org = ctx.tenant().to_string();
    let keys = IndexKeys::derive(&tenant_key, &org);
    let open: BTreeSet<String> = readable.ids.iter().cloned().collect();
    let corrupt = |_| SessionError::Corrupt("estate index");

    let (mut mine, other_designs_only, behind) = match ask {
        Ask::Plan(design, plan) => {
            if !open.contains(&design) {
                return Err(SessionError::Authority(grants::AuthorityError::NotAuthorised).into());
            }
            let built = estate::built_versions(&tx, &org, std::slice::from_ref(&design))
                .await
                .map_err(corrupt)?;
            let behind = built.get(&design).copied().unwrap_or(0)
                < readable.latest.get(&design).copied().unwrap_or(0);
            let row = estate::one_row(&tx, &keys, &org, &design, &plan)
                .await
                .map_err(corrupt)?;
            let mine: Vec<Entry> = row
                .and_then(|r| Entry::from_row(&design, &r))
                .into_iter()
                .collect();
            (mine, true, behind)
        }
        Ask::Things(things) => (
            things
                .iter()
                .filter(|(d, _, _)| open.contains(d))
                .map(|(d, dev, p)| Entry::held(d, dev, p.as_deref()))
                .collect(),
            false,
            false,
        ),
    };
    let found = work_clashes::check(&tx, &keys, &org, &mut mine, &open, other_designs_only)
        .await
        .map_err(corrupt)?;
    // Things an order holds: one list for all of them, each clash once.
    let mut seen = BTreeSet::new();
    let mut flat: Vec<Found> = Vec::new();
    let mut unseen: Option<Found> = None;
    for f in found.into_iter().flatten() {
        match &f {
            Found::Named { other, .. } => {
                if seen.insert((other.design.clone(), other.element.clone())) {
                    flat.push(f);
                }
            }
            Found::Unseen { meeting } => match &mut unseen {
                None => unseen = Some(f.clone()),
                Some(Found::Unseen { meeting: u }) => {
                    for d in &meeting.devices {
                        if !u.devices.contains(d) {
                            u.devices.push(d.clone());
                        }
                    }
                    if meeting.when == When::Overlap {
                        u.when = When::Overlap;
                    }
                }
                Some(_) => {}
            },
        }
    }
    flat.extend(unseen);
    let accounts: Vec<String> = assignees(&flat).collect();
    let names = names_of(&tx, &org, &accounts).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut m = BTreeMap::new();
    m.insert(
        "clashes".into(),
        Json::Arr(
            flat.iter()
                .map(|f| work_clashes::found_json(f, &readable.names))
                .collect(),
        ),
    );
    m.insert("people".into(), people_json(&names));
    m.insert("behind".into(), Json::Bool(behind));
    Ok(json_response(Json::Obj(m)))
}

/// The Work tab's marks (r105 part 2): on each open plan and issue, `clashes` (other open work on
/// the same devices at the same time, in any design, as [`clashes_handler`] answers it) and `busy`
/// (the numbers of the other plans its person is on then). Returns the accounts it names, for the
/// tab's `people`.
pub(super) async fn mark_clashes(
    tx: &deadpool_postgres::Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    hits: &mut [Hit],
    readable: &Readable,
) -> Result<Vec<String>, RouteError> {
    let open: BTreeSet<String> = readable.ids.iter().cloned().collect();
    let mut at: Vec<usize> = Vec::new();
    let mut mine: Vec<Entry> = Vec::new();
    for (i, h) in hits.iter().enumerate() {
        if let Some(e) = Entry::from_row(&h.design, &h.row) {
            at.push(i);
            mine.push(e);
        }
    }
    if mine.is_empty() {
        return Ok(Vec::new());
    }
    let found = work_clashes::check(tx, keys, organisation, &mut mine, &open, false)
        .await
        .map_err(|_| SessionError::Corrupt("estate index"))?;
    let busy = work_clashes::same_person(&mine);
    let mut accounts = Vec::new();
    for (k, list) in found.iter().enumerate() {
        accounts.extend(assignees(list));
        let Json::Obj(row) = &mut hits[at[k]].row else {
            continue;
        };
        if !list.is_empty() {
            row.insert(
                "clashes".into(),
                Json::Arr(
                    list.iter()
                        .map(|f| work_clashes::found_json(f, &readable.names))
                        .collect(),
                ),
            );
        }
        if !busy[k].is_empty() {
            let items = busy[k]
                .iter()
                .map(|(j, w)| {
                    let other = &mine[*j];
                    let mut o = BTreeMap::new();
                    o.insert("design".into(), Json::Str(other.design.clone()));
                    o.insert("element".into(), Json::Str(other.element.clone()));
                    o.insert("number".into(), other.number.map_or(Json::Null, Json::Int));
                    o.insert("title".into(), Json::Str(other.title.clone()));
                    o.insert("maybe".into(), Json::Bool(*w == When::Maybe));
                    Json::Obj(o)
                })
                .collect();
            row.insert("busy".into(), Json::Arr(items));
        }
    }
    Ok(accounts)
}

/// The Work tab's planned plans under a standing freeze's folder (ADR-0107 §3): each gets its
/// window and zone and the freezes that reach it, and the browser says whether the window falls
/// in one, on the site's clock. Nothing is added while no freeze stands.
pub(super) async fn mark_freezes(
    tx: &deadpool_postgres::Transaction<'_>,
    auth: &crate::grants::Authority<'_>,
    organisation: &str,
    hits: &mut [Hit],
) -> Result<(), RouteError> {
    let freezes = crate::plan_stops::freezes_now(tx, auth)
        .await
        .map_err(SessionError::Authority)?;
    if freezes.is_empty() {
        return Ok(());
    }
    let mut covering: BTreeMap<String, BTreeSet<Option<String>>> = BTreeMap::new();
    for h in hits.iter_mut() {
        let Some(e) = Entry::from_row(&h.design, &h.row) else {
            continue;
        };
        if e.kind != "plan" || e.stage != "planned" || e.start.is_empty() {
            continue;
        }
        if !covering.contains_key(&h.design) {
            let scope: Option<String> = tx
                .query_opt(
                    "SELECT scope_id FROM designs WHERE id = $1 AND organisation_id = $2",
                    &[&h.design, &organisation],
                )
                .await
                .map_err(SessionError::Db)?
                .and_then(|r| r.get(0));
            let set = crate::grants::covering_scopes(tx, organisation, scope.as_deref())
                .await
                .map_err(SessionError::Authority)?;
            covering.insert(h.design.clone(), set);
        }
        let reach = &covering[&h.design];
        let on: Vec<Json> = freezes
            .iter()
            .filter(|f| reach.contains(&f.scope))
            .map(crate::plan_stops::freeze_json)
            .collect();
        let Json::Obj(row) = &mut h.row else {
            continue;
        };
        if !on.is_empty() {
            let mut w = BTreeMap::new();
            w.insert("start".into(), Json::Str(e.start.clone()));
            w.insert("end".into(), Json::Str(e.end.clone()));
            w.insert("zone".into(), Json::Str(e.zone.clone()));
            row.insert("window".into(), Json::Obj(w));
            row.insert("freezes".into(), Json::Arr(on));
        }
    }
    Ok(())
}
