//! Organisation-wide tags (sign-off d86; the list itself is `crate::org_tags`).
//!
//! - `GET /organisations/{o}/tags`: the organisation's list. Any member, so Add tag can offer it.
//! - `POST /organisations/{o}/tags`, body `{name, meaning?}`: add a tag. Steward.
//! - `POST /organisations/{o}/tags/estate`, no body: Steward › Tags. Each tag in the list with how many
//!   designs and things carry it, and the tags found only in designs. Steward.
//! - `POST /organisations/{o}/tags/{id}`, body `{name?, meaning?}`: rename or explain a tag.
//!   A rename reaches every design. Steward.
//! - `DELETE /organisations/{o}/tags/{id}`: delete a tag from the list and from every design.
//!   Steward.
//! - `POST /organisations/{o}/tags/merge`, body `{from, into}`: a tag found only in designs
//!   (`from`, by name) becomes the list's tag `into` (by id) in every design. Steward.
//!
//! Reaching every design (pick A) is one change per design, built on the server
//! (`fathom_workspace::tags`) and written through a browser's own path (ADR-0063) in the
//! Steward's name, so it is in each design's History and every open browser sees it. Each design
//! is its own transaction: one that refuses (a folder that needs a second person, a change
//! freeze) is named in the answer and keeps the old name, and Steward › Tags then lists it as a
//! tag found only in that design, to merge.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;
use fathom_graph::{Actor, BatchId, Timestamp, UserId};
use fathom_workspace::tags::{remove_tag, rename_tag, tag_key};

use super::estate_routes::{self, readable};
use super::{
    begin_org_keep, design_scope, json_response, object_body, parse_organisation, reopen_org,
    str_field, DesignApiState, RouteError, Signed,
};
use crate::audit;
use crate::designs::{self, DesignError};
use crate::estate::{self, IndexKeys};
use crate::grants::Authority;
use crate::org_tags::{self, OrgTag};
use crate::repo::DesignId;
use crate::sessions::{SessionError, VerifiedSession};

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/tags",
            get(list_handler).post(create_handler),
        )
        .route(
            "/organisations/{organisation}/tags/estate",
            post(estate_handler),
        )
        .route(
            "/organisations/{organisation}/tags/merge",
            post(merge_handler),
        )
        .route(
            "/organisations/{organisation}/tags/{tag}",
            post(edit_handler).delete(remove_handler),
        )
}

fn parse_tag_id(text: &str) -> Result<String, SessionError> {
    fathom_id::Ulid::decode(text)
        .map(|u| u.to_string())
        .map_err(|_| SessionError::Malformed("tag id"))
}

/// `meaning` as a body gives it: absent, null or empty (none), or text.
fn meaning_field(m: &mut BTreeMap<String, Json>) -> Result<Option<Option<String>>, SessionError> {
    match m.remove("meaning") {
        None => Ok(None),
        Some(Json::Null) => Ok(Some(None)),
        Some(Json::Str(s)) => Ok(Some(Some(s))),
        Some(_) => Err(SessionError::Malformed("meaning")),
    }
}

async fn list_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key, _) =
        begin_org_keep(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let found = org_tags::list(&tx, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        found.iter().map(OrgTag::to_json).collect(),
    )))
}

async fn create_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["name", "meaning"])?;
    let name = str_field(&mut m, "name")?.ok_or(SessionError::Malformed("name"))?;
    let meaning = meaning_field(&mut m)?.flatten();
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key, _) =
        begin_org_keep(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let made = org_tags::create(&tx, &auth, &name, meaning.as_deref()).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(made.to_json()))
}

/// One tag found only in designs: its name as the first design spells it, and where.
#[derive(Default)]
struct Loose {
    name: String,
    designs: Vec<(String, i64)>,
}

async fn estate_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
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
    org_tags::require_steward(&tx, &auth).await?;
    let listed = org_tags::list(&tx, &auth).await?;
    let readable = readable(&tx, &auth).await?;
    let tenant = ctx.tenant();
    let keys = IndexKeys::derive(&tenant_key, &tenant.to_string());
    let by_design = estate::design_tags(&tx, &keys, &tenant.to_string(), &readable.ids)
        .await
        .map_err(|_| SessionError::Corrupt("estate index"))?;
    let behind = estate_routes::catch_up(&state, &tx, tenant, &session, &readable).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let listed_keys: BTreeSet<String> = listed.iter().map(OrgTag::key).collect();
    // key -> (designs, things) for the list's tags; key -> Loose for the rest.
    let mut used: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    let mut loose: BTreeMap<String, Loose> = BTreeMap::new();
    for (design, uses) in &by_design {
        for u in uses {
            let key = tag_key(&u.name);
            if listed_keys.contains(&key) {
                let e = used.entry(key).or_default();
                e.0 += 1;
                e.1 += u.things;
            } else {
                let e = loose.entry(key).or_insert_with(|| Loose {
                    name: u.name.clone(),
                    ..Loose::default()
                });
                e.designs.push((design.clone(), u.things));
            }
        }
    }
    let tags = listed
        .iter()
        .map(|t| {
            let (designs, things) = used.get(&t.key()).copied().unwrap_or_default();
            let Json::Obj(mut m) = t.to_json() else {
                unreachable!("a tag is an object")
            };
            m.insert("designs".into(), Json::Int(designs));
            m.insert("things".into(), Json::Int(things));
            Json::Obj(m)
        })
        .collect();
    let loose = loose
        .into_values()
        .map(|l| {
            let mut m = BTreeMap::new();
            m.insert("name".into(), Json::Str(l.name));
            m.insert(
                "designs".into(),
                Json::Arr(
                    l.designs
                        .into_iter()
                        .map(|(design, things)| {
                            let mut d = BTreeMap::new();
                            let name = readable.names.get(&design).cloned().flatten();
                            d.insert("design".into(), Json::Str(design));
                            d.insert("designName".into(), name.map_or(Json::Null, Json::Str));
                            d.insert("things".into(), Json::Int(things));
                            Json::Obj(d)
                        })
                        .collect(),
                ),
            );
            Json::Obj(m)
        })
        .collect();
    let mut m = BTreeMap::new();
    m.insert("tags".into(), Json::Arr(tags));
    m.insert("loose".into(), Json::Arr(loose));
    m.insert("designs".into(), Json::Int(readable.ids.len() as i64));
    m.insert("behind".into(), Json::Int(behind as i64));
    Ok(json_response(Json::Obj(m)))
}

async fn edit_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, tag)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let id = parse_tag_id(&tag)?;
    let mut m = object_body(&signed.body, &["name", "meaning"])?;
    let name = str_field(&mut m, "name")?;
    let meaning = meaning_field(&mut m)?;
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
    let edited = org_tags::edit(
        &tx,
        &auth,
        &id,
        name.as_deref(),
        meaning.as_ref().map(|m| m.as_deref()),
    )
    .await?;
    tx.commit().await.map_err(SessionError::Db)?;
    drop(client);
    let reached = if edited.before.name != edited.after.name {
        let reach = Reach::Rename {
            key: edited.before.key(),
            name: edited.after.name.clone(),
            note: format!(
                "{} renamed {} in Steward › Tags.",
                edited.before.name, edited.after.name
            ),
        };
        Some(reach_every_design(&state, &session, &organisation, reach).await?)
    } else {
        None
    };
    Ok(answer(&edited.after, reached))
}

async fn remove_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, tag)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let id = parse_tag_id(&tag)?;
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
    let gone = org_tags::remove(&tx, &auth, &id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    drop(client);
    let reach = Reach::Remove {
        key: gone.key(),
        note: format!("{} deleted in Steward › Tags.", gone.name),
    };
    let reached = reach_every_design(&state, &session, &organisation, reach).await?;
    Ok(answer(&gone, Some(reached)))
}

async fn merge_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["from", "into"])?;
    let from = str_field(&mut m, "from")?.ok_or(SessionError::Malformed("from"))?;
    let into = parse_tag_id(&str_field(&mut m, "into")?.ok_or(SessionError::Malformed("into"))?)?;
    let from = org_tags::clean_name(&from)?;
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
    org_tags::require_steward(&tx, &auth).await?;
    let listed = org_tags::list(&tx, &auth).await?;
    let target = listed
        .iter()
        .find(|t| t.id == into)
        .cloned()
        .ok_or(DesignError::NoSuchTag)?;
    if listed.iter().any(|t| t.key() == tag_key(&from)) {
        return Err(DesignError::InvalidTag(
            "that tag is on the organisation's list; rename it there instead",
        )
        .into());
    }
    tx.commit().await.map_err(SessionError::Db)?;
    drop(client);
    let reach = Reach::Rename {
        key: tag_key(&from),
        name: target.name.clone(),
        note: format!("{from} merged into {} in Steward › Tags.", target.name),
    };
    let reached = reach_every_design(&state, &session, &organisation, reach).await?;
    Ok(answer(&target, Some(reached)))
}

/// What reaching every design is to do.
enum Reach {
    Rename {
        key: String,
        name: String,
        note: String,
    },
    Remove {
        key: String,
        note: String,
    },
}

impl Reach {
    fn key(&self) -> &str {
        match self {
            Reach::Rename { key, .. } | Reach::Remove { key, .. } => key,
        }
    }
}

/// What reaching every design did.
#[derive(Default)]
struct Reached {
    changed: Vec<String>,
    refused: Vec<(String, Option<String>, String)>,
}

impl Reached {
    fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("changed".into(), Json::Int(self.changed.len() as i64));
        m.insert(
            "refused".into(),
            Json::Arr(
                self.refused
                    .iter()
                    .map(|(design, name, why)| {
                        let mut r = BTreeMap::new();
                        r.insert("design".into(), Json::Str(design.clone()));
                        r.insert(
                            "designName".into(),
                            name.clone().map_or(Json::Null, Json::Str),
                        );
                        r.insert("why".into(), Json::Str(why.clone()));
                        Json::Obj(r)
                    })
                    .collect(),
            ),
        );
        Json::Obj(m)
    }
}

fn answer(tag: &OrgTag, reached: Option<Reached>) -> Response {
    let mut m = BTreeMap::new();
    m.insert("tag".into(), tag.to_json());
    if let Some(r) = reached {
        m.insert("reached".into(), r.to_json());
    }
    json_response(Json::Obj(m))
}

/// Write `reach` into every design the Steward may read that holds the tag, or whose index is
/// behind (and so might), one transaction each.
async fn reach_every_design(
    state: &DesignApiState,
    session: &VerifiedSession,
    organisation: &str,
    reach: Reach,
) -> Result<Reached, RouteError> {
    let tenant = parse_organisation(organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (candidates, names) = {
        let (tx, ctx, tenant_key) = reopen_org(state, session, &mut client, organisation).await?;
        let auth = Authority {
            ring: &state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &state.watch,
        };
        let readable = readable(&tx, &auth).await?;
        let keys = IndexKeys::derive(&tenant_key, organisation);
        let by_design = estate::design_tags(&tx, &keys, organisation, &readable.ids)
            .await
            .map_err(|_| SessionError::Corrupt("estate index"))?;
        let built = estate::built_versions(&tx, organisation, &readable.ids)
            .await
            .map_err(|_| SessionError::Corrupt("estate index"))?;
        tx.commit().await.map_err(SessionError::Db)?;
        let candidates: Vec<String> = readable
            .ids
            .iter()
            .filter(|id| {
                let holds = by_design
                    .get(*id)
                    .is_some_and(|uses| uses.iter().any(|u| tag_key(&u.name) == reach.key()));
                let latest = readable.latest.get(*id).copied().unwrap_or(0);
                let behind = built.get(*id).copied().unwrap_or(0) < latest;
                holds || behind
            })
            .cloned()
            .collect();
        (candidates, readable.names)
    };
    let mut reached = Reached::default();
    for design in candidates {
        let Ok(design_id) = design.parse::<DesignId>() else {
            continue;
        };
        match reach_one(state, session, &mut client, organisation, design_id, &reach).await {
            Ok(false) => {}
            Ok(true) => {
                estate_routes::schedule(state, tenant, design_id, session.clone());
                reached.changed.push(design);
            }
            Err(why) => {
                let name = names.get(&design).cloned().flatten();
                reached.refused.push((design, name, why));
            }
        }
    }
    Ok(reached)
}

/// Write `reach` into one design, as the Steward. `Ok(false)` when it holds no such tag. A
/// design that moved between the read and the write is read again, once.
async fn reach_one(
    state: &DesignApiState,
    session: &VerifiedSession,
    client: &mut deadpool_postgres::Client,
    organisation: &str,
    design: DesignId,
    reach: &Reach,
) -> Result<bool, String> {
    let heads = &state.live.heads;
    let design_text = design.to_string();
    let mut tries = 0;
    loop {
        tries += 1;
        let (tx, ctx, tenant_key) = reopen_org(state, session, client, organisation)
            .await
            .map_err(|_| "the design could not be opened".to_string())?;
        let auth = Authority {
            ring: &state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &state.watch,
        };
        let scope = design_scope(&tx, &ctx, design)
            .await
            .map_err(|e| e.to_string())?;
        if scope.is_none() {
            return Ok(false);
        }
        let stored = designs::read_version_in_tx(&tx, &auth, Some(heads), design, scope, None)
            .await
            .map_err(|e| e.to_string())?;
        let doc = {
            // `Graph` is not `Send`: built inside this block, never held over an await.
            let graph = fathom_workspace::read_plain(&stored.payload)
                .map_err(|_| "the design could not be read".to_string())?;
            let actor = Actor::User(UserId(auth.ctx.actor().0));
            let at = Timestamp(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64),
            );
            let batch = BatchId(crate::ids::new_ulid());
            let change = match reach {
                Reach::Rename { key, name, note } => rename_tag(
                    &graph,
                    key,
                    name,
                    batch,
                    actor,
                    at,
                    note,
                    crate::ids::new_ulid,
                ),
                Reach::Remove { key, note } => {
                    remove_tag(&graph, key, batch, actor, at, note, crate::ids::new_ulid)
                }
            }
            .map_err(|e| format!("{e:?}"))?;
            change.map(|c| fathom_workspace::write_change(&c))
        };
        let Some(doc) = doc else {
            tx.commit().await.map_err(|e| e.to_string())?;
            return Ok(false);
        };
        let written = designs::write_change_in_tx(
            &tx,
            &auth,
            heads,
            design,
            scope,
            &doc,
            designs::current_schema_number(),
            stored.version,
            true,
            &audit::SpoolBounds::from_env(),
        )
        .await;
        let written = match written {
            Ok(w) => w,
            Err(DesignError::ChangeAhead { .. }) if tries < 2 => continue,
            Err(e) => return Err(e.to_string()),
        };
        let applied = written.applied.map(|a| (a, written.version));
        match tx.commit().await {
            Ok(()) => {
                if let Some((applied, version)) = applied {
                    heads.commit(&design_text, applied.ticket, version, applied.tip);
                    state.live.hub.wake_design(&design_text);
                }
                return Ok(true);
            }
            Err(e) => {
                if let Some((applied, _)) = applied {
                    heads.abort(&design_text, applied.ticket);
                }
                return Err(e.to_string());
            }
        }
    }
}
