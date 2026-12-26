//! Discovery and live status's routes (sign-off research-discovery-status; migration 0180). The
//! rules are in [`crate::discovery`]; these are plumbing. The reader is asked between two
//! transactions, so none is held open while a monitoring system or a sweep answers.
//!
//! - `GET /organisations/{o}/device-read/sources`: the sources in use.
//! - `POST /organisations/{o}/device-read/sources`: a Steward adds one, body as
//!   [`crate::discovery::Source::from_json`].
//! - `POST /organisations/{o}/device-read/sources/{id}/remove`: a Steward removes one.
//! - `POST /organisations/{o}/device-read/sweep`: body `{cidr}`. A Steward's first-contact
//!   sweep; answers `{asked, answered, fresh}`.
//! - `GET /organisations/{o}/designs/{d}/found`: what the Found list is worked out from.
//! - `POST /organisations/{o}/designs/{d}/found/choices`: body `{source?, groups?}`, or
//!   `{key, decision}` with decision `hidden`, `ignored` or null.
//! - `POST /organisations/{o}/designs/{d}/found/read`: reads the design's source's host list
//!   now. Answers `{outcome: "read", hosts, missingGroups, incomplete}` or `{outcome: "failed",
//!   failure}`.
//! - `GET /organisations/{o}/designs/{d}/status`: the up/down status (#58), from memory when read
//!   within the last two minutes, otherwise read now. Never stored.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::body::malformed;
use super::device_read_routes::need;
use super::{begin_org, json_response, object_body, str_field, DesignApiState, RouteError, Signed};
use crate::device_reading::{self as reading, ReadingKeys};
use crate::discovery::{self, Source};
use crate::grants::Authority;
use crate::sessions::SessionError;
use crate::vault::VaultError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/device-read/sources",
            get(sources_handler).post(add_source_handler),
        )
        .route(
            "/organisations/{organisation}/device-read/sources/{source}/remove",
            post(remove_source_handler),
        )
        .route(
            "/organisations/{organisation}/device-read/sweep",
            post(sweep_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/found",
            get(found_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/found/choices",
            post(choices_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/found/read",
            post(read_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/status",
            get(status_handler),
        )
}

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}

fn reader(
    state: &DesignApiState,
) -> Result<std::sync::Arc<dyn crate::device_read::Transport>, RouteError> {
    state.device_reader.clone().ok_or_else(|| {
        VaultError::NotAllowed(
            "this server does not read devices; its operator turns it on with FATHOM_DEVICE_READ=on",
        )
        .into()
    })
}

async fn sources_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let list = in_org!(state, signed, organisation, |tx, auth, _keys| {
        // Addresses and token ids of organisation-wide sources: the organisation's Steward only.
        discovery::steward(&tx, &auth, discovery::SOURCES_NEED_A_STEWARD).await?;
        discovery::listing(&tx, auth.ring, &auth.ctx.tenant().to_string()).await?
    });
    let mut shown: Vec<Json> = list.trusted.iter().map(Source::to_json).collect();
    // A row that cannot be trusted is shown by id and name only, to be removed.
    shown.extend(list.untrusted.iter().map(|(id, name)| {
        Json::Obj(BTreeMap::from([
            ("id".to_string(), Json::Str(id.clone())),
            ("name".to_string(), Json::Str(name.clone())),
            ("untrusted".to_string(), Json::Bool(true)),
        ]))
    }));
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "sources".to_string(),
        Json::Arr(shown),
    )]))))
}

async fn add_source_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let body = Json::Obj(object_body(
        &signed.body,
        &[
            "name", "system", "address", "port", "path", "tlsName", "ca", "login",
        ],
    )?);
    let added = in_org!(state, signed, organisation, |tx, auth, _keys| {
        let settings = crate::device_read::load(&tx, &auth.ctx.tenant().to_string())
            .await
            .map_err(SessionError::Db)?;
        // The Steward typed it, so they are told which field and why.
        let new = Source::from_json(&body, &settings).map_err(VaultError::NotAllowed)?;
        discovery::add_source(&tx, &auth, new).await?
    });
    Ok(json_response(added.to_json()))
}

async fn remove_source_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, source)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    in_org!(state, signed, organisation, |tx, auth, _keys| {
        discovery::remove_source(&tx, &auth, &source).await?
    });
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "removed".to_string(),
        Json::Bool(true),
    )]))))
}

async fn sweep_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["cidr"])?;
    let cidr = need(&mut m, "cidr")?;
    let transport = reader(&state)?;
    // 1. A Steward, reading on, the sweep inside a listed range.
    let (range, addresses) = in_org!(state, signed, organisation, |tx, auth, _keys| {
        discovery::steward(&tx, &auth, discovery::SWEEP_NEEDS_A_STEWARD).await?;
        let settings = crate::device_read::load(&tx, &auth.ctx.tenant().to_string())
            .await
            .map_err(SessionError::Db)?;
        if !settings.on {
            return Err(VaultError::NotAllowed(
                "reading is off for this organisation; turn it on above first",
            )
            .into());
        }
        discovery::sweep_addresses(&cidr, &settings).map_err(VaultError::NotAllowed)?
    });
    // 2. The reader, outside any transaction.
    let answer = reading::ask(
        transport.as_ref(),
        discovery::sweep_request(&addresses, &range),
    )
    .await?;
    if !matches!(&answer, Json::Obj(a) if matches!(a.get("outcome"), Some(Json::Str(o)) if o == "swept"))
    {
        return Err(VaultError::Corrupt("the device reader's answer").into());
    }
    let found = discovery::answered_of(&answer, &addresses);
    // 3. Filed, and each answer recorded as seen.
    let fresh = in_org!(state, signed, organisation, |tx, auth, keys| {
        discovery::record_sweep(&tx, &auth, &keys, &cidr, &addresses, &found).await?
    });
    Ok(json_response(Json::Obj(BTreeMap::from([
        ("asked".to_string(), Json::Int(addresses.len() as i64)),
        ("answered".to_string(), Json::Int(found.len() as i64)),
        ("fresh".to_string(), Json::Int(fresh as i64)),
    ]))))
}

async fn found_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let answer = in_org!(state, signed, organisation, |tx, auth, keys| {
        discovery::found(&tx, &auth, &keys, &design).await?
    });
    Ok(json_response(answer))
}

async fn choices_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["source", "groups", "key", "decision"])?;
    let key = str_field(&mut m, "key")?;
    let decision = match m.remove("decision") {
        None | Some(Json::Null) => None,
        Some(Json::Str(d)) if d == "hidden" || d == "ignored" => Some(d),
        Some(_) => return Err(malformed("decision")),
    };
    let source = match m.remove("source") {
        None => None,
        Some(Json::Null) => Some(None),
        Some(Json::Str(id)) => Some(Some(id)),
        Some(_) => return Err(malformed("source")),
    };
    let groups = match m.remove("groups") {
        None => None,
        Some(Json::Arr(a)) if a.len() <= discovery::MAX_GROUPS => Some(
            a.into_iter()
                .map(|g| match g {
                    Json::Str(g) if discovery::group_ok(&g) => Ok(g.trim().to_string()),
                    _ => Err(malformed("groups")),
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Some(_) => return Err(malformed("groups")),
    };
    if let Some(k) = &key {
        if !discovery::key_ok(k) {
            return Err(malformed("key"));
        }
    }
    let choices = in_org!(state, signed, organisation, |tx, auth, keys| {
        // Before anything else, so a refusal says nothing about which sources exist.
        discovery::steward(&tx, &auth, discovery::FOUND_NEEDS_A_STEWARD).await?;
        let organisation = auth.ctx.tenant().to_string();
        if let Some(Some(id)) = &source {
            if !discovery::sources(&tx, auth.ring, &organisation)
                .await?
                .iter()
                .any(|s| &s.id == id)
            {
                return Err(VaultError::NotAllowed("there is no such source").into());
            }
        }
        discovery::change_choices(&tx, &auth, &keys, &design, |c| {
            if let Some(src) = source {
                c.source = src;
            }
            if let Some(g) = groups {
                c.groups = g;
            }
            if let Some(k) = key {
                match decision {
                    Some(d) => {
                        c.decisions.insert(k, d);
                    }
                    None => {
                        c.decisions.remove(&k);
                    }
                }
            }
            Ok(())
        })
        .await?
    });
    let _ = choices;
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "saved".to_string(),
        Json::Bool(true),
    )]))))
}

/// Reads the design's source for `purpose`, between two transactions. Answers the reader's
/// answer and what the first transaction prepared.
async fn ask_source(
    state: &DesignApiState,
    signed: &Signed,
    organisation: &str,
    design: &str,
    purpose: &str,
) -> Result<(Json, Source, crate::device_read::Range), RouteError> {
    let transport = reader(state)?;
    let fk = state.fathom_key.clone();
    let present = state.device_reader.is_some();
    let (src, range, request) = in_org!(state, signed, organisation, |tx, auth, keys| {
        let fk = fk.as_ref().ok_or(VaultError::NoServerKey)?;
        let (src, range, groups, token) =
            discovery::prepare_source_read(&tx, &auth, &keys, fk, present, design, purpose).await?;
        let request = discovery::source_request(src.job(purpose, &range, &groups), &token);
        drop(token);
        (src, range, request)
    });
    let answer = reading::ask(transport.as_ref(), request).await?;
    Ok((answer, src, range))
}

fn failure_of(a: &Json) -> Json {
    match a {
        Json::Obj(a) => a.get("failure").cloned().unwrap_or(Json::Null),
        _ => Json::Null,
    }
}

fn outcome_of(a: &Json) -> Option<&str> {
    match a {
        Json::Obj(a) => match a.get("outcome") {
            Some(Json::Str(o)) => Some(o.as_str()),
            _ => None,
        },
        _ => None,
    }
}

async fn read_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (answer, src, range) = ask_source(&state, &signed, &organisation, &design, "hosts").await?;
    let target = discovery::source_target(&design, &src, range);
    if outcome_of(&answer) == Some("read") {
        let body = reading::kept(&answer, "source");
        let hosts = match &body {
            Json::Obj(b) => match b.get("reading") {
                Some(Json::Obj(r)) => r.get("hosts").cloned().unwrap_or(Json::Arr(Vec::new())),
                _ => Json::Arr(Vec::new()),
            },
            _ => Json::Arr(Vec::new()),
        };
        let id = in_org!(state, signed, organisation, |tx, auth, keys| {
            reading::store(&tx, &auth, &keys, &target, "source", &src.login, &body).await?
        });
        let get = |k: &str| match &answer {
            Json::Obj(a) => a.get(k).cloned().unwrap_or(Json::Null),
            _ => Json::Null,
        };
        return Ok(json_response(Json::Obj(BTreeMap::from([
            ("outcome".to_string(), s("read")),
            ("id".to_string(), s(&id)),
            ("hosts".to_string(), hosts),
            ("missingGroups".to_string(), get("missingGroups")),
            ("incomplete".to_string(), get("incomplete")),
        ]))));
    }
    let failure = failure_of(&answer);
    let code = match &failure {
        Json::Obj(f) => f.get("code").cloned().unwrap_or(Json::Null),
        _ => Json::Null,
    };
    in_org!(state, signed, organisation, |tx, auth, _keys| {
        reading::file_failed(
            &tx,
            &auth,
            &design,
            &target.element,
            "source",
            &src.login,
            code,
        )
        .await?
    });
    Ok(json_response(Json::Obj(BTreeMap::from([
        ("outcome".to_string(), s("failed")),
        ("failure".to_string(), failure),
    ]))))
}

async fn status_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    // Read in memory first, for anyone who can read the design; only a read needs Draw.
    let (held, tenant) = in_org!(state, signed, organisation, |tx, auth, _keys| {
        reading::require(&tx, &auth, &design, crate::authority::Capability::Read).await?;
        let tenant = auth.ctx.tenant().to_string();
        (discovery::held_status(&tenant, &design), tenant)
    });
    if let Some(h) = held {
        return Ok(json_response(h));
    }
    let (answer, src, _range) =
        ask_source(&state, &signed, &organisation, &design, "status").await?;
    if outcome_of(&answer) == Some("read") {
        let kept = discovery::status_kept(&answer, &src);
        return Ok(json_response(discovery::hold_status(
            &tenant, &design, kept,
        )));
    }
    Ok(json_response(Json::Obj(BTreeMap::from([
        ("outcome".to_string(), s("failed")),
        ("failure".to_string(), failure_of(&answer)),
    ]))))
}
