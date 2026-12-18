//! **The one signed-request extractor**, for every router whose requests carry a session's
//! five signed headers (§4.1 clause (b), §4.2).
//!
//! Before this module, the header parsing lived in three routers (`api`, `design_api`,
//! `firmware`) and the verification step (`verify_pending`, then `check_session_address` in
//! the same transaction, then a commit whatever the outcome) in eight. All of them agreed, but
//! the next check a signed request needs would have had to be added eight times, and a router
//! that missed it would have been a way around it (code structure review, 11 Dec 2026, H2).
//!
//! A router's state implements [`SignedRoutes`] and its handlers take [`Signed`]. The routes
//! differ only in how much body they read and whether a request is a background one, and the
//! state says that through [`SignedRoutes::shape`] from method and path alone, before any
//! header is trusted.
//!
//! The AI surface (`ai_api::AiSigned`) is a different protocol, signed by an app's key rather
//! than a session's, and is not this extractor.

use axum::body::Bytes;
use axum::extract::{FromRequest, Request};
use axum::http::HeaderMap;
use deadpool_postgres::Transaction;

use crate::api::{
    Refusal, HEADER_COUNTER, HEADER_NONCE, HEADER_SESSION, HEADER_SIGNATURE, HEADER_TIMESTAMP,
    MAX_SIGNED_BODY,
};
use crate::client_address::ClientAddress;
use crate::crypto::unhex;
use crate::sessions::{PendingRequest, SessionError, SessionStore, SignedRequest, VerifiedSession};

/// How one route reads its request, decided from method and path before any header is trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteShape {
    /// The most body bytes read. The digest covers the whole body, so without a bound an
    /// unauthenticated caller chooses how much memory is spent before the signature is checked.
    pub body_cap: usize,
    /// A live stream or presence post: the person is not necessarily there, so the request
    /// does not refresh `last_seen_at` (ADR-0063 #13).
    pub background: bool,
}

impl Default for RouteShape {
    fn default() -> Self {
        Self {
            body_cap: MAX_SIGNED_BODY,
            background: false,
        }
    }
}

/// A router state whose handlers take [`Signed`].
pub trait SignedRoutes: Send + Sync {
    fn sessions(&self) -> &SessionStore;
    /// The one policy for a request's address (`crate::client_address`).
    fn client_address(&self) -> &ClientAddress;
    /// How much body this route reads, and whether it is a background request. `route_path`
    /// carries no query string. The default is [`MAX_SIGNED_BODY`], not background.
    fn shape(&self, _method: &str, _route_path: &str) -> RouteShape {
        RouteShape::default()
    }
}

/// Implements [`SignedRoutes`] for a router state whose requests all read at the default
/// [`RouteShape`]. Both parts are required: a state that names no session store, or no address
/// policy, does not compile, so a router cannot be added that skips either (the parts are fields
/// of the state, a dotted path where they sit in a nested one).
///
/// A state that needs its own [`SignedRoutes::shape`] writes the `impl` by hand.
///
/// ```
/// # use fathom_server::{client_address::ClientAddress, sessions::SessionStore};
/// # use fathom_server::signed::SignedRoutes;
/// struct State { sessions: SessionStore, address: ClientAddress }
/// fathom_server::impl_signed_routes!(State, sessions: sessions, client_address: address);
/// fn takes<S: SignedRoutes>() {}
/// takes::<State>();
/// ```
///
/// Leaving out the address policy is a compile error:
///
/// ```compile_fail
/// # use fathom_server::{client_address::ClientAddress, sessions::SessionStore};
/// struct State { sessions: SessionStore, address: ClientAddress }
/// fathom_server::impl_signed_routes!(State, sessions: sessions);
/// ```
///
/// So is leaving out the session store:
///
/// ```compile_fail
/// # use fathom_server::{client_address::ClientAddress, sessions::SessionStore};
/// struct State { sessions: SessionStore, address: ClientAddress }
/// fathom_server::impl_signed_routes!(State, client_address: address);
/// ```
#[macro_export]
macro_rules! impl_signed_routes {
    ($state:ty, sessions: $($sessions:ident).+, client_address: $($address:ident).+ $(,)?) => {
        impl $crate::signed::SignedRoutes for $state {
            fn sessions(&self) -> &$crate::sessions::SessionStore {
                &self.$($sessions).+
            }
            fn client_address(&self) -> &$crate::client_address::ClientAddress {
                &self.$($address).+
            }
        }
    };
}

/// A request whose signature, nonce and counter are checked and whose nonce is spent, waiting
/// for the transaction that verifies its session ([`Signed::verify`]).
pub struct Signed {
    /// The proof, waiting for the transaction that will check it.
    pub pending: PendingRequest,
    pub body: Bytes,
    /// This request's address as `ClientAddress` decided on arrival, captured here because
    /// handlers may consume the headers, so [`Signed::verify`] can check it (ADR-0057
    /// decision 7).
    pub address: String,
    /// The raw query string. It is signed (the signed path is `path_and_query`).
    pub query: Option<String>,
}

impl<S: SignedRoutes> FromRequest<S> for Signed {
    type Rejection = Refusal;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        Self::from_request_for(request, state).await
    }
}

impl Signed {
    /// The extractor's body, for a handler that reads something from the request before it
    /// is consumed.
    ///
    /// **Everything a signature covers is taken from the request itself**: method and path
    /// from the request line, the body digest from the bytes received, nonce, timestamp and
    /// counter from signed headers. Nothing reads a claim about who is calling: the session id
    /// names a row, and that row's public key is what the signature must verify under.
    ///
    /// **The path is `path_and_query`**, so a query string is signed too (§4.2 `LP(path)`);
    /// an unsigned, rewritable query would be a hole for the first route that takes a filter.
    pub async fn from_request_for<S: SignedRoutes + ?Sized>(
        request: Request,
        state: &S,
    ) -> Result<Self, Refusal> {
        let (parts, body) = request.into_parts();
        let method = parts.method.as_str().to_string();
        let query = parts.uri.query().map(str::to_string);
        let route_path = parts.uri.path().to_string();
        let path = parts
            .uri
            .path_and_query()
            .map(|p| p.as_str().to_string())
            .unwrap_or_else(|| route_path.clone());
        let headers = parts.headers;
        // Captured before the body is read (ADR-0057 decision 7), so it does not depend on how
        // much a later caller consumed.
        let address = state.client_address().of(&headers, &parts.extensions);

        // A missing or unreadable header is `NotSigned`, not `Malformed`: someone who presented
        // nothing is told to authenticate, and someone who presented rubbish must not learn
        // which header they got right.
        let unsigned = || Refusal::from(SessionError::NotSigned);
        let session_id = header_text(&headers, HEADER_SESSION).ok_or_else(unsigned)?;
        let nonce: [u8; 32] = header_hex(&headers, HEADER_NONCE)
            .and_then(|v| v.try_into().ok())
            .ok_or_else(unsigned)?;
        let unix_ms = header_number(&headers, HEADER_TIMESTAMP).ok_or_else(unsigned)?;
        let counter = header_number(&headers, HEADER_COUNTER).ok_or_else(unsigned)?;
        let signature: [u8; 64] = header_hex(&headers, HEADER_SIGNATURE)
            .and_then(|v| v.try_into().ok())
            .ok_or_else(unsigned)?;

        let shape = state.shape(&method, &route_path);
        let body = axum::body::to_bytes(body, shape.body_cap)
            .await
            .map_err(|_| Refusal::from(SessionError::Malformed("request body")))?;

        // The nonce is spent here in its own committed transaction, so a handler that fails or
        // rolls back cannot leave a replayable one.
        let pending = state
            .sessions()
            .begin_request(&SignedRequest {
                session_id: &session_id,
                method: &method,
                path: &path,
                body: &body,
                nonce,
                unix_ms,
                counter,
                signature,
            })
            .await?;
        let pending = if shape.background {
            pending.background()
        } else {
            pending
        };
        Ok(Self {
            pending,
            body,
            address,
            query,
        })
    }

    /// Run the rest of §4.1 clause (b) **inside `tx`**, so what the handler authorises next
    /// sees the snapshot the session was verified against.
    ///
    /// **Also checks this request's address against the session's bound one** (ADR-0057
    /// decision 7) in the same transaction: the row just advanced is locked until `tx`
    /// resolves, so a mismatch's ending must run here, never on another connection, which
    /// would wait on that lock forever.
    ///
    /// `verify` only borrows `tx`: an advanced counter, an idle death or an address-mismatch
    /// ending is undone if the caller rolls `tx` back. A route that may refuse after this
    /// uses [`Signed::verify_and_commit`] or [`Signed::verify_alone`].
    pub async fn verify<S: SignedRoutes + ?Sized>(
        &self,
        state: &S,
        tx: &Transaction<'_>,
    ) -> Result<VerifiedSession, SessionError> {
        let sessions = state.sessions();
        let session = sessions.verify_pending(tx, &self.pending).await?;
        sessions
            .check_session_address(tx, session.id(), &self.address)
            .await?;
        Ok(session)
    }

    /// As [`Signed::verify`], but commits `tx` whatever the outcome and hands it back on
    /// success, so an ending the verification made stands when the route refuses the request
    /// that found it.
    pub async fn verify_and_commit<'a, S: SignedRoutes + ?Sized>(
        &self,
        state: &S,
        tx: Transaction<'a>,
    ) -> Result<(VerifiedSession, Transaction<'a>), SessionError> {
        match self.verify(state, &tx).await {
            Ok(session) => Ok((session, tx)),
            Err(e) => {
                // The refusal stands either way; a commit that failed means the ending it
                // recorded did not, which an operator should be able to see.
                if let Err(commit) = tx.commit().await {
                    tracing::warn!(error = %commit, refusal = %e, "a refused request's session ending could not be committed");
                }
                Err(e)
            }
        }
    }

    /// As [`Signed::verify`], in a transaction of its own that is committed whatever the
    /// outcome: for a route that does its work outside one transaction.
    pub async fn verify_alone<S: SignedRoutes + ?Sized>(
        &self,
        state: &S,
    ) -> Result<VerifiedSession, SessionError> {
        let mut client = state.sessions().pool().get().await?;
        let tx = client.transaction().await?;
        let result = self.verify(state, &tx).await;
        tx.commit().await?;
        result
    }

    /// One query parameter, unescaped. Every value read through this is a bare integer or
    /// `true`/`1`, so no percent-decoding is needed.
    pub fn query_param(&self, key: &str) -> Option<&str> {
        let q = self.query.as_deref()?;
        q.split('&').find_map(|pair| {
            let mut parts = pair.splitn(2, '=');
            let name = parts.next()?;
            if name == key {
                Some(parts.next().unwrap_or(""))
            } else {
                None
            }
        })
    }
}

/// A header's value as text, or `None` when it is missing or not visible ASCII.
pub(crate) fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// A header's value as hex bytes.
pub(crate) fn header_hex(headers: &HeaderMap, name: &str) -> Option<Vec<u8>> {
    unhex(&header_text(headers, name)?)
}

/// A header's value as a whole number.
pub(crate) fn header_number(headers: &HeaderMap, name: &str) -> Option<i64> {
    header_text(headers, name)?.parse::<i64>().ok()
}
