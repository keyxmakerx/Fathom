//! The IP plan store's routes (ADR-0083; the store itself is `crate::ipam`).
//!
//! - `POST /organisations/{organisation}/ipam/list`, body `{"kind": text?, "folder": text?}`:
//!   the records the caller may read, each `{"id", "kind", "version", "fields"}` with what is
//!   worked out beside it (a reservation's `lapsed`, a block's `addresses` and `usable`).
//! - `POST /organisations/{organisation}/ipam/create`, body `{"kind": text, "fields": {...}}`.
//! - `POST /organisations/{organisation}/ipam/update`, body `{"id", "version", "fields"}`: the
//!   whole set of fields; `version` is the one the caller read, and a record changed since is
//!   answered 409.
//! - `POST /organisations/{organisation}/ipam/delete`, body `{"id"}`: deletes a record, or
//!   releases a reservation.
//! - `POST /organisations/{organisation}/ipam/next`, body `{"parent", "want": "prefix" |
//!   "address" | "vlan" | "asn", "length": n?, "name": text?, "take": bool, "key": text?,
//!   "hold": {...}?}`: the next free thing in `parent`. With `take` false it only looks; with
//!   `take` true it hands it out under `key` and answers the record made, or the one the same
//!   key made before (`"again": true`).
//!
//! - `POST /organisations/{organisation}/ipam/ideas`, body `{}`: the AI ideas for the plan the
//!   caller may see (in a folder they may read), waiting ones first (`ai_ipam_ideas`).
//! - `POST /organisations/{organisation}/ipam/ideas/accept`, body `{"id", "version"}`: make the
//!   change the idea holds (add, change or release a record), in the caller's name, with every
//!   store check run again.
//! - `POST /organisations/{organisation}/ipam/ideas/dismiss`, body `{"id", "version"}`.
//! - `POST /organisations/{organisation}/ipam/ideas/devices`, body `{"id"}`: the devices drawn in
//!   designs the caller may open that hold an address inside what a waiting release would remove.
//! - `POST /organisations/{organisation}/ipam/ideas/batch`, body
//!   `{"items": [{"id", "version"}], "confirm"}`: accept several at once, all or nothing; without
//!   `confirm` it is the preview (`ai_ipam_ideas::decide_many`). With `"dismiss": true` it
//!   dismisses them instead, all or nothing (`ai_ipam_ideas::dismiss_many`).
//!
//! Every answer is JSON; a refusal says why in a sentence (`{"error": text}`), so the browser
//! can show it as it is.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use fathom_canon::Json;
use fathom_ir::scalar::Scalar;

use super::{begin_org, json_response, object_body, DesignApiState, RouteError, Signed};
use crate::grants::{Authority, AuthorityError};
use crate::ipam::{self, Ask, IpamError, IpamKeys, Kind, Want};
use crate::sessions::SessionError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/ipam/list",
            post(list_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/create",
            post(create_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/update",
            post(update_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/delete",
            post(delete_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/next",
            post(next_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/ideas",
            post(ideas_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/ideas/accept",
            post(accept_idea_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/ideas/dismiss",
            post(dismiss_idea_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/ideas/batch",
            post(batch_ideas_handler),
        )
        .route(
            "/organisations/{organisation}/ipam/ideas/devices",
            post(idea_devices_handler),
        )
}

/// A refusal from the store, as a status and a sentence.
pub(super) fn ipam_error_response(e: IpamError) -> Response {
    let (status, sentence) = match &e {
        IpamError::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, e.to_string()),
        IpamError::NotFound => (StatusCode::NOT_FOUND, e.to_string()),
        IpamError::Stale
        | IpamError::Clash
        | IpamError::KeyUsedElsewhere
        | IpamError::Full
        | IpamError::InUse(_) => (StatusCode::CONFLICT, e.to_string()),
        IpamError::Authority(AuthorityError::NotAuthorised)
        | IpamError::Authority(AuthorityError::QuorumNotMet { .. }) => {
            (StatusCode::FORBIDDEN, "not authorised".to_string())
        }
        IpamError::Authority(inner) => return super::authority_refusal_response(inner),
        IpamError::Db(_) | IpamError::Corrupt(_) => {
            tracing::error!(reason = %e, "ip plan store failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "refused".to_string())
        }
    };
    let mut m = BTreeMap::new();
    m.insert("error".to_string(), Json::Str(sentence));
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

fn kind_field(m: &mut BTreeMap<String, Json>) -> Result<Option<Kind>, RouteError> {
    match m.remove("kind") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(k)) => Kind::from_token(&k)
            .map(Some)
            .ok_or_else(|| SessionError::Malformed("kind").into()),
        Some(_) => Err(SessionError::Malformed("kind").into()),
    }
}

fn id_field(m: &mut BTreeMap<String, Json>, name: &'static str) -> Result<String, RouteError> {
    match m.remove(name) {
        Some(Json::Str(id)) if id.len() == 26 && id.chars().all(|c| c.is_ascii_alphanumeric()) => {
            Ok(id)
        }
        _ => Err(SessionError::Malformed(name).into()),
    }
}

fn fields_field(
    m: &mut BTreeMap<String, Json>,
    name: &'static str,
) -> Result<ipam::Fields, RouteError> {
    match m.remove(name) {
        Some(Json::Obj(fields)) => Ok(fields),
        None | Some(Json::Null) if name == "hold" => Ok(ipam::Fields::new()),
        _ => Err(SessionError::Malformed(name).into()),
    }
}

fn record_answer(record: &ipam::Record, today: &fathom_ir::scalar::Date) -> Json {
    record.to_json(today)
}

async fn list_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["kind", "folder"])?;
    let kind = kind_field(&mut body)?;
    let folder = match body.remove("folder") {
        None | Some(Json::Null) => None,
        Some(Json::Str(f)) => Some(f),
        Some(_) => return Err(SessionError::Malformed("folder").into()),
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let keys = IpamKeys::derive(&tenant_key, &ctx.tenant().to_string());
    let records = match ipam::list(&tx, &auth, &keys, kind, folder.as_deref()).await {
        Ok(r) => r,
        Err(e) => return Ok(ipam_error_response(e)),
    };
    tx.commit().await.map_err(SessionError::Db)?;
    let today = ipam::today();
    let mut m = BTreeMap::new();
    m.insert(
        "records".into(),
        Json::Arr(records.iter().map(|r| record_answer(r, &today)).collect()),
    );
    m.insert("today".into(), Json::Str(today.canonical()));
    Ok(json_response(Json::Obj(m)))
}

async fn create_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["kind", "fields"])?;
    let kind = kind_field(&mut body)?.ok_or(SessionError::Malformed("kind"))?;
    let fields = fields_field(&mut body, "fields")?;
    write(&state, &signed, &organisation, Op::Create { kind, fields }).await
}

async fn update_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["id", "version", "fields"])?;
    let id = id_field(&mut body, "id")?;
    let version = match body.remove("version") {
        Some(Json::Int(v)) if v >= 1 => v,
        _ => return Err(SessionError::Malformed("version").into()),
    };
    let fields = fields_field(&mut body, "fields")?;
    write(
        &state,
        &signed,
        &organisation,
        Op::Update {
            id,
            version,
            fields,
        },
    )
    .await
}

async fn delete_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["id"])?;
    let id = id_field(&mut body, "id")?;
    write(&state, &signed, &organisation, Op::Delete { id }).await
}

/// One write the store does.
enum Op {
    Create {
        kind: Kind,
        fields: ipam::Fields,
    },
    Update {
        id: String,
        version: i64,
        fields: ipam::Fields,
    },
    Delete {
        id: String,
    },
}

/// Run one write in the caller's tenant transaction and answer the record.
async fn write(
    state: &DesignApiState,
    signed: &Signed,
    organisation: &str,
    op: Op,
) -> Result<Response, RouteError> {
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(state, signed, &mut client, organisation).await?;
    let keys = IpamKeys::derive(&tenant_key, &ctx.tenant().to_string());
    let today = ipam::today();
    let result = {
        let auth = Authority {
            ring: &state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &state.watch,
        };
        match &op {
            Op::Create { kind, fields } => {
                ipam::create(&tx, &auth, &keys, *kind, fields, &today).await
            }
            Op::Update {
                id,
                version,
                fields,
            } => ipam::update(&tx, &auth, &keys, id, *version, fields).await,
            Op::Delete { id } => ipam::delete(&tx, &auth, &keys, id).await,
        }
    };
    match result {
        Ok(record) => {
            tx.commit().await.map_err(SessionError::Db)?;
            let mut m = BTreeMap::new();
            m.insert("record".into(), record_answer(&record, &today));
            Ok(json_response(Json::Obj(m)))
        }
        Err(e) => Ok(ipam_error_response(e)),
    }
}

async fn next_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(
        &signed.body,
        &["parent", "want", "length", "name", "take", "key", "hold"],
    )?;
    let parent = id_field(&mut body, "parent")?;
    let want = match (
        body.remove("want"),
        body.remove("length"),
        body.remove("name"),
    ) {
        (Some(Json::Str(w)), Some(Json::Int(len)), None)
            if w == "prefix" && (0..=128).contains(&len) =>
        {
            Want::Prefix(len as u8)
        }
        (Some(Json::Str(w)), None, None) if w == "address" => Want::Address,
        (Some(Json::Str(w)), None, Some(Json::Str(name))) if w == "vlan" => Want::Vlan(name),
        (Some(Json::Str(w)), None, None) if w == "vlan" => Want::Vlan(String::new()),
        (Some(Json::Str(w)), None, None) if w == "asn" => Want::Asn,
        _ => return Err(SessionError::Malformed("want").into()),
    };
    let take = match body.remove("take") {
        Some(Json::Bool(b)) => b,
        None => false,
        Some(_) => return Err(SessionError::Malformed("take").into()),
    };
    let key = match body.remove("key") {
        None | Some(Json::Null) => None,
        Some(Json::Str(k)) => Some(k),
        Some(_) => return Err(SessionError::Malformed("key").into()),
    };
    let hold = fields_field(&mut body, "hold")?;
    if take {
        if let Want::Vlan(name) = &want {
            if name.trim().is_empty() {
                return Err(SessionError::Malformed("name").into());
            }
        }
    }
    let ask = Ask {
        parent,
        want,
        key,
        hold,
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let keys = IpamKeys::derive(&tenant_key, &ctx.tenant().to_string());
    let today = ipam::today();
    let answer = {
        let auth = Authority {
            ring: &state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &state.watch,
        };
        ipam::allocate(&tx, &auth, &keys, &ask, take, &today).await
    };
    let answer = match answer {
        Ok(a) => a,
        Err(e) => return Ok(ipam_error_response(e)),
    };
    tx.commit().await.map_err(SessionError::Db)?;
    let mut m = BTreeMap::new();
    match answer {
        ipam::Answer::Free(value) => {
            m.insert("free".into(), Json::Str(value));
        }
        ipam::Answer::Taken { record, again } => {
            m.insert("record".into(), record_answer(&record, &today));
            m.insert("again".into(), Json::Bool(again));
        }
    }
    Ok(json_response(Json::Obj(m)))
}

/// The AI ideas for the plan the caller may see.
async fn ideas_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    object_body(&signed.body, &[])?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let found = crate::ai_ipam_ideas::list(&tx, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    let mut m = BTreeMap::new();
    m.insert(
        "ideas".into(),
        Json::Arr(
            found
                .iter()
                .map(crate::ai_ipam_ideas::PlanIdea::to_json)
                .collect(),
        ),
    );
    Ok(json_response(Json::Obj(m)))
}

async fn decide_idea(
    state: &DesignApiState,
    organisation: &str,
    signed: &Signed,
    accept: bool,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["id", "version"])?;
    let id = id_field(&mut body, "id")?;
    let version = match body.remove("version") {
        Some(Json::Int(v)) if v >= 1 => v,
        _ => return Err(SessionError::Malformed("version").into()),
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(state, signed, &mut client, organisation).await?;
    let decided = {
        let auth = Authority {
            ring: &state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &state.watch,
        };
        crate::ai_ipam_ideas::decide(&tx, &auth, &id, version, accept).await?
    };
    tx.commit().await.map_err(SessionError::Db)?;
    let today = ipam::today();
    let mut m = BTreeMap::new();
    m.insert("idea".into(), decided.idea.to_json());
    m.insert(
        "record".into(),
        decided
            .record
            .as_ref()
            .map_or(Json::Null, |r| record_answer(r, &today)),
    );
    Ok(json_response(Json::Obj(m)))
}

async fn accept_idea_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    decide_idea(&state, &organisation, &signed, true).await
}

async fn dismiss_idea_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    decide_idea(&state, &organisation, &signed, false).await
}

/// `POST /organisations/{organisation}/ipam/ideas/batch`, body
/// `{"items": [{"id", "version"}], "confirm": bool}`: accept several ideas at once, all or
/// nothing. `confirm: false` (the default) applies all of it and rolls it back, and answers what
/// each idea would do; `confirm: true` applies it for real when every idea is ok. A refusal of
/// the batch is a 200 with `ok: false`, naming each idea's trouble; nothing is applied then.
async fn batch_ideas_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["items", "confirm", "dismiss"])?;
    let dismiss = match body.remove("dismiss") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(b)) => b,
        Some(_) => return Err(SessionError::Malformed("dismiss").into()),
    };
    let confirm = match body.remove("confirm") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(b)) => b,
        Some(_) => return Err(SessionError::Malformed("confirm").into()),
    };
    let items = match body.remove("items") {
        Some(Json::Arr(list)) => list
            .into_iter()
            .map(|item| {
                let Json::Obj(mut o) = item else {
                    return Err(SessionError::Malformed("items"));
                };
                let id = id_field(&mut o, "id").map_err(|_| SessionError::Malformed("items"))?;
                match o.remove("version") {
                    Some(Json::Int(v)) if v >= 1 => Ok((id, v)),
                    _ => Err(SessionError::Malformed("items")),
                }
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(SessionError::Malformed("items").into()),
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let report = {
        let auth = Authority {
            ring: &state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &state.watch,
        };
        if dismiss {
            crate::ai_ipam_ideas::dismiss_many(&tx, &auth, &items, confirm).await?
        } else {
            crate::ai_ipam_ideas::decide_many(&tx, &auth, &items, confirm).await?
        }
    };
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(report.to_json()))
}

/// `POST /organisations/{organisation}/ipam/ideas/devices`, body `{"ids": [..]}` (at most 50):
/// for each waiting release idea, what it would leave behind among devices drawn in designs the
/// caller may open, as `{"devices": {id: [..]}}`. The panel asks once for all the release ideas it
/// shows, because finding them reads every device in the organisation; an id the caller may not
/// read, or that is not a waiting release, is left out of the answer.
async fn idea_devices_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["ids"])?;
    let ids: Vec<String> = match body.remove("ids") {
        Some(Json::Arr(items)) if items.len() <= 50 => items
            .into_iter()
            .map(|j| {
                let mut one = BTreeMap::new();
                one.insert("id".to_string(), j);
                id_field(&mut one, "id")
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(SessionError::Malformed("ids").into()),
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let mut releases = Vec::new();
    for id in &ids {
        match crate::ai_ipam_ideas::readable_idea(&tx, &auth, id).await {
            Ok(idea)
                if idea.action == crate::ai_ipam_ideas::Action::Release && idea.state == "open" =>
            {
                releases.push(idea)
            }
            Ok(_) | Err(crate::ai::AiError::NotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let mut out = BTreeMap::new();
    if !releases.is_empty() {
        let readable = super::estate_routes::readable(&tx, &auth).await?;
        let keys = crate::estate::IndexKeys::derive(&tenant_key, &organisation);
        let drawn = crate::estate::drawn_devices(&tx, &keys, &organisation)
            .await
            .map_err(|_| SessionError::Corrupt("the estate index"))?;
        let readable_ids: std::collections::BTreeSet<String> =
            readable.ids.iter().cloned().collect();
        for idea in &releases {
            let devices =
                crate::ai_ipam_ideas::devices_inside(idea, &drawn, &readable_ids, &readable.names);
            out.insert(
                idea.id.clone(),
                Json::Arr(
                    devices
                        .iter()
                        .map(|u| {
                            let mut o = BTreeMap::new();
                            o.insert("what".into(), Json::Str(u.what.into()));
                            o.insert("label".into(), Json::Str(u.label.clone()));
                            o.insert("how".into(), Json::Str(u.how.clone()));
                            o.insert("detail".into(), Json::Str(u.detail.clone()));
                            Json::Obj(o)
                        })
                        .collect(),
                ),
            );
        }
    }
    tx.commit().await.map_err(SessionError::Db)?;
    let mut m = BTreeMap::new();
    m.insert("devices".into(), Json::Obj(out));
    Ok(json_response(Json::Obj(m)))
}
