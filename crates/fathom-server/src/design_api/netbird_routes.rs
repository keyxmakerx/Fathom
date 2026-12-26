//! Reading NetBird's routes (ADR-0114; migration 0335). The rules are in [`crate::netbird_read`];
//! these are plumbing. The reader is asked between two transactions, so none is held open while
//! NetBird answers (a read can take over a minute).
//!
//! - `GET /organisations/{o}/netbird`: `{publicHosts, hosts}`, a Steward's.
//! - `POST /organisations/{o}/netbird/public-hosts`: body `{on}`, a Steward turns named public
//!   hosts on or off for the organisation.
//! - `POST /organisations/{o}/netbird/hosts`: a Steward lists a host, body as
//!   [`crate::netbird_read::Host::from_json`].
//! - `POST /organisations/{o}/netbird/hosts/{id}/remove`, `.../routes` (`{on}`), `.../confirm`
//!   (`{keys: [last 16 hex, ...]}`): a Steward's.
//! - `POST /organisations/{o}/netbird/hosts/{id}/learn`: first contact, which sends no token.
//!   Answers `{outcome: "learned", certificate, issuers}` or `{outcome: "failed", failure}`.
//! - `POST /organisations/{o}/designs/{d}/netbird/hosts/{id}/read`: reads now. Answers
//!   `{outcome: "read", reading, incomplete, failed, drops, notModelled, withheld, ...}` or
//!   `{outcome: "failed", failure}`. Nothing is stored and nothing is applied to the design.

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
use crate::netbird_read::{self as nb, Host};
use crate::sessions::SessionError;
use crate::vault::VaultError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route("/organisations/{organisation}/netbird", get(list_handler))
        .route(
            "/organisations/{organisation}/netbird/public-hosts",
            post(public_handler),
        )
        .route(
            "/organisations/{organisation}/netbird/hosts",
            post(add_handler),
        )
        .route(
            "/organisations/{organisation}/netbird/hosts/{host}/remove",
            post(remove_handler),
        )
        .route(
            "/organisations/{organisation}/netbird/hosts/{host}/routes",
            post(routes_handler),
        )
        .route(
            "/organisations/{organisation}/netbird/hosts/{host}/confirm",
            post(confirm_handler),
        )
        .route(
            "/organisations/{organisation}/netbird/hosts/{host}/learn",
            post(learn_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/netbird/hosts/{host}/read",
            post(read_handler),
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

fn flag(m: &mut BTreeMap<String, Json>, key: &'static str) -> Result<bool, RouteError> {
    match m.remove(key) {
        Some(Json::Bool(b)) => Ok(b),
        _ => Err(malformed(key)),
    }
}

async fn list_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (on, list) = in_org!(state, signed, organisation, |tx, auth| {
        nb::steward(&tx, &auth).await?;
        let o = auth.ctx.tenant().to_string();
        (
            nb::public_hosts_on(&tx, &o).await?,
            nb::hosts(&tx, &o).await?,
        )
    });
    Ok(json_response(Json::Obj(BTreeMap::from([
        ("publicHosts".to_string(), Json::Bool(on)),
        (
            "hosts".to_string(),
            Json::Arr(list.iter().map(Host::to_json).collect()),
        ),
    ]))))
}

async fn public_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["on"])?;
    let on = flag(&mut m, "on")?;
    in_org!(state, signed, organisation, |tx, auth| {
        nb::set_public_hosts(&tx, &auth, on).await?
    });
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "publicHosts".to_string(),
        Json::Bool(on),
    )]))))
}

async fn add_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let body = Json::Obj(object_body(
        &signed.body,
        &["name", "host", "address", "trust", "routes", "login"],
    )?);
    let added = in_org!(state, signed, organisation, |tx, auth| {
        let settings = crate::device_read::load(&tx, &auth.ctx.tenant().to_string())
            .await
            .map_err(SessionError::Db)?;
        // The Steward typed it, so they are told which field and why.
        let new = Host::from_json(&body).map_err(VaultError::NotAllowed)?;
        nb::add_host(&tx, &auth, &settings, new).await?
    });
    Ok(json_response(added.to_json()))
}

async fn remove_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, host)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    in_org!(state, signed, organisation, |tx, auth| {
        nb::remove_host(&tx, &auth, &host).await?
    });
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "removed".to_string(),
        Json::Bool(true),
    )]))))
}

async fn routes_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, host)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["on"])?;
    let on = flag(&mut m, "on")?;
    in_org!(state, signed, organisation, |tx, auth| {
        nb::set_routes(&tx, &auth, &host, on).await?
    });
    Ok(json_response(Json::Obj(BTreeMap::from([(
        "routes".to_string(),
        Json::Bool(on),
    )]))))
}

async fn confirm_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, host)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["keys"])?;
    let keys = match m.remove("keys") {
        Some(Json::Arr(a)) if a.len() <= 8 => a
            .into_iter()
            .map(|k| match k {
                Json::Str(k) if k.len() <= 64 => Ok(k),
                _ => Err(malformed("keys")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(malformed("keys")),
    };
    let h = in_org!(state, signed, organisation, |tx, auth| {
        nb::confirm(&tx, &auth, &host, &keys).await?
    });
    Ok(json_response(h.to_json()))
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

fn failure_of(a: &Json) -> Json {
    match a {
        Json::Obj(a) => {
            let mut f = a.get("failure").cloned().unwrap_or(Json::Null);
            nb::pass(&mut f);
            f
        }
        _ => Json::Null,
    }
}

async fn learn_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, host)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    object_body(&signed.body, &[])?;
    let transport = reader(&state)?;
    let present = state.device_reader.is_some();
    let request = in_org!(state, signed, organisation, |tx, auth| {
        nb::prepare_learn(&tx, &auth, present, &host).await?
    });
    let answer = reading::ask(transport.as_ref(), request).await?;
    let learned = nb::learned_from(&answer);
    if let Some(l) = &learned {
        in_org!(state, signed, organisation, |tx, auth| {
            nb::record_learned(&tx, &auth.ctx.tenant().to_string(), &host, l).await?
        });
    }
    let mut out = BTreeMap::from([(
        "outcome".to_string(),
        s(if outcome_of(&answer) == Some("learned") {
            "learned"
        } else {
            "failed"
        }),
    )]);
    if let Some(Json::Obj(l)) = learned {
        out.extend(l);
    }
    if outcome_of(&answer) != Some("learned") {
        out.insert("failure".to_string(), failure_of(&answer));
    }
    Ok(json_response(Json::Obj(out)))
}

async fn read_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, host)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    object_body(&signed.body, &[])?;
    let transport = reader(&state)?;
    let fk = state.fathom_key.clone();
    let present = state.device_reader.is_some();
    let request = in_org!(state, signed, organisation, |tx, auth| {
        let fk = fk.as_ref().ok_or(VaultError::NoServerKey)?;
        nb::prepare_read(&tx, &auth, fk, present, &design, &host).await?
    });
    let answer = reading::ask(transport.as_ref(), request).await?;
    if outcome_of(&answer) == Some("read") {
        return Ok(json_response(nb::read_answer(&answer)));
    }
    // A stop that names a certificate is kept, so the Steward can see what changed.
    if let Some(l) = nb::learned_from(&answer) {
        in_org!(state, signed, organisation, |tx, auth| {
            nb::record_learned(&tx, &auth.ctx.tenant().to_string(), &host, &l).await?
        });
    }
    Ok(json_response(Json::Obj(BTreeMap::from([
        ("outcome".to_string(), s("failed")),
        ("failure".to_string(), failure_of(&answer)),
    ]))))
}
