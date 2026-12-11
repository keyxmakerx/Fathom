//! Shared Inventory views' routes (INV-1, migration 0105). The rules are in
//! `crate::shared_views`; these are plumbing in the faceplate templates' pattern.
//!
//! - `GET    /organisations/{o}/shared-views`: every view, oldest first, each
//!   `{id, name, kind, q, sorts: [{key, dir}], createdBy, mayChange}`. Any member.
//! - `POST   /organisations/{o}/shared-views`: body `{name, kind, q, sorts}`. Needs `draw`
//!   somewhere in the organisation. Answers the view made.
//! - `POST   /organisations/{o}/shared-views/{id}/rename`: body `{name}`. Its maker or a
//!   Steward. Answers the view under its new id.
//! - `DELETE /organisations/{o}/shared-views/{id}`: its maker or a Steward.
//! - `GET    /organisations/{o}/designs/{d}/shared-views`: the views shared with one design (d48),
//!   each as above plus `design`. Needs `read` on the design.
//! - `POST   /organisations/{o}/designs/{d}/shared-views`: body as above. Needs `draw` on the
//!   design. Rename and remove are the routes above; for such a view its maker must still draw on
//!   the design.

use axum::extract::{Path as PathExtractor, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use fathom_canon::Json;

use super::{
    begin_org, json_response, object_body, parse_design, str_field, DesignApiState, RouteError,
    Signed,
};
use crate::grants::Authority;
use crate::sessions::SessionError;
use crate::shared_views::{self, SharedView, ViewBody};

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/shared-views",
            get(list_handler).post(create_handler),
        )
        .route(
            "/organisations/{organisation}/shared-views/{view}",
            delete(remove_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/shared-views",
            get(list_design_handler).post(create_design_handler),
        )
        .route(
            "/organisations/{organisation}/shared-views/{view}/rename",
            post(rename_handler),
        )
}

fn malformed() -> RouteError {
    SessionError::Malformed("request body").into()
}

fn parse_view_id(text: &str) -> Result<String, RouteError> {
    fathom_id::Ulid::decode(text)
        .map(|u| u.to_string())
        .map_err(|_| SessionError::Malformed("view id").into())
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
    let found = shared_views::list(&tx, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        found.iter().map(SharedView::to_json).collect(),
    )))
}

async fn create_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    create(state, organisation, None, signed).await
}

async fn create_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    create(state, organisation, Some(design), signed).await
}

async fn list_design_handler(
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
    let (tx, ctx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let found = shared_views::list_for_design(&tx, &auth, design_id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        found.iter().map(SharedView::to_json).collect(),
    )))
}

/// One body for both lists: the organisation's, or one design's.
async fn create(
    state: DesignApiState,
    organisation: String,
    design: Option<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = design.as_deref().map(parse_design).transpose()?;
    let mut m = object_body(&signed.body, &["name", "kind", "q", "sorts"])?;
    let name = str_field(&mut m, "name")?.ok_or_else(malformed)?;
    let kind = str_field(&mut m, "kind")?.ok_or_else(malformed)?;
    let line = str_field(&mut m, "q")?.unwrap_or_default();
    let sorts = match m.remove("sorts") {
        None => Vec::new(),
        Some(Json::Arr(items)) => items,
        Some(_) => return Err(malformed()),
    };
    let body = ViewBody::new(&name, &kind, &line, sorts)?;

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
    let saved = match design_id {
        None => shared_views::create(&tx, &auth, body).await?,
        Some(d) => shared_views::create_for_design(&tx, &auth, d, body).await?,
    };
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(saved.to_json()))
}

async fn rename_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, view)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let id = parse_view_id(&view)?;
    let mut m = object_body(&signed.body, &["name"])?;
    let name = str_field(&mut m, "name")?.ok_or_else(malformed)?;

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
    let renamed = shared_views::rename(&tx, &auth, &id, &name).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(renamed.to_json()))
}

async fn remove_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, view)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let id = parse_view_id(&view)?;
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
    shared_views::remove(&tx, &auth, &id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
