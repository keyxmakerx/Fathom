//! The engine versions a design reads with (ADR-0044 Rule 4; the rules are `crate::engine_pins`).
//!
//! - `GET /organisations/{organisation}/designs/{design}/engines`: what the design's browser gate
//!   loads (as `GET /engines/dictionaries`, with each engine's pin, the newest version and what
//!   it would change) and whether the caller is a Steward. Needs `read`.
//! - `GET …/engines/stamp`: only the digest of what the gate would load, which a tab checks before
//!   each paste and boots again when it differs. Needs `read`.
//! - `POST /organisations/{organisation}/designs/{design}/engines/pin`, body `{"engine": text,
//!   "version": n, "why": "read" | "choose"}`. `read`, after a paste (needs `draw`): pins the
//!   version the paste read with, if the design had none or its pin is no longer served.
//!   `choose` (a Steward): the version the design reads with from now on.
//!
//! A refusal says why in a sentence (`{"error": text}`), so the browser can show it as it is.

use axum::extract::{Path as PathExtractor, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::{
    begin_org, json_response, object_body, parse_design, str_field, DesignApiState, RouteError,
    Signed,
};
use crate::engine_pins::{self, PinError};
use crate::grants::Authority;
use crate::sessions::SessionError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/designs/{design}/engines",
            get(page_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/engines/stamp",
            get(stamp_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/engines/pin",
            post(pin_handler),
        )
}

fn no_engines() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        "this server has no engines loaded",
    )
        .into_response()
}

fn answer(outcome: Result<Json, PinError>) -> Result<Response, RouteError> {
    match outcome {
        Ok(j) => Ok(json_response(j)),
        Err(PinError::Design(e)) => Err(RouteError::Design(e)),
        Err(e) => Ok(e.response()),
    }
}

async fn page_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let Some(ctx) = state.engines.clone() else {
        return Ok(no_engines());
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, actx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &actx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let outcome = engine_pins::page(&tx, &auth, &ctx, design_id).await;
    if outcome.is_ok() {
        tx.commit().await.map_err(SessionError::Db)?;
    }
    answer(outcome)
}

async fn stamp_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let Some(ctx) = state.engines.clone() else {
        return Ok(no_engines());
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, actx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &actx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let outcome = engine_pins::stamp(&tx, &auth, &ctx, design_id).await;
    if outcome.is_ok() {
        tx.commit().await.map_err(SessionError::Db)?;
    }
    answer(outcome)
}

async fn pin_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["engine", "version", "why"])?;
    let engine = str_field(&mut m, "engine")?.ok_or(SessionError::Malformed("engine"))?;
    let version = match m.remove("version") {
        Some(Json::Int(v)) => i32::try_from(v).map_err(|_| SessionError::Malformed("version"))?,
        _ => return Err(SessionError::Malformed("version").into()),
    };
    let choose = match str_field(&mut m, "why")?.as_deref() {
        Some("read") => false,
        Some("choose") => true,
        _ => return Err(SessionError::Malformed("why").into()),
    };
    let Some(ctx) = state.engines.clone() else {
        return Ok(no_engines());
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, actx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &actx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let outcome = if choose {
        engine_pins::choose(&tx, &auth, &ctx, design_id, &engine, version).await
    } else {
        engine_pins::after_reading(&tx, &auth, &ctx, design_id, &engine, version).await
    };
    let outcome = outcome.map(|p| p.to_json());
    if outcome.is_ok() {
        tx.commit().await.map_err(SessionError::Db)?;
    }
    answer(outcome)
}
