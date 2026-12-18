//! The Admin console rework's routes (ADR-0068 point 5, ADR-0108), merged inside the console's
//! exposure gate in `main.rs` beside `admin::router`. A module of its own so `admin.rs` does
//! not grow and the new surface reads in one file.
//!
//! - `GET  /admin/pending` — what waits for a second admin, and seats waiting for their setup
//!   code ([`crate::operators::OperatorStore::pending_for_console`]), as JSON.
//! - `POST /admin/operators/{request}/cancel` — empty body: cancel an operator request.
//! - `POST /admin/operators/{operator}/setup-code` — empty body: a new admin's setup code,
//!   answered once as `admin::invitation_response` answers an invitation.
//!
//! Health and Security are `admin_health`'s, merged here so `main.rs` names one router.
//!
//! Signing as the second admin uses the routes that already exist
//! (`POST /admin/operators/{request}/second`, `POST /admin/settings/{change}/second`).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use crate::admin::{invitation_response, ok, verify_session, AdminRefusal};
use crate::api::{Refusal, Signed};
use crate::client_address::ClientAddress;
use crate::crypto::hex;
use crate::operators::{ConsolePending, OperatorStore};
use crate::sessions::SessionStore;
use crate::wire::{obj, read_fields, str_or_null};

#[derive(Clone)]
pub struct AdminConsoleState {
    pub sessions: Arc<SessionStore>,
    pub operators: Arc<OperatorStore>,
    pub client_address: ClientAddress,
}

impl crate::signed::SignedRoutes for AdminConsoleState {
    fn sessions(&self) -> &SessionStore {
        &self.sessions
    }
    fn client_address(&self) -> &ClientAddress {
        &self.client_address
    }
}

pub fn router(state: AdminConsoleState) -> Router {
    let health = crate::admin_health::router(state.clone());
    Router::new()
        .route("/admin/pending", get(pending))
        .route("/admin/operators/{request}/cancel", post(cancel_operator))
        .route("/admin/operators/{operator}/setup-code", post(setup_code))
        .with_state(state)
        .merge(health)
}

async fn pending(
    State(state): State<AdminConsoleState>,
    signed: Signed,
) -> Result<Response, Refusal> {
    let session = verify_session(&state, &signed).await?;
    let found = state
        .operators
        .pending_for_console(&session)
        .await
        .map_err(AdminRefusal)?;
    Ok(json(pending_json(&found)))
}

/// The answer's shape, kept apart from the route so a test can read it without a server.
pub fn pending_json(p: &ConsolePending) -> Json {
    let operators = p
        .operators
        .iter()
        .map(|r| {
            obj([
                ("id", Json::Str(r.id.clone())),
                ("displayName", Json::Str(r.display_name.clone())),
                ("address", Json::Str(r.address.clone())),
                ("requestedBy", Json::Str(r.requested_by.clone())),
                ("requestedAt", Json::Int(r.requested_at_unix)),
                ("effectiveAt", Json::Int(r.effective_at_unix)),
                ("secondedBy", str_or_null(r.seconded_by.as_deref())),
                ("needsSecond", Json::Bool(r.needs_second)),
                ("youMaySign", Json::Bool(r.caller_may_sign)),
            ])
        })
        .collect();
    let settings = p
        .settings
        .iter()
        .map(|r| {
            obj([
                ("id", Json::Str(r.id.clone())),
                ("key", Json::Str(r.key.clone())),
                ("requestedBy", Json::Str(r.requested_by.clone())),
                ("effectiveAt", Json::Int(r.effective_at_unix)),
                ("secondedBy", str_or_null(r.seconded_by.as_deref())),
                ("needsSecond", Json::Bool(r.needs_second)),
                ("youMaySign", Json::Bool(r.caller_may_sign)),
                ("valueDigest", Json::Str(hex(&r.value_digest))),
                ("summary", Json::Str(r.summary.clone())),
            ])
        })
        .collect();
    let seats = p
        .seats
        .iter()
        .map(|s| {
            obj([
                ("operator", Json::Str(s.operator_id.clone())),
                ("displayName", Json::Str(s.display_name.clone())),
                ("address", Json::Str(s.address.clone())),
                ("requestedBy", Json::Str(s.requested_by.clone())),
                ("youMayHandOver", Json::Bool(s.caller_may_hand_over)),
            ])
        })
        .collect();
    obj([
        ("operators", Json::Arr(operators)),
        ("settings", Json::Arr(settings)),
        ("seats", Json::Arr(seats)),
    ])
}

async fn cancel_operator(
    State(state): State<AdminConsoleState>,
    Path(request): Path<String>,
    signed: Signed,
) -> Result<Response, Refusal> {
    let session = verify_session(&state, &signed).await?;
    read_fields(&signed.body, 0)?;
    state
        .operators
        .cancel_operator_request(&session, &request)
        .await
        .map_err(AdminRefusal)?;
    Ok(ok())
}

async fn setup_code(
    State(state): State<AdminConsoleState>,
    Path(operator): Path<String>,
    signed: Signed,
) -> Result<Response, Refusal> {
    let session = verify_session(&state, &signed).await?;
    read_fields(&signed.body, 0)?;
    let invitation = state
        .operators
        .hand_over_setup_code(&session, &operator)
        .await
        .map_err(AdminRefusal)?;
    Ok(invitation_response(&invitation))
}

pub(crate) fn json(body: Json) -> Response {
    (
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        body.to_canonical_bytes(),
    )
        .into_response()
}
