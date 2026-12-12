//! The organisation's drawn models' routes (d62, ADR-0101). The rules are `crate::drawn_models`';
//! these are plumbing.
//!
//! - `GET  /organisations/{o}/drawn-models`: `{"steward": bool, "versions": [{id, version,
//!   createdBy, createdAt, drawing, signedBy}]}`, every version of every model, oldest first.
//!   Any member.
//! - `POST /organisations/{o}/drawn-models`: body `{"drawing", "model"?, "base"?}`. Without
//!   `model`, a new model at version 1; with it, the next version, refused with 409 unless the
//!   model is still at `base`. Needs `draw` somewhere in the organisation. Answers the version.
//! - `POST /organisations/{o}/drawn-models/{id}/versions/{v}/sign`: a Steward of the
//!   organisation who did not save that version. 204.

use axum::extract::{Path as PathExtractor, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::{begin_org, json_response, object_body, DesignApiState, RouteError, Signed};
use crate::drawn_models;
use crate::grants::{self, Authority};
use crate::sessions::SessionError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/drawn-models",
            get(list_handler).post(save_handler),
        )
        .route(
            "/organisations/{organisation}/drawn-models/{model}/versions/{version}/sign",
            post(sign_handler),
        )
}

fn parse_model_id(text: &str) -> Result<String, SessionError> {
    fathom_id::Ulid::decode(text)
        .map(|u| u.to_string())
        .map_err(|_| SessionError::Malformed("model id"))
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
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let versions = drawn_models::list(&tx, &auth).await?;
    let steward = grants::is_steward(&tx, &auth)
        .await
        .map_err(crate::designs::DesignError::Authority)?;
    tx.commit().await.map_err(SessionError::Db)?;
    let mut m = std::collections::BTreeMap::new();
    m.insert("steward".to_string(), Json::Bool(steward));
    m.insert(
        "versions".to_string(),
        Json::Arr(
            versions
                .iter()
                .map(drawn_models::ModelVersion::to_json)
                .collect(),
        ),
    );
    Ok(json_response(Json::Obj(m)))
}

async fn save_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["drawing", "model", "base"])?;
    let drawing = m
        .remove("drawing")
        .ok_or(SessionError::Malformed("request body"))?;
    let model = match m.remove("model") {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(parse_model_id(&s)?),
        Some(_) => return Err(SessionError::Malformed("request body").into()),
    };
    let base = match m.remove("base") {
        None | Some(Json::Null) => None,
        Some(Json::Int(n)) => Some(i32::try_from(n).map_err(|_| SessionError::Malformed("base"))?),
        Some(_) => return Err(SessionError::Malformed("request body").into()),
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
    let saved = drawn_models::save(&tx, &auth, model.as_deref(), base, drawing).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(saved.to_json()))
}

async fn sign_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, model, version)): PathExtractor<(String, String, i32)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let model = parse_model_id(&model)?;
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
    drawn_models::sign(&tx, &auth, &model, version).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
