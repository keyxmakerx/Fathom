//! Reading Prometheus and Alertmanager (ADR-0115; migration 0345). The rules are in
//! [`crate::monitor_read`]; these are plumbing. The reader is asked between two transactions, so
//! none is held open while a system answers.
//!
//! - `GET /organisations/{o}/monitor`: `{sources}`, a Steward's.
//! - `POST /organisations/{o}/monitor/sources`: a Steward lists a source, body as
//!   [`crate::monitor_read::Source::from_json`].
//! - `POST .../monitor/sources/{id}/remove`, `.../confirm` (`{key: last 16 hex}`), `.../jobs`
//!   (`{jobs: [names]}`): a Steward's.
//! - `POST .../monitor/sources/{id}/learn`: first contact, which sends no credential.
//! - `POST .../monitor/sources/{id}/job-list`: a Steward asks a pinned Prometheus which jobs it
//!   has, with their counts, to pick from. Nothing is stored.
//! - `GET /organisations/{o}/designs/{d}/monitor`: what is up and what is firing, for anyone who
//!   can read the design, from server memory when read within two minutes; otherwise read now
//!   for someone who can draw. Nothing is stored. Fathom writes nothing to either system.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::body::malformed;
use super::{begin_org, json_response, object_body, DesignApiState, RouteError, Signed};
use crate::device_reading::{self as reading};
use crate::grants::Authority;
use crate::monitor_read::{self as mon, Source};
use crate::sessions::SessionError;
use crate::vault::VaultError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route("/organisations/{organisation}/monitor", get(list_handler))
        .route(
            "/organisations/{organisation}/monitor/sources",
            post(add_handler),
        )
        .route(
            "/organisations/{organisation}/monitor/sources/{source}/remove",
            post(remove_handler),
        )
        .route(
            "/organisations/{organisation}/monitor/sources/{source}/confirm",
            post(confirm_handler),
        )
        .route(
            "/organisations/{organisation}/monitor/sources/{source}/jobs",
            post(jobs_handler),
        )
        .route(
            "/organisations/{organisation}/monitor/sources/{source}/learn",
            post(learn_handler),
        )
        .route(
            "/organisations/{organisation}/monitor/sources/{source}/job-list",
            post(job_list_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/monitor",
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

fn outcome_of(a: &Json) -> Option<&str> {
    match a {
        Json::Obj(a) => match a.get("outcome") {
            Some(Json::Str(o)) => Some(o.as_str()),
            _ => None,
        },
        _ => None,
    }
}

async fn list_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let list = in_org!(state, signed, organisation, |tx, auth| {
        mon::steward(&tx, &auth).await?;
        mon::sources(&tx, auth.ring, &auth.ctx.tenant().to_string()).await?
    });
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "sources".to_string(),
        Json::Arr(list.iter().map(Source::to_json).collect()),
    )]))))
}

async fn add_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let body = Json::Obj(object_body(
        &signed.body,
        &[
            "name", "system", "address", "port", "tlsName", "auth", "login",
        ],
    )?);
    let added = in_org!(state, signed, organisation, |tx, auth| {
        let settings = crate::device_read::load(&tx, &auth.ctx.tenant().to_string())
            .await
            .map_err(SessionError::Db)?;
        // The Steward typed it, so they are told which field and why.
        let new = Source::from_json(&body).map_err(VaultError::NotAllowed)?;
        mon::add_source(&tx, &auth, &settings, new).await?
    });
    mon::forget(&organisation);
    Ok(json_response(added.to_json()))
}

async fn remove_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, source)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    in_org!(state, signed, organisation, |tx, auth| {
        mon::remove_source(&tx, &auth, &source).await?
    });
    mon::forget(&organisation);
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "removed".to_string(),
        Json::Bool(true),
    )]))))
}

async fn confirm_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, source)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["key"])?;
    let key = match m.remove("key") {
        Some(Json::Str(k)) if k.len() <= 64 => k,
        _ => return Err(malformed("key")),
    };
    let x = in_org!(state, signed, organisation, |tx, auth| {
        mon::confirm(&tx, &auth, &source, &key).await?
    });
    mon::forget(&organisation);
    Ok(json_response(x.to_json()))
}

async fn jobs_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, source)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["jobs"])?;
    let jobs = match m.remove("jobs") {
        Some(Json::Arr(a)) => mon::jobs_from(&a).map_err(VaultError::NotAllowed)?,
        _ => return Err(malformed("jobs")),
    };
    let x = in_org!(state, signed, organisation, |tx, auth| {
        mon::set_jobs(&tx, &auth, &source, jobs).await?
    });
    mon::forget(&organisation);
    Ok(json_response(x.to_json()))
}

async fn learn_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, source)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    object_body(&signed.body, &[])?;
    let transport = reader(&state)?;
    let present = state.device_reader.is_some();
    let (request, system) = in_org!(state, signed, organisation, |tx, auth| {
        let request = mon::prepare_learn(&tx, &auth, present, &source).await?;
        let system = mon::sources(&tx, auth.ring, &auth.ctx.tenant().to_string())
            .await?
            .into_iter()
            .find(|x| x.id == source)
            .map(|x| x.system)
            .ok_or(VaultError::NotAllowed("there is no such monitoring source"))?;
        (request, system)
    });
    let answer = reading::ask(transport.as_ref(), request).await?;
    let learned = mon::learned_from(&answer);
    if let Some(l) = &learned {
        in_org!(state, signed, organisation, |tx, auth| {
            mon::record_learned(&tx, auth.ring, &auth.ctx.tenant().to_string(), &source, l).await?
        });
    }
    let mut out = BTreeMap::new();
    if outcome_of(&answer) == Some("learned") {
        out.insert("outcome".to_string(), s("learned"));
        if let Some(l) = learned {
            out.insert("certificate".to_string(), s(&l));
        }
    } else {
        out.insert("outcome".to_string(), s("failed"));
        out.insert("failure".to_string(), mon::failure_words(system, &answer));
    }
    Ok(json_response(Json::Obj(out)))
}

async fn job_list_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, source)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    object_body(&signed.body, &[])?;
    let transport = reader(&state)?;
    let fk = state.fathom_key.clone();
    let present = state.device_reader.is_some();
    let (request, x) = in_org!(state, signed, organisation, |tx, auth| {
        let fk = fk.as_ref().ok_or(VaultError::NoServerKey)?;
        let request = mon::prepare_jobs(&tx, &auth, fk, present, &source).await?;
        let x = mon::sources(&tx, auth.ring, &auth.ctx.tenant().to_string())
            .await?
            .into_iter()
            .find(|x| x.id == source)
            .ok_or(VaultError::NotAllowed("there is no such monitoring source"))?;
        (request, x)
    });
    let answer = reading::ask(transport.as_ref(), request).await?;
    if let Some(l) = mon::learned_from(&answer) {
        in_org!(state, signed, organisation, |tx, auth| {
            mon::record_learned(&tx, auth.ring, &auth.ctx.tenant().to_string(), &source, &l).await?
        });
    }
    Ok(json_response(mon::source_answer(&x, Ok(&answer))))
}

/// Answered when there is nothing to show and why, so a design with no monitoring (the usual
/// case) or a person who cannot read it is told quietly and not with an error.
fn unavailable(why: &str) -> Response {
    json_response(Json::Obj(BTreeMap::from([
        ("sources".to_string(), Json::Arr(Vec::new())),
        ("unavailable".to_string(), s(why)),
    ])))
}

async fn status_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    // Read in memory first, for anyone who can read the design and only while reading is on for
    // the organisation; only a fresh read needs Draw. What is held is for this design alone.
    let held = in_org!(state, signed, organisation, |tx, auth| {
        reading::require(&tx, &auth, &design, crate::authority::Capability::Read).await?;
        let on = crate::device_read::load(&tx, &auth.ctx.tenant().to_string())
            .await
            .map_err(SessionError::Db)?
            .on;
        if on {
            Ok::<_, VaultError>(Some(mon::held(&auth.ctx.tenant().to_string(), &design)))
        } else {
            Ok(None)
        }
    });
    let held = match held {
        Ok(Some(h)) => h,
        Ok(None) => return Ok(unavailable("reading is off for this organisation")),
        Err(VaultError::NotAllowed(why)) => return Ok(unavailable(why)),
        Err(e) => return Err(e.into()),
    };
    if let Some(h) = held {
        return Ok(json_response(h));
    }
    let Some(transport) = state.device_reader.clone() else {
        return Ok(unavailable("this server does not read devices"));
    };
    let fk = state.fathom_key.clone();
    let present = true;
    let prepared = in_org!(state, signed, organisation, |tx, auth| {
        mon::prepare_status(&tx, &auth, fk.as_deref(), present, &design).await
    });
    let (prepared, devices) = match prepared {
        Ok(p) => p,
        Err(VaultError::NotAllowed(why)) => return Ok(unavailable(why)),
        Err(e) => return Err(e.into()),
    };
    let mut answers = Vec::new();
    for p in prepared {
        let one = match &p.request {
            Err(why) => mon::source_answer(&p.source, Err(why)),
            Ok(request) => match reading::ask(transport.as_ref(), request.clone()).await {
                Ok(mut a) => {
                    // Only this design's devices leave here, held or shown.
                    if let Json::Obj(m) = &mut a {
                        if let Some(r) = m.get_mut("reading") {
                            mon::narrow(r, &devices);
                        }
                    }
                    mon::source_answer(&p.source, Ok(&a))
                }
                Err(_) => mon::source_answer(&p.source, Err("the device reader did not answer")),
            },
        };
        answers.push(one);
    }
    let kept = Json::Obj(BTreeMap::from([(
        "sources".to_string(),
        Json::Arr(answers),
    )]));
    Ok(json_response(mon::hold(&organisation, &design, kept)))
}
