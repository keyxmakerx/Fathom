//! Admin › Settings › Device reading — ADR-0082 §4.4, ADR-0088 item 4.
//!
//! Whether this server reads devices is an environment setting (`FATHOM_DEVICE_READ`, read at
//! start by [`crate::config`]), so the console only shows it and never changes it: changing it is
//! a restart on the host, which `docs/OPERATING.md` describes.
//!
//! `GET /admin/device-read`, operators only. Answer: `{"reader": bool, "server": bool}`, where
//! `server` is whether the operator allowed reading and `reader` whether the reader answered a
//! ping just now. Nothing about any organisation's switch or ranges is in it; those are the
//! Stewards'.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use fathom_canon::Json;

use crate::admin::AdminRefusal;
use crate::api::{Refusal, Signed};
use crate::client_address::ClientAddress;
use crate::device_read::{ping, Transport};
use crate::operators::OperatorError;
use crate::sessions::{PrincipalKind, SessionStore};

#[derive(Clone)]
pub struct DeviceReadAdminState {
    pub sessions: Arc<SessionStore>,
    pub client_address: ClientAddress,
    /// `None` when `FATHOM_DEVICE_READ` is off.
    pub reader: Option<Arc<dyn Transport>>,
}

impl crate::signed::SignedRoutes for DeviceReadAdminState {
    fn sessions(&self) -> &SessionStore {
        &self.sessions
    }
    fn client_address(&self) -> &ClientAddress {
        &self.client_address
    }
}

pub fn router(state: DeviceReadAdminState) -> Router {
    Router::new()
        .route("/admin/device-read", get(status))
        .with_state(state)
}

/// The answer's body, separate so a test can check it without a server.
pub fn answer(server: bool, reader: bool) -> Json {
    let mut map = std::collections::BTreeMap::new();
    map.insert("reader".to_owned(), Json::Bool(reader));
    map.insert("server".to_owned(), Json::Bool(server));
    Json::Obj(map)
}

async fn status(
    State(state): State<DeviceReadAdminState>,
    signed: Signed,
) -> Result<Response, Refusal> {
    let verified = signed.verify_alone(&state).await?;
    if verified.kind() != PrincipalKind::Operator {
        return Err(AdminRefusal(OperatorError::NotAnOperator).into());
    }
    let reader = match &state.reader {
        Some(t) => ping(t.as_ref()).await,
        None => false,
    };
    Ok((
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        answer(state.reader.is_some(), reader).to_canonical_bytes(),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_says_only_whether_the_server_reads_and_its_reader_answers() {
        assert_eq!(
            answer(true, false).to_canonical_bytes(),
            b"{\"reader\":false,\"server\":true}\n".to_vec()
        );
    }
}
