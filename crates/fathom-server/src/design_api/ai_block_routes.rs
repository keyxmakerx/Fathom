//! A design marked "never to a model" (`crate::design_ai_block`, ADR-0109 decision 4).
//!
//! - `GET /organisations/{organisation}/designs/{design}/ai-block` → `{"blocked", "mayClear"}`.
//!   Needs `read`.
//! - `POST …/ai-block`, body `{"blocked": bool}`. Marking needs `draw`; clearing, a Steward.

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use fathom_canon::Json;

use super::{
    begin_org, json_response, object_body, parse_design, DesignApiState, RouteError, Signed,
};
use crate::design_ai_block::{self, BlockError};
use crate::grants::Authority;
use crate::sessions::SessionError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new().route(
        "/organisations/{organisation}/designs/{design}/ai-block",
        get(get_handler).post(post_handler),
    )
}

fn answer(outcome: Result<Json, BlockError>) -> Result<Response, RouteError> {
    match outcome {
        Ok(j) => Ok(json_response(j)),
        Err(e) => match e.response() {
            Some(r) => Ok(r),
            None => match e {
                BlockError::Design(d) => Err(RouteError::Design(d)),
                BlockError::NotSteward => unreachable!("answered above"),
            },
        },
    }
}

async fn get_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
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
    let outcome = design_ai_block::status(&tx, &auth, design_id).await;
    if outcome.is_ok() {
        tx.commit().await.map_err(SessionError::Db)?;
    }
    answer(outcome)
}

async fn post_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["blocked"])?;
    let blocked = match m.remove("blocked") {
        Some(Json::Bool(b)) => b,
        _ => return Err(SessionError::Malformed("blocked").into()),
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
    let outcome = design_ai_block::set(&tx, &auth, design_id, blocked).await;
    if outcome.is_ok() {
        tx.commit().await.map_err(SessionError::Db)?;
    }
    answer(outcome)
}
