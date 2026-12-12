//! Shipping the trail to a log server, and who reads a folder's trail (sign-off d49, issue #49).
//! The rules are in [`crate::log_ship`] and [`crate::trail_reading`]; these are plumbing. A route
//! that talks to the log server (Look, Test) does it between two transactions, so no database
//! transaction is held open while the network answers.
//!
//! - `GET /organisations/{o}/log-shipping`: what the Steward's page shows ([`crate::log_ship::view`]).
//! - `POST /organisations/{o}/log-shipping`: body `{on, transport, host, port?, path?, level,
//!   pin?, credential?}`. `transport` is `syslog_tls` or `https_json`, `level` is `kinds`,
//!   `names` or `values`, `pin` the certificate's SHA-256 fingerprint as Look gave it.
//! - `POST /organisations/{o}/log-shipping/look`: body `{host, port?, transport?}`. Connects,
//!   reads the certificate the log server presents, and closes before anything is sent. Answers
//!   `{"fingerprint"}` or `{"error"}`.
//! - `POST /organisations/{o}/log-shipping/test`: sends one test entry with the saved settings.
//!   Answers `{"ok", "error"}`.
//! - `GET` and `POST /organisations/{o}/scopes/{scope}/trail-reading`: a folder's rule, body
//!   `{"drawAndUp": bool}` ([`crate::trail_reading`]); `GET /organisations/{o}/trail-reading`
//!   lists the folders whose own rule hides the trail.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::{
    begin_org, begin_org_keep, json_response, object_body, parse_scope, reopen_org, str_field,
    DesignApiState, RouteError, Signed,
};
use crate::grants::Authority;
use crate::invitations::InviteError;
use crate::log_ship::{self, Level, Request, Transport};
use crate::sessions::SessionError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/log-shipping",
            get(view_handler).post(set_handler),
        )
        .route(
            "/organisations/{organisation}/log-shipping/look",
            post(look_handler),
        )
        .route(
            "/organisations/{organisation}/log-shipping/test",
            post(test_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/trail-reading",
            get(trail_view_handler).post(trail_set_handler),
        )
        .route(
            "/organisations/{organisation}/trail-reading",
            get(trail_list_handler),
        )
}

fn malformed(what: &'static str) -> RouteError {
    SessionError::Malformed(what).into()
}

/// A port in a body: absent means the transport's default.
fn port_field(m: &mut BTreeMap<String, Json>, transport: Transport) -> Result<u16, RouteError> {
    match m.remove("port") {
        None | Some(Json::Null) => Ok(log_ship::default_port(transport)),
        Some(Json::Int(p)) => u16::try_from(p)
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| malformed("port")),
        Some(_) => Err(malformed("port")),
    }
}

fn transport_field(m: &mut BTreeMap<String, Json>) -> Result<Option<Transport>, RouteError> {
    match str_field(m, "transport")? {
        None => Ok(None),
        Some(t) => Transport::parse(&t)
            .map(Some)
            .ok_or_else(|| malformed("transport")),
    }
}

/// A host as the operator would list it: a DNS name or an address, lower case, nothing else.
fn host_field(m: &mut BTreeMap<String, Json>) -> Result<String, RouteError> {
    let host = str_field(m, "host")?.ok_or_else(|| malformed("host"))?;
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b':')
    {
        return Err(malformed("host"));
    }
    Ok(host)
}

macro_rules! authority {
    ($state:expr, $ctx:expr, $tenant_key:expr) => {
        Authority {
            ring: &$state.ring,
            ctx: &$ctx,
            tenant_key: &$tenant_key,
            watch: &$state.watch,
        }
    };
}

async fn view_handler(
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
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = authority!(state, ctx, tenant_key);
    let answer = log_ship::view(&tx, &auth, &state.log_ship).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

async fn set_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(
        &signed.body,
        &[
            "on",
            "transport",
            "host",
            "port",
            "path",
            "level",
            "pin",
            "credential",
        ],
    )?;
    let Some(Json::Bool(on)) = m.remove("on") else {
        return Err(malformed("on"));
    };
    let transport = transport_field(&mut m)?.ok_or_else(|| malformed("transport"))?;
    let host = host_field(&mut m)?;
    let port = port_field(&mut m, transport)?;
    let path = match transport {
        Transport::HttpsJson => str_field(&mut m, "path")?.unwrap_or_default(),
        // Syslog has no path; one sent is dropped rather than kept unused.
        Transport::SyslogTls => {
            let _ = str_field(&mut m, "path")?;
            String::new()
        }
    };
    let level = str_field(&mut m, "level")?
        .and_then(|l| Level::parse(&l))
        .ok_or_else(|| malformed("level"))?;
    let pin = match m.remove("pin") {
        None | Some(Json::Null) => None,
        Some(Json::Str(text)) => {
            Some(crate::outbound_tls::parse_fingerprint(&text).ok_or_else(|| malformed("pin"))?)
        }
        Some(_) => return Err(malformed("pin")),
    };
    let credential = match transport {
        Transport::HttpsJson => str_field(&mut m, "credential")?.filter(|c| !c.is_empty()),
        Transport::SyslogTls => {
            let _ = str_field(&mut m, "credential")?;
            None
        }
    };
    let req = Request {
        on,
        transport,
        host,
        port,
        path,
        level,
        pin,
        credential,
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = authority!(state, ctx, tenant_key);
    let answer = log_ship::set(
        &tx,
        &auth,
        &state.log_ship,
        state.fathom_key.as_deref(),
        req,
    )
    .await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

async fn look_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["host", "port", "transport"])?;
    let transport = transport_field(&mut m)?.unwrap_or(Transport::SyslogTls);
    let host = host_field(&mut m)?;
    let port = port_field(&mut m, transport)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    {
        let (tx, ctx, tenant_key, _session) =
            begin_org_keep(&state, &signed, &mut client, &organisation).await?;
        let auth = authority!(state, ctx, tenant_key);
        log_ship::check_look(&tx, &auth, &state.log_ship, &host).await?;
        tx.commit().await.map_err(SessionError::Db)?;
    }
    // The connection is dropped back to the pool before the network round.
    drop(client);
    let answer = match crate::outbound_tls::look(&host, port, state.log_ship.loopback).await {
        Ok(fp) => BTreeMap::from([(
            "fingerprint".to_string(),
            Json::Str(crate::outbound_tls::fingerprint_text(&fp)),
        )]),
        Err(why) => BTreeMap::from([("error".to_string(), Json::Str(why.0))]),
    };
    Ok(json_response(Json::Obj(answer)))
}

async fn test_handler(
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
    let (test, session) = {
        let (tx, ctx, tenant_key, session) =
            begin_org_keep(&state, &signed, &mut client, &organisation).await?;
        let auth = authority!(state, ctx, tenant_key);
        let test = log_ship::prepare_test(&tx, &auth, state.fathom_key.as_deref()).await?;
        tx.commit().await.map_err(SessionError::Db)?;
        (test, session)
    };
    if !state
        .log_ship
        .allows(&test.organisation, &test.settings.host)
    {
        // The operator took the host off the list since it was saved.
        return Err(InviteError::NotOpen(
            "that host is no longer one this server's operator lists for log shipping",
        )
        .into());
    }
    // The connection goes back to the pool for the network round.
    drop(client);
    let result = log_ship::run_test(&test, &state.log_ship).await;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = reopen_org(&state, &session, &mut client, &organisation).await?;
    let auth = authority!(state, ctx, tenant_key);
    let answer = log_ship::finish_test(&tx, &auth, &result).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

async fn trail_view_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let scope = parse_scope(&scope)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = authority!(state, ctx, tenant_key);
    let answer = crate::trail_reading::view(&tx, &auth, scope).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

async fn trail_set_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let scope = parse_scope(&scope)?;
    let mut m = object_body(&signed.body, &["drawAndUp"])?;
    let Some(Json::Bool(draw_and_up)) = m.remove("drawAndUp") else {
        return Err(malformed("drawAndUp"));
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = authority!(state, ctx, tenant_key);
    let answer = crate::trail_reading::set(&tx, &auth, scope, draw_and_up).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

async fn trail_list_handler(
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
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = authority!(state, ctx, tenant_key);
    let answer = crate::trail_reading::list(&tx, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}
