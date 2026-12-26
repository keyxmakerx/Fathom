//! The drawing surface's HTTP endpoints: list, open, save, history and verify for
//! a design, plus read-only access to the equipment catalogue.
//!
//! `docs/PHASE-2-STORAGE-DESIGN.md` §11.2 (verify's three outcomes), §7 (tenant
//! isolation); `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §3.4 (`authorise_account`'s
//! seven steps), §9 (the audit spool's degrade table). `src/api.rs` is the
//! pattern; `sessions.rs`, `designs.rs`, `grants.rs` hold the rules.
//!
//! Its own state and router: `api::router` and [`api::ApiState`] are untouched.
//! [`DesignApiState`] has its own [`Signed`] extractor (see its doc for what
//! `src/main.rs` must hand in).
//!
//! # One transaction for verification, authorisation and the act
//!
//! Every handler that acts on a design opens one transaction, calls
//! [`Signed::verify`] in it, and passes it and the [`Authority`] to
//! [`designs::write_version_in_tx`], [`designs::read_version_in_tx`],
//! [`designs::verify_design_in_tx`] or
//! [`designs::create_design_with_first_version_in_tx`]. Each re-checks the grant
//! immediately before touching `design_payload` or `chain_entries`; the handler
//! commits only after the act. With separate transactions, a grant revoked between
//! check and act would change nothing (`tests/design_api.rs`).
//!
//! # A design the caller cannot see is absent, not forbidden
//!
//! [`list_designs_handler`] filters every row through `grants::authorise_account`
//! and omits designs without capability; a `403`-flavoured entry would reveal how
//! many exist.
//!
//! For one design named directly, [`authorise_on_design`] checks the design's own
//! scope when it exists and the *organisation's* (`None`) when not, so both give
//! the identical [`grants::AuthorityError::NotAuthorised`]. Only a caller who
//! clears it reaches `designs.rs`, where a missing design answers
//! `DesignError::NoSuchDesign`: safe, since clearing proved standing here.
//!
//! # Wire format: canonical JSON for documents, raw bytes for the payload
//!
//! Lists, history and the verification report are each one `fathom_canon::Json`
//! value rendered by `to_canonical_bytes` as `application/json` (`fathom-canon`
//! has no `serde`). **The source documents were silent on this; it is a decision
//! recorded only here.** A design's payload is the exception: [`open_design_handler`]
//! serves it as `application/octet-stream`, verbatim, with version and schema
//! version in headers (storage §3: "whole payload, not per field"; an envelope
//! would only cost a re-parse).
//!
//! # The body size limit is per route
//!
//! `api::MAX_SIGNED_BODY` is one mebibyte. [`Signed`] raises it **only for a save
//! and a create**, matched on method and path alone ([`is_large_body_route`])
//! before any header is trusted or body byte read. Reading everything at
//! [`designs::MAX_PAYLOAD_BYTES`] plus four (64 MiB) let a caller with no session,
//! only well-shaped invented headers, make the process buffer 64 MiB on a plain
//! `GET`: `begin_request`, where the nonce is spent and the signature checked, runs
//! after the read.
//!
//! **This narrows the surface; it does not close it.** On `POST .../versions` and
//! `POST .../scopes/{scope}/designs` an unauthenticated caller can still make the
//! process buffer 64 MiB, since the signature covers the whole body's digest and
//! cannot be checked before the read. Worse, [`validate_payload`] parses a full
//! [`Graph`] and runs [`fathom_workspace::find_credential`] BEFORE `signed.verify`, so such a caller
//! also spends CPU. Not fixed here: it needs a session lookup before the body read
//! (a shape this crate lacks) or `api.rs`'s source rate-limit bucket.
//!
//! # The catalogue sits behind a session, and nowhere else
//!
//! Public reference data: no tenant context, no capability check, but a verified
//! [`Signed`] request is still required (*"it still sits behind a session like
//! everything else."*). [`load_catalogue`] reads
//! `<root>/corpus/catalogue/<vendor>/*.yaml` and needs `<root>/schema` beside it
//! (`fathom_corpus::catalogue::Catalogue::load_platform`). Whatever builds a
//! [`DesignApiState`] supplies the root, today `config.schema_root`'s parent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as PathExtractor, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::Router;
use deadpool_postgres::Transaction;
use sha2::{Digest, Sha256};

use fathom_canon::Json;
use fathom_corpus::catalogue::{Catalogue, CatalogueError, Face, Model, Port, PsuSlot, Role, Row};
use fathom_corpus::model::ExplainerEntry;

use crate::api;
use crate::audit;
use crate::authority::Capability;
use crate::cable_views;
use crate::chain;
use crate::corrections;
use crate::counts;
use crate::crypto;
use crate::crypto::hex;
use crate::crypto::unhex;
use crate::design_payload::{read_u32_le, schema_version_as_u32, validate_payload};
use crate::designs::{self, DesignError};
use crate::faceplate_templates;
use crate::field_defs;
use crate::grants::{self, Authority, EpochWatch};
use crate::invitations::{self, BatchReason, InviteError};
use crate::keys::KeyRing;
use crate::live::{self, Live};
use crate::repo::{self, DesignId, OrganisationId, ScopeId, TenantContext};
use crate::sessions::{self, SessionError, SessionStore, VerifiedSession};
use crate::teaching;
use crate::wire::parse_scope;

// ---- State ----

/// Everything this module's routes need. Not [`api::ApiState`]; see the module
/// doc.
#[derive(Clone)]
pub struct DesignApiState {
    pub sessions: Arc<SessionStore>,
    pub watch: Arc<EpochWatch>,
    pub ring: Arc<KeyRing>,
    /// `vault.key`: Fathom's copies of the logins people let it use (ADR-0071 part two).
    /// `None` on an install whose keys volume predates it: those acts answer 503 and say so.
    pub fathom_key: Option<Arc<crate::vault_fathom::FathomKey>>,
    /// How the server reaches people's outside vaults (ADR-0071 part four).
    pub outside: Arc<crate::vault_outside::Outside>,
    /// The catalogue, loaded once at startup: read-only reference data, so every
    /// request reads the same `Vec`, not the filesystem. Built by [`load_catalogue`].
    pub catalogue: Arc<Vec<Model>>,
    /// The explainers (`corpus/explainers/`), loaded once at startup like the
    /// catalogue. Built by [`load_explainers`]; ADR-0066 item 1.1.
    pub explainers: Arc<Vec<ExplainerEntry>>,
    /// ADR-0057 decision 7. The same policy as every route's state
    /// (`src/client_address.rs`): design payload and vault ciphertext are what §4.1
    /// clause (b) protects, so this plane is checked too.
    pub client_address: crate::client_address::ClientAddress,
    /// Live co-editing (ADR-0063): the design heads, the stream hub, the limits.
    pub live: Arc<Live>,
    /// The two caps on steward invitations. [`invitations::Limits::STANDARD`] in
    /// production; a test lowers them.
    pub invitation_limits: invitations::Limits,
    /// The AI connector's settings (ADR-0072 decision 13), for Allow on its sign-in page;
    /// `None` when `FATHOM_AI_PUBLIC_URL` is unset.
    pub ai_connector: Option<Arc<crate::oauth::Connector>>,
    /// ADR-0078: the operator's Termix, told to a signed-in browser; `None` when
    /// `FATHOM_TERMIX_URL` is unset.
    pub termix: Option<crate::termix::Termix>,
    /// ADR-0082: the device reader, when the operator set `FATHOM_DEVICE_READ=on`; `None`
    /// means no organisation can turn reading on and nothing is sent to a reader.
    pub device_reader: Option<Arc<dyn crate::device_read::Transport>>,
    /// ADR-0044: the installed engines' checks and the image's engines, for the version each
    /// design reads with (`engine_pins.rs`). `None` answers those routes 503.
    pub engines: Option<Arc<crate::engines::EngineContext>>,
    /// Sign-off d49: the operator's log servers and the bounds on what waits for them.
    pub log_ship: Arc<crate::log_ship::LogShipConfig>,
    /// How much of the stored-picture count one request may do before it stops and says where to
    /// continue. [`crate::picture_count::Budget::STANDARD`] in production; a test lowers it.
    pub picture_count_budget: crate::picture_count::Budget,
}

/// Read every vendor directory under `<root>/corpus/catalogue/` into one flat
/// list of models. `root` needs a `schema/` directory beside `corpus/`, because
/// `Catalogue::load_platform` checks each model's vendor against the schema
/// tree's vendor list.
pub fn load_catalogue(root: &Path) -> Result<Vec<Model>, CatalogueError> {
    let dir = root.join("corpus").join("catalogue");
    let read = std::fs::read_dir(&dir).map_err(|e| CatalogueError {
        file: dir.display().to_string(),
        line: 0,
        gate: fathom_corpus::catalogue::CatalogueGate::Parse,
        message: format!("read_dir: {e}"),
    })?;
    let mut vendors: Vec<String> = read
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    vendors.sort();

    let mut models = Vec::new();
    for vendor in vendors {
        let catalogue = Catalogue::load_platform(root, &vendor)?;
        models.extend(catalogue.models().iter().cloned());
    }
    Ok(models)
}

// ---- The router ----

/// This module's routes, to `merge` into the main router; nothing is added to
/// `api::router`.
pub fn router(state: DesignApiState) -> Router {
    Router::new()
        .route("/organisations", get(list_organisations_handler))
        .route(
            "/organisations/{organisation}/designs",
            get(list_designs_handler),
        )
        .route(
            "/organisations/{organisation}/scopes",
            get(list_scopes_handler).post(create_scope_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/designs",
            post(create_design_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/place",
            post(set_scope_place_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/access",
            get(access_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/grants/propose",
            post(propose_share_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/grants/sign",
            post(sign_share_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/grants/{grant}/revoke",
            get(revoke_bytes_handler).post(revoke_share_handler),
        )
        .route(
            "/organisations/{organisation}/scopes/{scope}/grants/{grant}/second",
            get(second_view_handler).post(second_grant_handler),
        )
        .route(
            "/organisations/{organisation}/stewards/propose",
            post(propose_steward_handler),
        )
        .route(
            "/organisations/{organisation}/stewards/sign",
            post(sign_steward_handler),
        )
        .route(
            "/organisations/{organisation}/grants/{grant}/revoke",
            get(revoke_root_bytes_handler).post(revoke_root_handler),
        )
        .route(
            "/organisations/{organisation}/grants/{grant}/second",
            get(second_view_any_scope_handler).post(second_grant_any_scope_handler),
        )
        .route(
            "/organisations/{organisation}/invitations",
            get(list_invitations_handler).post(issue_invitation_handler),
        )
        .route(
            "/organisations/{organisation}/invitations/confirm/propose",
            post(propose_confirm_handler),
        )
        .route(
            "/organisations/{organisation}/invitations/confirm",
            post(confirm_handler),
        )
        .route(
            "/organisations/{organisation}/invitations/{invitation}/cancel",
            post(cancel_invitation_handler),
        )
        .route(
            "/organisations/{organisation}/invitations/{invitation}/refuse",
            post(refuse_invitation_handler),
        )
        .route("/organisations/{organisation}/people", get(people_handler))
        .route(
            "/organisations/{organisation}/people/{account}/type-it-yourself",
            post(type_it_yourself_handler),
        )
        .route(
            "/organisations/{organisation}/people/{account}/termix",
            post(member_termix_handler),
        )
        .route(
            "/organisations/{organisation}/termix",
            get(termix_handler).post(organisation_termix_handler),
        )
        .route(
            "/organisations/{organisation}/device-read",
            get(device_read_handler).post(device_read_set_handler),
        )
        .route(
            "/organisations/{organisation}/termix/fetch",
            post(termix_fetch_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}",
            get(open_design_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/name",
            post(rename_design_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/folder",
            post(move_design_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/versions",
            post(save_design_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/changes",
            post(post_change_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/live",
            get(live_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/presence",
            post(presence_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/pointer",
            post(pointer_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/history",
            get(history_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/verify",
            get(verify_design_handler),
        )
        .route(
            "/organisations/{organisation}/field-definitions",
            get(list_field_definitions_handler).post(create_field_definition_handler),
        )
        .route(
            "/organisations/{organisation}/field-definitions/{definition}",
            patch(update_field_definition_handler),
        )
        .route(
            "/organisations/{organisation}/field-definitions/{definition}/archive",
            post(archive_field_definition_handler),
        )
        .route(
            "/organisations/{organisation}/faceplate-templates",
            get(list_templates_handler).post(create_template_handler),
        )
        .route(
            "/organisations/{organisation}/faceplate-templates/{template}",
            delete(remove_template_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/cable-view",
            get(get_cable_view_handler).put(put_cable_view_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/corrections",
            get(list_corrections_handler).post(create_correction_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/corrections/{correction}/accept",
            post(accept_correction_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/corrections/{correction}/dismiss",
            post(dismiss_correction_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/corrections/{correction}/reopen",
            post(reopen_correction_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/counts",
            get(list_counts_handler).post(start_count_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/counts/{count}",
            get(get_count_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/counts/{count}/scans",
            post(add_scan_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/counts/{count}/finish",
            post(finish_count_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/counts/{count}/accept",
            post(accept_count_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/counts/{count}/dismiss",
            post(dismiss_count_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/verified",
            get(last_verified_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/files",
            post(store_file_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/files/v2",
            post(store_file_v2_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/files/{file}",
            get(read_file_handler).delete(delete_file_handler),
        )
        .route(
            "/organisations/{organisation}/pictures/count",
            get(picture_count_handler),
        )
        .route(
            "/organisations/{organisation}/pictures/count/{after}",
            get(picture_count_after_handler),
        )
        .route("/catalogue/models", get(catalogue_list_handler))
        .route("/learn/explainers", get(explainers_handler))
        .route(
            "/catalogue/models/{vendor}/{model}",
            get(catalogue_model_handler),
        )
        .merge(ai_routes::routes())
        .merge(vault_routes::routes())
        .merge(estate_routes::routes())
        .merge(tag_routes::routes())
        .merge(overview_routes::routes())
        .merge(work_clash_routes::routes())
        .merge(teams_routes::routes())
        .merge(log_ship_routes::routes())
        .merge(plan_approval_routes::routes())
        .merge(ipam_routes::routes())
        .merge(device_read_routes::routes())
        .merge(discovery_routes::routes())
        .merge(orders_routes::routes())
        .merge(purchase_routes::routes())
        .merge(drawn_model_routes::routes())
        .merge(engine_pin_routes::routes())
        .merge(mail_routes::routes())
        .merge(shared_view_routes::routes())
        .merge(unsorted_routes::routes())
        .merge(view_link_routes::routes())
        .with_state(state)
}

/// Opens the organisation's transaction as the signed caller, binds `$tx` and `$auth` (and, in the
/// third form, the device-reading keys as `$keys`), runs `$body`, and commits only if it got that
/// far. The second form turns an `Err` from `$body` into a response with `$on_err` and does not
/// commit. One copy for every child route module; the names it uses (`begin_org`, `Authority`,
/// `SessionError`, `ReadingKeys`) are resolved where it is called.
macro_rules! in_org {
    ($state:expr, $signed:expr, $organisation:expr, |$tx:ident, $auth:ident| $body:expr) => {
        in_org!(@open $state, $signed, $organisation, $tx, $auth, { $body })
    };
    ($state:expr, $signed:expr, $organisation:expr, |$tx:ident, $auth:ident| $body:expr, or $on_err:expr) => {
        in_org!(@open $state, $signed, $organisation, $tx, $auth, {
            match $body {
                Ok(v) => v,
                Err(e) => return Ok($on_err(e)),
            }
        })
    };
    ($state:expr, $signed:expr, $organisation:expr, |$tx:ident, $auth:ident, $keys:ident| $body:expr) => {
        in_org!(@open $state, $signed, $organisation, $tx, $auth, {
            let $keys = ReadingKeys::derive($auth.tenant_key, &$auth.ctx.tenant().to_string());
            $body
        })
    };
    (@open $state:expr, $signed:expr, $organisation:expr, $tx:ident, $auth:ident, $body:block) => {{
        let mut client = $state
            .sessions
            .pool()
            .get()
            .await
            .map_err(SessionError::Pool)?;
        let ($tx, ctx, tenant_key) =
            begin_org(&$state, &$signed, &mut client, &$organisation).await?;
        let $auth = Authority {
            ring: &$state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &$state.watch,
        };
        let out = $body;
        $tx.commit().await.map_err(SessionError::Db)?;
        out
    }};
}

mod ai_routes;
mod body;
mod device_read_routes;
// The engine version each design reads with (ADR-0044 Rule 4).
mod discovery_routes;
mod drawn_model_routes;
mod engine_pin_routes;
// The estate index (ADR-0079): search and Inventory across every design.
mod estate_routes;
// The estate overview's folder facts (ADR-0095): a folder's spot and the hub serving a customer.
mod overview_routes;
// Work that clashes across designs (r105 part 2, ADR-0107), from the estate index.
mod work_clash_routes;
// Warranties ending, for the Work tab (ADR-0110).
mod warranty_routes;
// Organisation-wide tags (sign-off d86): the Steward's list, and edits that reach every design.
mod tag_routes;

// The IP plan store (ADR-0083): records beside the designs, and next free under a lock.
mod ipam_routes;
// The password vault's routes (ADR-0071). A child module, so it shares this file's extractor,
// transaction opening and body helpers without making any of them public.
mod vault_routes;
// Mail (ADR-0085, ADR-0106): Steward › Mail, a person's address and choices, one-click off.
mod mail_routes;
// Orders (ADR-0084 piece 2): order types, orders and acting on them.
mod orders_routes;
// Purchases (ADR-0111): suppliers, purchases, lines, prices and who may see them.
mod purchase_routes;
// Inventory views shared with the organisation (INV-1, migration 0105).
mod shared_view_routes;
// Teams (ADR-0081): propose, sign, list, rename, history.
mod log_ship_routes;
mod plan_approval_routes;
mod teams_routes;
// Receive and Unsorted (ADR-0094 decision 10): things taken in, waiting to be sorted.
mod unsorted_routes;
// View links (#50): a Steward's switch, making and ending links, and the open with no account.
mod view_link_routes;

// ---- The extractor: the one `crate::signed::Signed`, shaped for these routes ----

pub use crate::signed::Signed;

impl crate::signed::SignedRoutes for DesignApiState {
    fn sessions(&self) -> &SessionStore {
        &self.sessions
    }
    fn client_address(&self) -> &crate::client_address::ClientAddress {
        &self.client_address
    }
    /// Read at the small cap unless method and path alone (known before any header is
    /// trusted) name one of the large-body routes. See [`is_large_body_route`].
    fn shape(&self, method: &str, route_path: &str) -> crate::signed::RouteShape {
        let body_cap = if is_file_route(method, route_path) {
            MAX_FILE_BODY
        } else if purchase_routes::is_upload_route(method, route_path) {
            purchase_routes::MAX_FILE_BODY
        } else if is_large_body_route(method, route_path) {
            MAX_SIGNED_BODY
        } else if is_change_route(method, route_path) {
            designs::MAX_CHANGE_BYTES + 4
        } else {
            api::MAX_SIGNED_BODY
        };
        crate::signed::RouteShape {
            body_cap,
            background: is_background_route(method, route_path),
        }
    }
}

/// Design payloads run up to [`designs::MAX_PAYLOAD_BYTES`] (64 MiB). This is
/// *not* the cap every route reads at; see [`is_large_body_route`] and the module
/// doc.
pub const MAX_SIGNED_BODY: usize = designs::MAX_PAYLOAD_BYTES + 4;

/// The change route reads at [`designs::MAX_CHANGE_BYTES`] (plus the schema prefix).
fn is_change_route(method: &str, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    method == "POST"
        && matches!(
            segments.as_slice(),
            [
                "organisations",
                _organisation,
                "designs",
                _design,
                "changes"
            ]
        )
}

/// A live stream or a presence post: the person is not necessarily there, so
/// the request does not refresh `last_seen_at` (ADR-0063 #13).
fn is_background_route(method: &str, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        ["organisations", _organisation, "designs", _design, "live"] => method == "GET",
        ["organisations", _organisation, "designs", _design, "presence" | "pointer"] => {
            method == "POST"
        }
        _ => false,
    }
}

/// A doc file upload reads at its own cap, [`designs::MAX_FILE_BYTES`].
const MAX_FILE_BODY: usize = designs::MAX_FILE_BYTES;

/// True for the doc file upload route, `POST .../designs/{design}/files`. Path shape only.
fn is_file_route(method: &str, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    method == "POST"
        && matches!(
            segments.as_slice(),
            ["organisations", _organisation, "designs", _design, "files"]
                | [
                    "organisations",
                    _organisation,
                    "designs",
                    _design,
                    "files",
                    "v2"
                ]
        )
}

/// True for exactly the two `POST` routes whose legitimate body may run to
/// [`MAX_SIGNED_BODY`]'s 64 MiB: a save (`.../designs/{design}/versions`) and a
/// create (`.../scopes/{scope}/designs`). Every other route, including any `GET`,
/// reads at `api::MAX_SIGNED_BODY`'s one mebibyte.
///
/// Decided from method and path alone, before the body is read, since the
/// signature cannot be checked until after it. Path shape only, never the ids: this
/// decides how many bytes `to_bytes` may buffer, nothing about authority.
fn is_large_body_route(method: &str, path: &str) -> bool {
    if method != "POST" {
        return false;
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    matches!(
        segments.as_slice(),
        [
            "organisations",
            _organisation,
            "designs",
            _design,
            "versions"
        ]
    ) || matches!(
        segments.as_slice(),
        ["organisations", _organisation, "scopes", _scope, "designs"]
    )
}

// ---- Errors ----

/// Either half of what a route here can refuse with, the error type every
/// handler's `?` converges on.
pub enum RouteError {
    Session(SessionError),
    Design(DesignError),
    /// A per-account limit (ADR-0063 #14): answered 429.
    Limited(&'static str),
    /// An invitation act refused: [`invite_error_response`].
    Invite(InviteError),
    /// An AI-access act refused (ADR-0072): `ai::AiError::response`.
    Ai(crate::ai::AiError),
    /// A vault act refused: `vault_routes::vault_error_response`.
    Vault(crate::vault::VaultError),
    /// A Purchases act refused (ADR-0111): `purchase_routes::purchase_error_response`.
    Purchase(crate::purchases::PurchaseError),
}

impl From<crate::purchases::PurchaseError> for RouteError {
    fn from(e: crate::purchases::PurchaseError) -> Self {
        Self::Purchase(e)
    }
}

impl From<crate::vault::VaultError> for RouteError {
    fn from(e: crate::vault::VaultError) -> Self {
        Self::Vault(e)
    }
}

impl From<InviteError> for RouteError {
    fn from(e: InviteError) -> Self {
        Self::Invite(e)
    }
}

impl From<SessionError> for RouteError {
    fn from(e: SessionError) -> Self {
        Self::Session(e)
    }
}

impl From<crate::wire::BadScopeId> for RouteError {
    fn from(e: crate::wire::BadScopeId) -> Self {
        Self::Session(e.into())
    }
}

impl From<DesignError> for RouteError {
    fn from(e: DesignError) -> Self {
        Self::Design(e)
    }
}

impl IntoResponse for RouteError {
    fn into_response(self) -> Response {
        match self {
            // Reuses `api::Refusal`'s tested mapping from `SessionError` to a status and a
            // fixed sentence.
            Self::Session(e) => api::Refusal::from(e).into_response(),
            Self::Design(e) => design_error_response(e),
            Self::Limited(why) => (
                StatusCode::TOO_MANY_REQUESTS,
                [(axum::http::header::RETRY_AFTER, "1")],
                format!("{why}\n"),
            )
                .into_response(),
            Self::Invite(e) => invite_error_response(e),
            Self::Ai(e) => e.response(),
            Self::Vault(e) => vault_routes::vault_error_response(e),
            Self::Purchase(e) => purchase_routes::purchase_error_response(e),
        }
    }
}

/// An invitation act's refusal. A permission answer is the same sentence and
/// status every other route gives; an integrity fault is logged and answered
/// `refused`. A batch refusal is JSON so a client can act on `reason`: `stale`
/// means propose the whole batch again.
fn invite_error_response(e: InviteError) -> Response {
    match e {
        InviteError::Authority(inner) => authority_refusal_response(&inner),
        InviteError::Malformed(what) => {
            tracing::info!(what, "malformed invitation request");
            (StatusCode::BAD_REQUEST, "malformed request\n").into_response()
        }
        InviteError::NotFound => (StatusCode::NOT_FOUND, "no such invitation\n").into_response(),
        InviteError::NotOpen(why) => (StatusCode::CONFLICT, format!("{why}\n")).into_response(),
        InviteError::OpenLimit => (
            StatusCode::TOO_MANY_REQUESTS,
            format!("{}\n", InviteError::OpenLimit),
        )
            .into_response(),
        InviteError::RateLimit => (
            StatusCode::TOO_MANY_REQUESTS,
            [(axum::http::header::RETRY_AFTER, "3600")],
            format!("{}\n", InviteError::RateLimit),
        )
            .into_response(),
        InviteError::Batch { index, reason } => {
            let status = match reason {
                BatchReason::NotAuthorised => StatusCode::FORBIDDEN,
                BatchReason::BadSignature => StatusCode::UNPROCESSABLE_ENTITY,
                BatchReason::Unverifiable => {
                    tracing::error!(index, "an invitation row did not verify");
                    return (StatusCode::INTERNAL_SERVER_ERROR, "refused\n").into_response();
                }
                _ => StatusCode::CONFLICT,
            };
            let mut map = BTreeMap::new();
            map.insert("error".to_string(), Json::Str("batch_refused".to_string()));
            map.insert("index".to_string(), Json::Int(index as i64));
            map.insert("reason".to_string(), Json::Str(reason.as_str().to_string()));
            (
                status,
                [
                    (axum::http::header::CONTENT_TYPE, "application/json"),
                    (axum::http::header::CACHE_CONTROL, "no-store"),
                ],
                Json::Obj(map).to_canonical_bytes(),
            )
                .into_response()
        }
        other => {
            tracing::error!(reason = %other, "invitation act failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "refused\n").into_response()
        }
    }
}

/// `DesignError` surfaced as itself, in particular
/// [`DesignError::AuditSpoolBeyondBounds`], which must read as the operational
/// condition it is, not a generic failure.
pub(crate) fn design_error_response(e: DesignError) -> Response {
    match &e {
        DesignError::NoSuchDesign | DesignError::NoSuchVersion | DesignError::NoSuchScope => {
            (StatusCode::NOT_FOUND, "no such design\n").into_response()
        }
        DesignError::NoSuchFieldDefinition => {
            (StatusCode::NOT_FOUND, "no such field definition\n").into_response()
        }
        DesignError::InvalidFieldDefinition(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::FieldDefinitionConflict { current } => (
            StatusCode::CONFLICT,
            format!("that field is now at version {current}; reload and try again\n"),
        )
            .into_response(),
        DesignError::InvalidTemplate(why) | DesignError::InvalidCableView(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::NoSuchTemplate => {
            (StatusCode::NOT_FOUND, "no such faceplate template\n").into_response()
        }
        DesignError::InvalidTag(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::NoSuchTag => {
            (StatusCode::NOT_FOUND, "no such organisation tag\n").into_response()
        }
        DesignError::InvalidSharedView(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::NoSuchSharedView => {
            (StatusCode::NOT_FOUND, "no such shared view\n").into_response()
        }
        DesignError::InvalidModel(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::NoSuchModel => (
            StatusCode::NOT_FOUND,
            "no such model in the organisation's catalogue\n",
        )
            .into_response(),
        DesignError::ModelConflict { current } => (
            StatusCode::CONFLICT,
            format!("that model is now at version {current}; reload and try again\n"),
        )
            .into_response(),
        DesignError::InvalidCorrection(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::CorrectionLooksSecret => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "That looks as if it carries a password or key, so it was not sent. A word such as key, \
             secret, password or community next to a value is refused, even in an ordinary \
             sentence; reword it without the value.\n",
        )
            .into_response(),
        DesignError::CorrectionCap(why) => {
            (StatusCode::TOO_MANY_REQUESTS, format!("{why}\n")).into_response()
        }
        DesignError::NoSuchCorrection => {
            (StatusCode::NOT_FOUND, "no such correction\n").into_response()
        }
        DesignError::CorrectionConflict { state, version } => (
            StatusCode::CONFLICT,
            if state == "open" {
                format!(
                    "that correction changed (now at version {version}); reload and try again\n"
                )
            } else {
                format!("that correction was already {state}\n")
            },
        )
            .into_response(),
        DesignError::InvalidCount(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::CountTextRefused(why) => {
            (StatusCode::UNPROCESSABLE_ENTITY, format!("{why}\n")).into_response()
        }
        DesignError::CountCap(why) => {
            (StatusCode::TOO_MANY_REQUESTS, format!("{why}\n")).into_response()
        }
        DesignError::NoSuchCount => (StatusCode::NOT_FOUND, "no such count\n").into_response(),
        DesignError::CountConflict { state, version } => (
            StatusCode::CONFLICT,
            format!("that count is {state} (at version {version}); reload and try again\n"),
        )
            .into_response(),
        DesignError::InvalidUnsorted(why) => {
            (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()
        }
        DesignError::UnsortedCap(why) => {
            (StatusCode::TOO_MANY_REQUESTS, format!("{why}\n")).into_response()
        }
        DesignError::NoSuchUnsorted => {
            (StatusCode::NOT_FOUND, "no such unsorted entry\n").into_response()
        }
        DesignError::UnsortedConflict { state, version } => (
            StatusCode::CONFLICT,
            format!("that entry is {state} (at version {version}); reload and try again\n"),
        )
            .into_response(),
        DesignError::NoSuchFile => (StatusCode::NOT_FOUND, "no such file\n").into_response(),
        DesignError::FileGone { on } => {
            (StatusCode::GONE, format!("deleted for good on {on}\n")).into_response()
        }
        DesignError::FileTooLarge { bytes } => (
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "that file is {bytes} bytes; a doc file may be at most {}\n",
                designs::MAX_FILE_BYTES
            ),
        )
            .into_response(),
        DesignError::FileQuota => (StatusCode::PAYLOAD_TOO_LARGE, format!("{e}\n")).into_response(),
        DesignError::FileTypeRefused => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "a doc file must be a PDF, an image or text\n",
        )
            .into_response(),
        DesignError::FileSvgRefused => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "an SVG is not kept, because it can carry script and hidden metadata; save it as a PNG\n",
        )
            .into_response(),
        DesignError::FilePageTooOld => (
            StatusCode::CONFLICT,
            "this page is older than the server and cannot record a picture's hash; reload Fathom and add it again\n",
        )
            .into_response(),
        DesignError::InvalidName => (
            StatusCode::BAD_REQUEST,
            "a design name is at most 100 characters, without control characters\n",
        )
            .into_response(),
        DesignError::PayloadTooLarge { bytes } => (
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "that payload is {bytes} bytes; one design version may be at most \
                 {} bytes\n",
                designs::MAX_PAYLOAD_BYTES
            ),
        )
            .into_response(),
        DesignError::AuditSpoolBeyondBounds {
            bound,
            oldest_seconds,
            entries,
            bytes,
        } => {
            tracing::error!(
                %bound,
                oldest_seconds,
                entries,
                bytes,
                "design write refused: audit spool beyond bounds"
            );
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!(
                    "this design was NOT saved: the audit trail spool has passed its {bound} \
                     bound ({entries} entries, {bytes} bytes, oldest {oldest_seconds}s). Reading \
                     designs still works and nothing has been lost. Writes resume once the audit \
                     destination accepts the backlog, or an operator raises the bound having \
                     understood that the window of unwitnessed history grows with it.\n"
                ),
            )
                .into_response()
        }
        // ADR-0063 #3: the head refused the change. The reason is one sentence for
        // the person; a 4xx other than 401/408/429, so the client drops the change.
        DesignError::ChangeRefused(reason) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("that change was refused: {reason}\n"),
        )
            .into_response(),
        // ADR-0111 7.3: JSON, so the browser can leave the named items out and send the rest.
        DesignError::PlacingRefused(items) => {
            let refused = items
                .iter()
                .map(|item| {
                    let mut m = BTreeMap::new();
                    m.insert("node".to_string(), Json::Str(item.node.clone()));
                    m.insert("why".to_string(), Json::Str(item.why.to_string()));
                    Json::Obj(m)
                })
                .collect();
            let mut m = BTreeMap::new();
            m.insert(
                "message".to_string(),
                Json::Str("that change was refused: some items cannot be added".to_string()),
            );
            m.insert("refused".to_string(), Json::Arr(refused));
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                Json::Obj(m).to_canonical_bytes(),
            )
                .into_response()
        }
        DesignError::BatchIdUsed => (
            StatusCode::CONFLICT,
            "that batch id was already used by a different change\n",
        )
            .into_response(),
        DesignError::ChangeAhead { after, current } => {
            let mut headers = HeaderMap::new();
            headers.insert(
                "fathom-design-version",
                current
                    .to_string()
                    .parse()
                    .expect("a decimal integer is a valid header value"),
            );
            (
                StatusCode::CONFLICT,
                headers,
                format!("that change follows version {after}; the design is at {current}\n"),
            )
                .into_response()
        }
        DesignError::Refused | DesignError::Corrupt(_) => {
            tracing::error!(reason = %e, "design storage integrity check failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "refused\n").into_response()
        }
        // ADR-0049 #2 and #4: a distinct, non-500 status naming the plain-face error;
        // the payload is the caller's own bytes, not a storage fault.
        DesignError::InvalidPlainPayload(plain_error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "that payload does not read back as a fathom-plain document: {plain_error:?}\n"
            ),
        )
            .into_response(),
        DesignError::SchemaVersionPrefixMismatch { prefix, declared } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "the wire prefix names schema version {prefix} but the payload's own line 3 \
                 declares `{declared}`; these must agree\n"
            ),
        )
            .into_response(),
        // ADR-0054 #1: the save precondition. The header names the design's current
        // version, so a client that wants to reload and reapply needs no second round
        // trip.
        DesignError::VersionConflict { base, current } => {
            let mut headers = HeaderMap::new();
            headers.insert(
                "fathom-design-version",
                current
                    .to_string()
                    .parse()
                    .expect("a decimal integer is a valid header value"),
            );
            (
                StatusCode::CONFLICT,
                headers,
                format!(
                    "you opened version {base}; it is now version {current}, someone saved in \
                     between. Reload to see their change; yours is still on your screen and was \
                     not written.\n"
                ),
            )
                .into_response()
        }
        // The client gates before sending, so a hit here means an old or hostile client,
        // not a real capture or note: refused before the write, never stored.
        DesignError::LineTooLong { kind, line } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "that payload's {kind} text, line {line}: {}\n",
                fathom_workspace::LINE_TOO_LONG
            ),
        )
            .into_response(),
        DesignError::CredentialInPayload { kind, line } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "that payload's {kind} text still carries something that looks like a \
                 credential, at line {line}; refused before it reaches storage. The client \
                 redacts before sending, so this usually means an old or hostile client.\n"
            ),
        )
            .into_response(),
        // ADR-0054 #5: the re-check immediately before the act. Answered as
        // `api::Refusal` answers the same `AuthorityError` (see its comment):
        // `NotAuthorised`/`QuorumNotMet` are a permission answer, everything else an
        // integrity alarm.
        DesignError::Authority(inner) => authority_refusal_response(inner),
        DesignError::Pool(_)
        | DesignError::Db(_)
        | DesignError::Repo(_)
        | DesignError::Keys(_)
        | DesignError::Crypto(_) => {
            tracing::error!(reason = %e, "design operation failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "refused\n").into_response()
        }
    }
}

/// [`DesignError::Authority`]'s mapping: the status and sentence `api::Refusal`
/// gives `SessionError::Authority(_)`. Its own function because that impl takes
/// an owned `SessionError`, while this site holds a borrowed `AuthorityError`
/// (it carries a non-`Clone` `tokio_postgres::Error`).
pub(crate) fn authority_refusal_response(e: &grants::AuthorityError) -> Response {
    match e {
        grants::AuthorityError::NotAuthorised | grants::AuthorityError::QuorumNotMet { .. } => {
            tracing::info!(reason = %e, "not authorised");
            (StatusCode::FORBIDDEN, "not authorised\n").into_response()
        }
        // A proposal overtaken by another change: ask again.
        grants::AuthorityError::Stale(_) => {
            tracing::info!(reason = %e, "stale proposal");
            (StatusCode::CONFLICT, "changed since it was proposed\n").into_response()
        }
        grants::AuthorityError::NoSigningKey => {
            tracing::info!(reason = %e, "no live signing key named");
            (StatusCode::CONFLICT, crate::api::NO_SIGNING_KEY_HERE).into_response()
        }
        _ => {
            tracing::error!(reason = %e, "integrity check failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "refused\n").into_response()
        }
    }
}

// ---- Authorisation, shared by open/save/history/verify ----

/// Verify tenant membership, then authorise `needed` on the design's own scope,
/// all against `tx`, the transaction the handler commits its bookkeeping in.
///
/// When the design does not exist this checks the ORGANISATION's scope (`None`)
/// instead of refusing, so either failure gives the identical
/// [`grants::AuthorityError::NotAuthorised`] (module doc, "absent, not
/// forbidden").
async fn authorise_on_design(
    tx: &Transaction<'_>,
    state: &DesignApiState,
    session: &VerifiedSession,
    tenant: OrganisationId,
    design: DesignId,
    needed: Capability,
) -> Result<TenantContext, SessionError> {
    let ctx = sessions::open_tenant_context(tx, tenant, session).await?;
    let tenant_key = crate::keys::tenant_key(tx, &state.ring, &ctx).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    let scope = design_scope(tx, &ctx, design).await?;
    grants::authorise_account(tx, &auth, scope, needed).await?;
    Ok(ctx)
}

/// The design's own scope, or `None` if no design with this id exists in this
/// tenant.
async fn design_scope(
    tx: &Transaction<'_>,
    ctx: &TenantContext,
    design: DesignId,
) -> Result<Option<ScopeId>, SessionError> {
    let row = tx
        .query_opt(
            "SELECT scope_id FROM designs WHERE id = $1 AND organisation_id = $2",
            &[&design.to_string(), &ctx.tenant().to_string()],
        )
        .await
        .map_err(SessionError::Db)?;
    match row {
        None => Ok(None),
        Some(row) => {
            let text: String = row.get(0);
            let scope: ScopeId = text
                .parse()
                .map_err(|_| SessionError::Corrupt("design scope id"))?;
            Ok(Some(scope))
        }
    }
}

fn parse_organisation(text: &str) -> Result<OrganisationId, SessionError> {
    text.parse()
        .map_err(|_| SessionError::Malformed("organisation id"))
}

fn parse_design(text: &str) -> Result<DesignId, SessionError> {
    text.parse()
        .map_err(|_| SessionError::Malformed("design id"))
}

impl From<crate::wire::BadScopeId> for SessionError {
    fn from(_: crate::wire::BadScopeId) -> Self {
        SessionError::Malformed("scope id")
    }
}

// ---- Organisations ----

/// `GET /organisations`: every organisation the signed-in account belongs to, each
/// with the account's own role (`admin` or `member`). The Home screen needs this
/// before it can name a tenant.
///
/// **Deliberately does not call [`sessions::open_tenant_context`]**, which pins one
/// tenant; this route answers "which tenants" before any is known. It uses
/// [`repo::list_organisations_for_account_in`], which sets `app.account_id` only,
/// so it reads exactly the rows RLS lets an account see about itself.
///
/// An operator session is refused with [`SessionError::NotATenantPrincipal`]
/// (operators are unrepresentable in a membership, `0004`).
async fn list_organisations_handler(
    State(state): State<DesignApiState>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;

    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    // `sessions::account_without_tenant` is the named bridge for a route with no
    // tenant to open, and refuses an operator session itself. Parsing
    // `principal_id()` into an `AccountId` here would be the bypass its doc exists to
    // prevent.
    let account = sessions::account_without_tenant(&session)?;

    let organisations = repo::list_organisations_for_account_in(&tx, account)
        .await
        .map_err(SessionError::from)?;
    // Read with the list, so the client knows before it draws a command.
    let typing = teaching::on_for_account(&tx, account)
        .await
        .map_err(SessionError::Db)?;

    tx.commit().await.map_err(SessionError::Db)?;

    let out = organisations
        .into_iter()
        .map(|(o, role, practice)| {
            let mut map = BTreeMap::new();
            map.insert("organisation_id".to_string(), Json::Str(o.id.to_string()));
            map.insert("display_name".to_string(), Json::Str(o.display_name));
            map.insert("role".to_string(), Json::Str(role.as_str().to_string()));
            map.insert(
                "type_it_yourself".to_string(),
                Json::Bool(typing.contains(&o.id.to_string())),
            );
            // ADR-0069: a label for Home, never read to decide authority.
            if practice {
                map.insert("practice".to_string(), Json::Bool(true));
            }
            Json::Obj(map)
        })
        .collect();

    Ok(json_response(Json::Arr(out)))
}

// ---- List ----

/// `GET /organisations/{organisation}/designs`: every design the caller holds at
/// least `read` on. A design with no capability is left out, never listed as
/// forbidden (module doc).
async fn list_designs_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;

    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    // §3.4 steps 2-5, once for the whole list (see `grants::VerifiedAuthorityState`).
    // Each row runs only step 1's ancestors and step 6's candidate match.
    let verified = grants::verify_authority_state(&tx, &auth)
        .await
        .map_err(SessionError::Authority)?;

    let rows = tx
        .query(
            "SELECT d.id, d.scope_id, extract(epoch FROM d.created_at)::bigint, d.created_by, \
                    greatest( \
                        coalesce((SELECT max(p.design_version) FROM design_payload p \
                                   WHERE p.design_id = d.id \
                                     AND p.organisation_id = d.organisation_id), 0), \
                        coalesce((SELECT max(c.design_version) FROM design_change c \
                                   WHERE c.design_id = d.id \
                                     AND c.organisation_id = d.organisation_id), 0)), \
                    d.name_ciphertext, d.name_nonce, d.name_key_epoch \
             FROM designs d \
             WHERE d.organisation_id = $1 \
             ORDER BY d.created_at",
            &[&ctx.tenant().to_string()],
        )
        .await
        .map_err(SessionError::Db)?;

    let mut names = designs::NameOpener::new(&auth);
    let mut out = Vec::new();
    for row in rows {
        let id: String = row.get(0);
        let scope_text: String = row.get(1);
        let created_at_unix: i64 = row.get(2);
        let created_by: String = row.get(3);
        let latest_version: i64 = row.get(4);
        let sealed_name = match (
            row.get::<_, Option<Vec<u8>>>(5),
            row.get::<_, Option<Vec<u8>>>(6),
            row.get::<_, Option<i32>>(7),
        ) {
            (Some(c), Some(n), Some(e)) => Some((c, n, e)),
            _ => None,
        };

        let scope: ScopeId = scope_text
            .parse()
            .map_err(|_| SessionError::Corrupt("design scope id"))?;

        let answer = grants::authorise_in_verified_state(
            &tx,
            &auth,
            &verified,
            Some(scope),
            Capability::Read,
        )
        .await;
        let capability = match answer {
            Ok(c) => c.capability,
            Err(grants::AuthorityError::NotAuthorised)
            | Err(grants::AuthorityError::QuorumNotMet { .. }) => continue,
            Err(other) => return Err(SessionError::Authority(other).into()),
        };
        let name = names.open(&tx, &id, sealed_name).await?;

        let mut map = BTreeMap::new();
        map.insert("name".to_string(), name.map_or(Json::Null, Json::Str));
        map.insert("design_id".to_string(), Json::Str(id));
        map.insert("scope_id".to_string(), Json::Str(scope_text));
        map.insert("created_at_unix".to_string(), Json::Int(created_at_unix));
        map.insert("created_by".to_string(), Json::Str(created_by));
        map.insert(
            "capability".to_string(),
            Json::Str(capability.as_str().to_string()),
        );
        map.insert("latest_version".to_string(), Json::Int(latest_version));
        out.push(Json::Obj(map));
    }

    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(out)))
}

// ---- Scopes ----

/// `GET /organisations/{organisation}/scopes`: every scope the caller holds at
/// least `read` on, ordered by `path` (root first). Built for D11
/// (`docs/OPEN-QUESTIONS.md`): a design has no name of its own, so the client names
/// it by its scope, and the path control and tree pop-over need this tree.
///
/// Filters row by row through `grants::authorise_account`, like
/// [`list_designs_handler`].
///
/// **Navigation consequence:** each row is checked on its own scope, so an
/// unreadable ancestor is absent even when a descendant is present: `read` on one
/// rack and nothing above gives that rack alone, and the client draws the path from
/// the highest ancestor it was given. Showing an unreadable ancestor's name would
/// reveal a scope the account has no capability on, which
/// `docs/OPEN-QUESTIONS.md` B4 has not decided anyone may see. If that changes, it
/// changes here.
async fn list_scopes_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;

    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    // §3.4 steps 2-5, once for the whole list; see `list_designs_handler`.
    let verified = grants::verify_authority_state(&tx, &auth)
        .await
        .map_err(SessionError::Authority)?;

    let rows = tx
        .query(
            "SELECT id, parent_scope_id, kind, display_name, path, depth, place_form, place_role, \
                    map_x, map_y, served_by \
             FROM scopes \
             WHERE organisation_id = $1 \
             ORDER BY path",
            &[&ctx.tenant().to_string()],
        )
        .await
        .map_err(SessionError::Db)?;

    let mut out = Vec::new();
    let mut readable = std::collections::HashSet::new();
    for row in rows {
        let id_text: String = row.get(0);
        let parent_text: Option<String> = row.get(1);
        let kind_text: String = row.get(2);
        let display_name: String = row.get(3);
        let path: String = row.get(4);
        let depth: i16 = row.get(5);
        let place_form: Option<String> = row.get(6);
        let place_role: Option<String> = row.get(7);
        let spot = overview_routes::Spot::from_columns(row.get(8), row.get(9), row.get(10));

        let scope: ScopeId = id_text
            .parse()
            .map_err(|_| SessionError::Corrupt("scope id"))?;
        let kind = repo::ScopeKind::parse(&kind_text).ok_or(SessionError::Corrupt("scope kind"))?;

        let answer = grants::authorise_in_verified_state(
            &tx,
            &auth,
            &verified,
            Some(scope),
            Capability::Read,
        )
        .await;
        let capability = match answer {
            Ok(c) => c.capability,
            Err(grants::AuthorityError::NotAuthorised)
            | Err(grants::AuthorityError::QuorumNotMet { .. }) => continue,
            Err(other) => return Err(SessionError::Authority(other).into()),
        };

        let json = scope_json(
            &repo::Scope {
                id: scope,
                organisation_id: tenant,
                parent_scope_id: parent_text
                    .map(|p| p.parse())
                    .transpose()
                    .map_err(|_| SessionError::Corrupt("parent scope id"))?,
                kind,
                display_name,
                path,
                depth,
                place_form,
                place_role,
            },
            capability,
        );
        readable.insert(scope.to_string());
        out.push((json, spot));
    }
    // A Customer folder's hub is named only to someone who may read the hub: to anyone else the list
    // has no such folder, so naming it would say it exists.
    let out = out
        .into_iter()
        .map(|(mut json, mut spot)| {
            if spot
                .served_by
                .as_ref()
                .is_some_and(|hub| !readable.contains(hub))
            {
                spot.served_by = None;
            }
            spot.add_to(&mut json);
            json
        })
        .collect();

    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(out)))
}

/// `POST /organisations/{organisation}/scopes`: ADR-0054 #3 /
/// `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §6.4: **a steward of the parent creates
/// a scope.** Body: two length-prefixed fields: the parent scope id (empty for a
/// new root network), then the display name.
///
/// The child's *kind* is not on the wire: it is the one kind that fits directly
/// under the parent ([`child_kind_under`]; the hierarchy is three fixed levels).
///
/// Authorises `steward` on the parent (organisation-wide for a new root network;
/// §6.4: stewardship inherits down the path), then inserts in the same
/// transaction (ADR-0054 #5). A drawer, or a steward elsewhere, gets the same
/// `403` as a missing or foreign parent. Answers in the shape of
/// [`list_scopes_handler`]'s rows.
async fn create_scope_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;

    let (parent_bytes, rest) =
        crypto::read_lp(&signed.body).ok_or(SessionError::Malformed("request body"))?;
    let (label_bytes, rest) =
        crypto::read_lp(rest).ok_or(SessionError::Malformed("request body"))?;
    // ADR-0074: the place kind and role may follow, each empty for none. A body that
    // stops after the label is the older client's, and still a whole request.
    let (form, role) = if rest.is_empty() {
        (None, None)
    } else {
        read_place(rest)?
    };
    let parent: Option<ScopeId> = if parent_bytes.is_empty() {
        None
    } else {
        Some(
            core::str::from_utf8(parent_bytes)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or(SessionError::Malformed("parent scope id"))?,
        )
    };
    let label = core::str::from_utf8(label_bytes)
        .map_err(|_| SessionError::Malformed("scope label"))?
        .to_string();

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let answer = grants::authorise_account(&tx, &auth, parent, Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;

    let parent_kind = match parent {
        None => None,
        Some(p) => {
            let row = tx
                .query_opt(
                    "SELECT kind FROM scopes WHERE id = $1 AND organisation_id = $2",
                    &[&p.to_string(), &ctx.tenant().to_string()],
                )
                .await
                .map_err(SessionError::Db)?
                .ok_or(DesignError::NoSuchScope)?;
            let kind_text: String = row.get(0);
            Some(repo::ScopeKind::parse(&kind_text).ok_or(SessionError::Corrupt("scope kind"))?)
        }
    };
    let kind = child_kind_under(parent_kind)
        .ok_or(SessionError::Malformed("a rack may not contain a scope"))?;
    check_place_fits(kind, form.as_deref(), role.as_deref())?;

    let mut scope = repo::create_scope_in_tx(&tx, tenant, parent, kind, &label)
        .await
        .map_err(SessionError::from)?;
    if form.is_some() || role.is_some() {
        repo::set_scope_place_in_tx(&tx, tenant, scope.id, form.as_deref(), role.as_deref())
            .await
            .map_err(SessionError::from)?;
        scope.place_form = form;
        scope.place_role = role;
    }
    tx.commit().await.map_err(SessionError::Db)?;

    Ok(json_response(scope_json(&scope, answer.capability)))
}

/// `POST /organisations/{organisation}/scopes/{scope}/place`: ADR-0074 §1 and §2, **a
/// steward of a folder says what kind of place it is and whether it is a hub.** Body:
/// two length-prefixed fields, the place kind then the role, each empty to clear it.
///
/// Authorises `steward` on the folder itself (inherited down the path, as for creating
/// one), so a drawer, a reader, or a foreign or missing folder gets the same `403`. A
/// word the folder's level may not take (a role on a closet, a room kind on a site) is
/// `400` before anything is written. Answers in the shape of
/// [`list_scopes_handler`]'s rows.
async fn set_scope_place_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let scope_id = parse_scope(&scope)?;
    let (form, role) = read_place(&signed.body)?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let answer = grants::authorise_account(&tx, &auth, Some(scope_id), Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;

    let row = tx
        .query_opt(
            "SELECT kind FROM scopes WHERE id = $1 AND organisation_id = $2",
            &[&scope_id.to_string(), &ctx.tenant().to_string()],
        )
        .await
        .map_err(SessionError::Db)?
        .ok_or(DesignError::NoSuchScope)?;
    let kind_text: String = row.get(0);
    let kind = repo::ScopeKind::parse(&kind_text).ok_or(SessionError::Corrupt("scope kind"))?;
    check_place_fits(kind, form.as_deref(), role.as_deref())?;

    repo::set_scope_place_in_tx(&tx, tenant, scope_id, form.as_deref(), role.as_deref())
        .await
        .map_err(SessionError::from)?;
    let json =
        overview_routes::scope_answer(&tx, &auth, tenant, scope_id, answer.capability).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(json))
}

/// Reads the place kind and role (ADR-0074) as two length-prefixed fields, each empty
/// for none. Nothing may follow them.
fn read_place(body: &[u8]) -> Result<(Option<String>, Option<String>), SessionError> {
    let (form_bytes, rest) =
        crypto::read_lp(body).ok_or(SessionError::Malformed("request body"))?;
    let (role_bytes, rest) =
        crypto::read_lp(rest).ok_or(SessionError::Malformed("request body"))?;
    if !rest.is_empty() {
        return Err(SessionError::Malformed("request body"));
    }
    let word = |bytes: &[u8], what: &'static str| -> Result<Option<String>, SessionError> {
        if bytes.is_empty() {
            return Ok(None);
        }
        core::str::from_utf8(bytes)
            .map(|s| Some(s.to_string()))
            .map_err(|_| SessionError::Malformed(what))
    };
    Ok((
        word(form_bytes, "place kind")?,
        word(role_bytes, "place role")?,
    ))
}

/// `400` for a place word this level of folder may not take, before the database's
/// `CHECK` (migration 0050) would turn it into a less legible refusal.
fn check_place_fits(
    kind: repo::ScopeKind,
    form: Option<&str>,
    role: Option<&str>,
) -> Result<(), SessionError> {
    if let Some(f) = form {
        if !kind.place_forms().contains(&f) {
            return Err(SessionError::Malformed(
                "place kind for this level of folder",
            ));
        }
    }
    if let Some(r) = role {
        if !kind.takes_place_role() || !repo::PLACE_ROLES.contains(&r) {
            return Err(SessionError::Malformed(
                "place role for this level of folder",
            ));
        }
    }
    Ok(())
}

/// One scope as `/scopes` answers it: the list's rows, a create's and a place change's.
fn scope_json(scope: &repo::Scope, capability: Capability) -> Json {
    let opt = |v: &Option<String>| match v {
        Some(s) => Json::Str(s.clone()),
        None => Json::Null,
    };
    let mut map = BTreeMap::new();
    map.insert("scope_id".to_string(), Json::Str(scope.id.to_string()));
    map.insert(
        "parent_scope_id".to_string(),
        opt(&scope.parent_scope_id.map(|p| p.to_string())),
    );
    map.insert(
        "kind".to_string(),
        Json::Str(scope.kind.as_str().to_string()),
    );
    map.insert(
        "display_name".to_string(),
        Json::Str(scope.display_name.clone()),
    );
    map.insert("depth".to_string(), Json::Int(scope.depth as i64));
    map.insert("path".to_string(), Json::Str(scope.path.clone()));
    map.insert("place_form".to_string(), opt(&scope.place_form));
    map.insert("place_role".to_string(), opt(&scope.place_role));
    map.insert(
        "capability".to_string(),
        Json::Str(capability.as_str().to_string()),
    );
    Json::Obj(map)
}

/// The one scope kind that fits directly under a parent of kind `parent_kind`
/// (see [`create_scope_handler`]). `None` for `Rack`: the hierarchy is three
/// levels deep.
fn child_kind_under(parent_kind: Option<repo::ScopeKind>) -> Option<repo::ScopeKind> {
    match parent_kind {
        None => Some(repo::ScopeKind::Network),
        Some(repo::ScopeKind::Network) => Some(repo::ScopeKind::Building),
        Some(repo::ScopeKind::Building) => Some(repo::ScopeKind::Rack),
        Some(repo::ScopeKind::Rack) => None,
    }
}

// ---- Create a design ----

/// `POST /organisations/{organisation}/scopes/{scope}/designs`: ADR-0054 #2:
/// **draw creates a design.** The body is a save's framing
/// (`u32_le(payload_schema_version) ‖ payload_bytes`), validated by the shared
/// [`validate_payload`], and carries the client's empty document
/// (`client/src/document/model.ts`'s `emptyDocument`, via
/// `fathom_workspace::write_plain`).
///
/// Authorises `draw` on `scope` (or an ancestor) and creates the design and its
/// first version in the same transaction (ADR-0054 #5), through
/// [`designs::create_design_with_first_version_in_tx`], so a bodiless design is
/// never minted. A reader, or a foreign or missing scope, gets an identical `403`.
/// A payload pushing the audit spool beyond its bound is refused `503` with no
/// design row left. Answers in the shape of [`list_designs_handler`]'s rows.
async fn create_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let scope_id = parse_scope(&scope)?;

    let (schema_version, payload, platforms, batch_tail) = validate_payload(&signed.body)?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    let (design_id, version, created_at_unix, capability) =
        designs::create_design_with_first_version_in_tx(
            &tx,
            &auth,
            scope_id,
            payload,
            schema_version as i32,
            batch_tail.as_deref(),
            &audit::SpoolBounds::from_env(),
        )
        .await?;
    if let Some(refused) = unproven_refusal(&state, &tx, &auth, None, &platforms).await? {
        return Ok(refused);
    }

    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("design_id".to_string(), Json::Str(design_id.to_string()));
    map.insert("scope_id".to_string(), Json::Str(scope_id.to_string()));
    map.insert("created_at_unix".to_string(), Json::Int(created_at_unix));
    map.insert("created_by".to_string(), Json::Str(ctx.actor().to_string()));
    map.insert(
        "capability".to_string(),
        Json::Str(capability.as_str().to_string()),
    );
    map.insert("latest_version".to_string(), Json::Int(version));
    Ok(json_response(Json::Obj(map)))
}

// ---- Sharing a scope (View / Draw) ----
//
// Every route here needs `steward` on the scope, checked in `grants::`. The grant
// is signed in the steward's browser (§3.3); the server fixes the bytes first and
// re-derives every field of them when the signature comes back.

/// A revoke signature is accepted for a time within this many seconds of now.
const REVOKE_SKEW_SECONDS: i64 = 300;

fn lp_text<'a>(rest: &mut &'a [u8], what: &'static str) -> Result<&'a str, SessionError> {
    let (field, tail) = crypto::read_lp(rest).ok_or(SessionError::Malformed("request body"))?;
    *rest = tail;
    core::str::from_utf8(field).map_err(|_| SessionError::Malformed(what))
}

fn lp_number(rest: &mut &[u8], what: &'static str) -> Result<i64, SessionError> {
    lp_text(rest, what)?
        .parse()
        .map_err(|_| SessionError::Malformed(what))
}

fn fixed32(text: &str, what: &'static str) -> Result<[u8; 32], SessionError> {
    unhex(text)
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .ok_or(SessionError::Malformed(what))
}

/// The shareable capability named in a body: `read` or `draw`, never `steward`.
fn shareable(text: &str) -> Result<Capability, SessionError> {
    Capability::parse(text)
        .filter(|c| grants::is_shareable(*c))
        .ok_or(SessionError::Malformed("capability"))
}

/// `subject` must already belong to the organisation and not be the caller.
async fn require_other_member(
    tx: &Transaction<'_>,
    ctx: &TenantContext,
    subject: &str,
) -> Result<String, SessionError> {
    let canonical: repo::AccountId = subject
        .parse()
        .map_err(|_| SessionError::Malformed("account id"))?;
    if canonical.to_string() == ctx.actor().to_string() {
        return Err(SessionError::Malformed("account id"));
    }
    tx.query_opt(
        "SELECT 1 FROM memberships WHERE organisation_id = $1 AND account_id = $2",
        &[&ctx.tenant().to_string(), &canonical.to_string()],
    )
    .await
    .map_err(SessionError::Db)?
    .ok_or(SessionError::Malformed("account id"))?;
    Ok(canonical.to_string())
}

/// `GET .../scopes/{scope}/access`: every member and what they can do here.
async fn access_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let scope_id = parse_scope(&scope)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    // The caller's own authority before anything about the organisation is read.
    grants::authorise_account(&tx, &auth, Some(scope_id), Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    let people = tx
        .query(
            "SELECT a.id, a.email, a.display_name FROM memberships m \
               JOIN accounts a ON a.id = m.account_id \
              WHERE m.organisation_id = $1 ORDER BY a.display_name, a.id",
            &[&ctx.tenant().to_string()],
        )
        .await
        .map_err(SessionError::Db)?;
    let ids: Vec<String> = people.iter().map(|r| r.get(0)).collect();
    let rows = grants::access_at_scope(&tx, &auth, scope_id, &ids)
        .await
        .map_err(SessionError::Authority)?;
    tx.commit().await.map_err(SessionError::Db)?;

    let out = people
        .iter()
        .zip(rows)
        .map(|(person, row)| {
            let mut map = BTreeMap::new();
            map.insert("account".to_string(), Json::Str(row.account.clone()));
            map.insert("email".to_string(), Json::Str(person.get(1)));
            map.insert("name".to_string(), Json::Str(person.get(2)));
            map.insert(
                "you".to_string(),
                Json::Bool(row.account == ctx.actor().to_string()),
            );
            map.insert(
                "capability".to_string(),
                match row.capability {
                    Some(c) => Json::Str(c.as_str().to_string()),
                    None => Json::Null,
                },
            );
            map.insert("inherited".to_string(), Json::Bool(row.inherited));
            map.insert(
                "direct".to_string(),
                Json::Arr(
                    row.direct
                        .iter()
                        .map(|(id, c)| {
                            let mut g = BTreeMap::new();
                            g.insert("grant".to_string(), Json::Str(id.clone()));
                            g.insert("capability".to_string(), Json::Str(c.as_str().to_string()));
                            Json::Obj(g)
                        })
                        .collect(),
                ),
            );
            Json::Obj(map)
        })
        .collect();
    let mut map = BTreeMap::new();
    map.insert("people".to_string(), Json::Arr(out));
    Ok(json_response(Json::Obj(map)))
}

/// `POST .../scopes/{scope}/grants/propose`: body `LP(granter_key_fpr hex) ‖
/// LP(account) ‖ LP(capability)`, the first naming the caller's own live key this
/// browser will sign with. Answers the fields of the proposal and the `bytes` to
/// sign, hex.
async fn propose_share_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let scope_id = parse_scope(&scope)?;
    let mut rest: &[u8] = &signed.body;
    let granter_key_fpr = fixed32(lp_text(&mut rest, "key fingerprint")?, "key fingerprint")?;
    let subject = lp_text(&mut rest, "account id")?.to_string();
    let capability = shareable(lp_text(&mut rest, "capability")?)?;
    propose_grant_to_member(
        state,
        &organisation,
        Some(scope_id),
        granter_key_fpr,
        subject,
        capability,
        signed,
    )
    .await
}

/// `POST /organisations/{organisation}/stewards/propose`: make an existing member a Steward
/// (#50). Body `LP(granter_key_fpr hex) ‖ LP(account) ‖ LP(scope id, or empty for the whole
/// organisation)`. The answer is the share proposal's, with the server-chosen
/// `expires_at_unix` (a year) and `sole_steward_appointment` (a day's delay when the caller is
/// the only Steward) inside the bytes. While others steward, the grant is not usable until a
/// second Steward seconds it, from Waiting for you as for an invited Steward.
async fn propose_steward_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut rest: &[u8] = &signed.body;
    let granter_key_fpr = fixed32(lp_text(&mut rest, "key fingerprint")?, "key fingerprint")?;
    let subject = lp_text(&mut rest, "account id")?.to_string();
    let scope_id = optional_scope(lp_text(&mut rest, "scope")?)?;
    propose_grant_to_member(
        state,
        &organisation,
        scope_id,
        granter_key_fpr,
        subject,
        Capability::Steward,
        signed,
    )
    .await
}

/// A scope id, or the empty string for the organisation itself.
fn optional_scope(text: &str) -> Result<Option<ScopeId>, SessionError> {
    if text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(parse_scope(text)?))
    }
}

/// The one body of both propose routes. The caller's Steward at `scope` comes first, so a
/// non-steward learns nothing about who belongs to the organisation; the subject must be
/// another member; every server choice is `grants::propose_grant_with_key`'s.
async fn propose_grant_to_member(
    state: DesignApiState,
    organisation: &str,
    scope_id: Option<ScopeId>,
    granter_key_fpr: [u8; 32],
    subject: String,
    capability: Capability,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    grants::authorise_account(&tx, &auth, scope_id, Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    let subject = require_other_member(&tx, &ctx, &subject).await?;
    let expires_at_unix =
        grants::grant_expiry(capability, None, unix_now()).map_err(SessionError::Authority)?;
    let proposal = grants::propose_grant_with_key(
        &tx,
        &auth,
        &grants::GrantRequest {
            scope: scope_id,
            subject: subject
                .parse()
                .map_err(|_| SessionError::Malformed("account id"))?,
            capability,
            expires_at_unix,
        },
        &granter_key_fpr,
    )
    .await
    .map_err(SessionError::Authority)?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("subject".to_string(), Json::Str(proposal.subject.clone()));
    map.insert(
        "capability".to_string(),
        Json::Str(proposal.capability.as_str().to_string()),
    );
    map.insert(
        "effective_from_unix".to_string(),
        Json::Int(proposal.effective_from_unix),
    );
    map.insert(
        "auth_epoch".to_string(),
        Json::Int(i64::from(proposal.auth_epoch)),
    );
    map.insert(
        "granter_key_fpr".to_string(),
        Json::Str(hex(&proposal.granter_key_fpr)),
    );
    map.insert(
        "subject_key_fpr".to_string(),
        Json::Str(hex(&proposal.subject_key_fpr)),
    );
    map.insert(
        "root_pubkey_fpr".to_string(),
        Json::Str(hex(&proposal.root_pubkey_fpr)),
    );
    if capability == Capability::Steward {
        map.insert(
            "expires_at_unix".to_string(),
            Json::Int(proposal.expires_at_unix),
        );
        map.insert(
            "sole_steward_appointment".to_string(),
            Json::Bool(proposal.sole_steward_appointment),
        );
    }
    map.insert("bytes".to_string(), Json::Str(hex(&proposal.bytes)));
    Ok(json_response(Json::Obj(map)))
}

/// The proposal's fields as a sign route reads them back.
struct SignedFields {
    subject: String,
    effective_from_unix: i64,
    auth_epoch: i32,
    granter_key_fpr: [u8; 32],
    subject_key_fpr: [u8; 32],
    root_pubkey_fpr: [u8; 32],
}

fn read_signed_fields(rest: &mut &[u8], subject: String) -> Result<SignedFields, SessionError> {
    let effective_from_unix = lp_number(rest, "effective-from")?;
    let auth_epoch = i32::try_from(lp_number(rest, "authority epoch")?)
        .map_err(|_| SessionError::Malformed("authority epoch"))?;
    Ok(SignedFields {
        subject,
        effective_from_unix,
        auth_epoch,
        granter_key_fpr: fixed32(lp_text(rest, "key fingerprint")?, "key fingerprint")?,
        subject_key_fpr: fixed32(lp_text(rest, "key fingerprint")?, "key fingerprint")?,
        root_pubkey_fpr: fixed32(lp_text(rest, "key fingerprint")?, "key fingerprint")?,
    })
}

fn read_signature(rest: &mut &[u8]) -> Result<Vec<u8>, SessionError> {
    unhex(lp_text(rest, "signature")?)
        .filter(|s| s.len() == 64)
        .ok_or(SessionError::Malformed("signature"))
}

/// `POST .../scopes/{scope}/grants/sign`: body `LP(account) ‖ LP(capability) ‖
/// LP(effective_from) ‖ LP(auth_epoch) ‖ LP(granter_key_fpr hex) ‖
/// LP(subject_key_fpr hex) ‖ LP(root_pubkey_fpr hex) ‖ LP(signature hex)`: the
/// proposal's fields back with the signature. Rebuilt, then re-derived and
/// verified in `grants::sign_grant`; the scope comes from the path, not the body.
async fn sign_share_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let scope_id = parse_scope(&scope)?;
    let mut rest: &[u8] = &signed.body;
    let subject = lp_text(&mut rest, "account id")?.to_string();
    let capability = shareable(lp_text(&mut rest, "capability")?)?;
    let fields = read_signed_fields(&mut rest, subject)?;
    let signature = read_signature(&mut rest)?;
    sign_grant_to_member(
        state,
        &organisation,
        Some(scope_id),
        capability,
        fields,
        0,
        false,
        signature,
        signed,
    )
    .await
}

/// `POST /organisations/{organisation}/stewards/sign` (#50): body `LP(account) ‖ LP(scope id,
/// or empty) ‖ LP(effective_from) ‖ LP(auth_epoch) ‖ LP(granter_key_fpr hex) ‖
/// LP(subject_key_fpr hex) ‖ LP(root_pubkey_fpr hex) ‖ LP(expires_at) ‖
/// LP(sole_steward_appointment: "1" or "0") ‖ LP(signature hex)`. The expiry must be inside
/// the steward lifetime and the sole flag what the state says now; `grants::sign_grant`
/// re-derives both and refuses a proposal the state has overtaken.
async fn sign_steward_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut rest: &[u8] = &signed.body;
    let subject = lp_text(&mut rest, "account id")?.to_string();
    let scope_id = optional_scope(lp_text(&mut rest, "scope")?)?;
    let fields = read_signed_fields(&mut rest, subject)?;
    let expires_at_unix = lp_number(&mut rest, "expires at")?;
    let sole = match lp_text(&mut rest, "sole steward")? {
        "1" => true,
        "0" => false,
        _ => return Err(SessionError::Malformed("sole steward").into()),
    };
    let signature = read_signature(&mut rest)?;
    grants::grant_expiry(Capability::Steward, Some(expires_at_unix), unix_now())
        .map_err(|_| SessionError::Malformed("expires at"))?;
    sign_grant_to_member(
        state,
        &organisation,
        scope_id,
        Capability::Steward,
        fields,
        expires_at_unix,
        sole,
        signature,
        signed,
    )
    .await
}

/// The one body of both sign routes: the caller's Steward at `scope` again, another member as
/// subject, then the proposal rebuilt from its fields and handed to `grants::sign_grant`, which
/// re-derives every server choice, checks the epoch and verifies the signature.
#[allow(clippy::too_many_arguments)]
async fn sign_grant_to_member(
    state: DesignApiState,
    organisation: &str,
    scope_id: Option<ScopeId>,
    capability: Capability,
    fields: SignedFields,
    expires_at_unix: i64,
    sole_steward_appointment: bool,
    signature: Vec<u8>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    grants::authorise_account(&tx, &auth, scope_id, Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    let subject = require_other_member(&tx, &ctx, &fields.subject).await?;
    let proposal = grants::GrantProposal {
        organisation: ctx.tenant().to_string(),
        scope: scope_id.map(|s| s.to_string()),
        subject,
        subject_key_fpr: fields.subject_key_fpr,
        capability,
        granter: ctx.actor().to_string(),
        granter_key_fpr: fields.granter_key_fpr,
        root_pubkey_fpr: fields.root_pubkey_fpr,
        effective_from_unix: fields.effective_from_unix,
        expires_at_unix,
        auth_epoch: fields.auth_epoch,
        sole_steward_appointment,
        bytes: Vec::new(),
    }
    .rebuilt();
    let grant_id = grants::sign_grant(&tx, &auth, &proposal, &signature)
        .await
        .map_err(SessionError::Authority)?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("grant".to_string(), Json::Str(grant_id));
    map.insert(
        "needs_second".to_string(),
        Json::Bool(capability == Capability::Steward && !sole_steward_appointment),
    );
    Ok(json_response(Json::Obj(map)))
}

/// `GET .../scopes/{scope}/grants/{grant}/revoke`: the time and the bytes to sign to revoke it.
async fn revoke_bytes_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope, grant)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let scope_id = parse_scope(&scope)?;
    revoke_bytes_at(state, &organisation, Some(scope_id), grant, signed).await
}

/// `GET /organisations/{organisation}/grants/{grant}/revoke`: the same for a grant made to the
/// whole organisation (#50), for a Steward of its root.
async fn revoke_root_bytes_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, grant)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    revoke_bytes_at(state, &organisation, None, grant, signed).await
}

/// The one body of both revoke-bytes routes; `grants::revoke_bytes_for_share` holds the gate.
async fn revoke_bytes_at(
    state: DesignApiState,
    organisation: &str,
    scope_id: Option<ScopeId>,
    grant: String,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(organisation)?;
    let at = unix_now();
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let view = grants::revoke_bytes_for_share(&tx, &auth, scope_id, &grant, at)
        .await
        .map_err(SessionError::Authority)?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("at".to_string(), Json::Int(at));
    map.insert("bytes".to_string(), Json::Str(hex(&view.bytes)));
    // When it would bite: a day later for removing another steward (§3.5).
    map.insert("steward".to_string(), Json::Bool(view.steward));
    map.insert(
        "takes_effect_at_unix".to_string(),
        Json::Int(view.takes_effect_unix),
    );
    Ok(json_response(Json::Obj(map)))
}

/// `POST .../scopes/{scope}/grants/{grant}/revoke`: body `LP(at) ‖ LP(signature hex)`. Takes
/// effect on the next request: `authorise_account` reads the revocation each time.
async fn revoke_share_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope, grant)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let scope_id = parse_scope(&scope)?;
    revoke_at(state, &organisation, Some(scope_id), grant, signed).await
}

/// `POST /organisations/{organisation}/grants/{grant}/revoke`: the same for a grant made to
/// the whole organisation (#50).
async fn revoke_root_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, grant)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    revoke_at(state, &organisation, None, grant, signed).await
}

/// The one body of both revoke routes; `grants::revoke_shared_grant` holds the gate.
async fn revoke_at(
    state: DesignApiState,
    organisation: &str,
    scope_id: Option<ScopeId>,
    grant: String,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(organisation)?;
    let mut rest: &[u8] = &signed.body;
    let at = lp_number(&mut rest, "revoke time")?;
    let signature = unhex(lp_text(&mut rest, "signature")?)
        .filter(|s| s.len() == 64)
        .ok_or(SessionError::Malformed("signature"))?;
    // Never in the future: a future time would leave the grant working after the 200.
    if at > unix_now() || unix_now() - at > REVOKE_SKEW_SECONDS {
        return Err(SessionError::Malformed("revoke time").into());
    }

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let takes_effect = grants::revoke_shared_grant(&tx, &auth, scope_id, &grant, &signature, at)
        .await
        .map_err(SessionError::Authority)?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("grant".to_string(), Json::Str(grant));
    map.insert("takes_effect_at_unix".to_string(), Json::Int(takes_effect));
    map.insert("delayed".to_string(), Json::Bool(takes_effect > at));
    Ok(json_response(Json::Obj(map)))
}

// ---- Invitations, Waiting for you, People and seconding ----
//
// `src/invitations.rs` has the transactions and `docs`-level reasoning; these
// handlers are plumbing in the pattern of the Share routes above: one
// transaction for the signed request, the tenant context and the act, with the
// caller's authority checked before any row is read.

/// `POST /organisations/{organisation}/invitations`: body `LP(display_name) ‖
/// LP(contact_email or "") ‖ LP(capability) ‖ LP(scope_id or "")`, and an optional
/// `LP("mail")` to mail the link to the contact email too (answered as `mail`). There is no
/// account field. Answers the link once, with the sign-in name to hand over beside
/// it.
async fn issue_invitation_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let (request, mail) = invitations::parse_issue_body_with_mail(&signed.body)?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let issued = invitations::issue(
        &tx,
        state.sessions.pool(),
        &state.ring,
        &auth,
        &request,
        &state.invitation_limits,
    )
    .await?;
    let mailed = if mail {
        invitations::mail_link(&tx, &state.ring, &tenant.to_string(), &request, &issued).await?
    } else {
        invitations::Mailed::No
    };
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("invitation".to_string(), Json::Str(issued.invitation));
    map.insert("account".to_string(), Json::Str(issued.account));
    map.insert("sign_in_name".to_string(), Json::Str(issued.sign_in_name));
    map.insert(
        "link_path".to_string(),
        Json::Str(format!("/invite#{}", issued.token)),
    );
    map.insert("token".to_string(), Json::Str(issued.token));
    map.insert("mail".to_string(), Json::Str(mailed.as_str().to_string()));
    map.insert(
        "expires_at_unix".to_string(),
        Json::Int(issued.expires_at_unix),
    );
    Ok(json_response(Json::Obj(map)))
}

/// `GET /organisations/{organisation}/invitations`: the Waiting screen. Stewards
/// only, and only the invitations in scopes the caller stewards.
async fn list_invitations_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let answer = invitations::waiting(&tx, &state.ring, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

/// `GET /organisations/{organisation}/people`: every member and what they can do
/// in the scopes the caller stewards, with the invited and the waiting. Stewards
/// only.
async fn people_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let mut answer = invitations::people(&tx, &state.ring, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    // Whether the steward's Termix switches mean anything here (ADR-0078 decision 6).
    if let Json::Obj(map) = &mut answer {
        map.insert("termix".to_string(), Json::Bool(state.termix.is_some()));
    }
    Ok(json_response(answer))
}

/// `POST /organisations/{o}/people/{account}/type-it-yourself`: body `{"on": bool}`.
/// A steward sets it either way for any member; a member may switch it on for
/// themselves, never off. See [`teaching`]. Answers `{"account",
/// "type_it_yourself", "changed", "changed_seq"}`.
async fn type_it_yourself_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, account)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let account: repo::AccountId = account
        .parse()
        .map_err(|_| SessionError::Malformed("account id"))?;
    let mut m = object_body(&signed.body, &["on"])?;
    let Some(Json::Bool(on)) = m.remove("on") else {
        return Err(SessionError::Malformed("request body").into());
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
    let answer = teaching::set(&tx, &auth, &account.to_string(), on).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

/// `POST .../invitations/{invitation}/cancel` (any open invitation) and
/// `.../refuse` (a person who has joined): empty body. Neither creates a
/// membership.
async fn close_invitation(
    state: DesignApiState,
    organisation: String,
    invitation: String,
    signed: Signed,
    how: invitations::CloseHow,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let closed = invitations::close(&tx, &state.ring, &auth, &invitation, how).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("invitation".to_string(), Json::Str(closed.id));
    map.insert(
        "state".to_string(),
        Json::Str(closed.state.as_str().to_string()),
    );
    Ok(json_response(Json::Obj(map)))
}

async fn cancel_invitation_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, invitation)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    close_invitation(
        state,
        organisation,
        invitation,
        signed,
        invitations::CloseHow::Cancel,
    )
    .await
}

async fn refuse_invitation_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, invitation)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    close_invitation(
        state,
        organisation,
        invitation,
        signed,
        invitations::CloseHow::Refuse,
    )
    .await
}

/// `POST .../invitations/confirm/propose`: body `LP(granter_key_fpr hex) ‖ LP(n) ‖
/// n×[LP(invitation_id) ‖ LP(capability) ‖ LP(scope_id)]` (and `LP(expires_at or
/// "")` for one steward request). The first field names the caller's own live key
/// this browser will sign with. Writes nothing; answers each grant's fields and
/// the `bytes` to sign.
async fn propose_confirm_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let mut rest: &[u8] = &signed.body;
    let granter_key_fpr = fixed32(lp_text(&mut rest, "key fingerprint")?, "key fingerprint")?;
    let items = invitations::parse_propose_body(rest)?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let proposed = invitations::propose(
        &tx,
        &state.ring,
        &auth,
        &items,
        &granter_key_fpr,
        unix_now(),
    )
    .await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let first_epoch = proposed
        .first()
        .map_or(0, |p| i64::from(p.proposal.auth_epoch));
    let mut map = BTreeMap::new();
    map.insert("head_epoch".to_string(), Json::Int(first_epoch - 1));
    map.insert(
        "items".to_string(),
        Json::Arr(
            proposed
                .iter()
                .map(invitations::Proposed::to_json)
                .collect(),
        ),
    );
    Ok(json_response(Json::Obj(map)))
}

/// `POST .../invitations/confirm`: body `LP(n) ‖ n×[LP(invitation_id) ‖
/// LP(capability) ‖ LP(scope) ‖ LP(effective_from) ‖ LP(auth_epoch) ‖
/// LP(expires_at) ‖ LP(granter_fpr hex) ‖ LP(subject_fpr hex) ‖ LP(root_fpr hex) ‖
/// LP(sig hex)]`. The subject is never in the body. All of it, or none.
async fn confirm_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let items = invitations::parse_confirm_body(&signed.body)?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let (batch_id, confirmed) =
        invitations::confirm(&tx, &state.ring, &auth, &items, unix_now()).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("batch_id".to_string(), Json::Str(batch_id));
    map.insert(
        "confirmed".to_string(),
        Json::Arr(
            confirmed
                .iter()
                .map(invitations::Confirmed::to_json)
                .collect(),
        ),
    );
    Ok(json_response(Json::Obj(map)))
}

/// `GET .../grants/{grant}/second`: what a second steward is shown before they
/// sign: every field needed to rebuild `grant_bytes`, the subject's name and key
/// code, and `second_bytes`.
async fn second_view_for(
    state: DesignApiState,
    organisation: String,
    scope: Option<String>,
    grant: String,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let scope_id = scope.as_deref().map(parse_scope).transpose()?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let view = grants::second_view(&tx, &auth, scope_id, &grant)
        .await
        .map_err(SessionError::Authority)?;
    let subject_name = invitations::account_name(&tx, &view.grant.subject_id).await?;
    let label = invitations::scope_label(
        &tx,
        &ctx.tenant().to_string(),
        view.grant.scope_id.as_deref(),
    )
    .await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(invitations::second_view_json(
        &view,
        &subject_name,
        &label,
    )))
}

/// `POST .../grants/{grant}/second`: body `LP(signature hex)`, over `second_bytes`.
async fn second_grant_for(
    state: DesignApiState,
    organisation: String,
    scope: Option<String>,
    grant: String,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let scope_id = scope.as_deref().map(parse_scope).transpose()?;
    let mut rest: &[u8] = &signed.body;
    let signature = unhex(lp_text(&mut rest, "signature")?)
        .filter(|s| s.len() == 64)
        .ok_or(SessionError::Malformed("signature"))?;
    if !rest.is_empty() {
        return Err(SessionError::Malformed("request body").into());
    }

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    grants::second_grant_guarded(&tx, &auth, scope_id, &grant, &signature)
        .await
        .map_err(SessionError::Authority)?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("grant".to_string(), Json::Str(grant));
    map.insert("seconded".to_string(), Json::Bool(true));
    Ok(json_response(Json::Obj(map)))
}

async fn second_view_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope, grant)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    second_view_for(state, organisation, Some(scope), grant, signed).await
}

async fn second_view_any_scope_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, grant)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    second_view_for(state, organisation, None, grant, signed).await
}

async fn second_grant_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, scope, grant)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    second_grant_for(state, organisation, Some(scope), grant, signed).await
}

async fn second_grant_any_scope_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, grant)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    second_grant_for(state, organisation, None, grant, signed).await
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---- Rename ----

/// `POST /organisations/{organisation}/designs/{design}/name`: the body is the
/// new name in UTF-8; empty clears it. Needs `draw` on the design's scope.
async fn rename_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let name = core::str::from_utf8(&signed.body)
        .map_err(|_| SessionError::Malformed("design name"))?
        .to_string();

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    designs::rename_design_in_tx(&tx, &auth, design_id, scope, &name).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("design_id".to_string(), Json::Str(design_id.to_string()));
    Ok(json_response(Json::Obj(map)))
}

/// `POST /organisations/{organisation}/designs/{design}/folder`: ADR-0074 "How", **a steward
/// moves a design into another folder** (an existing design dragged into a new closet). Body:
/// the target folder's id, as text.
///
/// A move changes who may read and draw the design, so it needs `steward` on the folder it
/// leaves **and** on the one it joins: a steward of one closet cannot hand a design to people
/// who could not see it, nor pull one out of a folder they do not look after. A missing or
/// foreign design or folder gets the same `403` as a refusal. Filed on the organisation chain
/// as `design_moved` (design, from, to, actor), in the same transaction as the move. Moving
/// to the folder it is already in changes nothing and files nothing.
async fn move_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let to: ScopeId = core::str::from_utf8(&signed.body)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .ok_or(SessionError::Malformed("folder id"))?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let from = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    // Authorise on both before saying whether either exists.
    grants::authorise_account(&tx, &auth, from, Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    grants::authorise_account(&tx, &auth, Some(to), Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    let from = from.ok_or(DesignError::NoSuchDesign)?;

    let mut changed_seq = Json::Null;
    if from != to {
        let moved = tx
            .execute(
                "UPDATE designs SET scope_id = $1 \
                 WHERE id = $2 AND organisation_id = $3 \
                   AND EXISTS (SELECT 1 FROM scopes WHERE id = $1 AND organisation_id = $3)",
                &[
                    &to.to_string(),
                    &design_id.to_string(),
                    &ctx.tenant().to_string(),
                ],
            )
            .await
            .map_err(SessionError::Db)?;
        if moved == 0 {
            return Err(DesignError::NoSuchScope.into());
        }
        let mut meta = BTreeMap::new();
        meta.insert("actor".to_string(), Json::Str(ctx.actor().to_string()));
        meta.insert("design".to_string(), Json::Str(design_id.to_string()));
        meta.insert(
            "entry_type".to_string(),
            Json::Str(chain::EntryType::DesignMoved.as_str().to_string()),
        );
        meta.insert("from".to_string(), Json::Str(from.to_string()));
        meta.insert(
            "organisation".to_string(),
            Json::Str(ctx.tenant().to_string()),
        );
        meta.insert("to".to_string(), Json::Str(to.to_string()));
        let appended = crate::chains::append_org(
            &tx,
            &state.ring,
            &ctx,
            &tenant_key,
            chain::EntryType::DesignMoved,
            &Json::Obj(meta).to_canonical_bytes(),
        )
        .await
        .map_err(SessionError::Chain)?;
        changed_seq = Json::Int(appended.seq);
    }
    tx.commit().await.map_err(SessionError::Db)?;

    let mut map = BTreeMap::new();
    map.insert("design_id".to_string(), Json::Str(design_id.to_string()));
    map.insert("scope_id".to_string(), Json::Str(to.to_string()));
    map.insert("changed_seq".to_string(), changed_seq);
    Ok(json_response(Json::Obj(map)))
}

// ---- Open ----

/// `GET /organisations/{organisation}/designs/{design}[?version=N]`: the
/// decrypted payload, verbatim, plus version numbers in headers. Requires at
/// least `read`.
///
/// ADR-0054 #5: one transaction; the capability check lives inside
/// [`designs::read_version_in_tx`] (see [`save_design_handler`]).
async fn open_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let version = match signed.query_param("version") {
        Some(v) => Some(
            v.parse::<i64>()
                .map_err(|_| SessionError::Malformed("version"))?,
        ),
        None => None,
    };

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    let mut stored = designs::read_version_in_tx(
        &tx,
        &auth,
        Some(&state.live.heads),
        design_id,
        scope,
        version,
    )
    .await?;
    // Sign-off r107: a current design still holding a live Link turns it into a cable as
    // it opens for someone with Draw, in a change by the system account.
    let mut converted: Option<designs::ChangeWritten> = None;
    if version.is_none() {
        if let Some(written) =
            retire_links_on_open(&tx, &state, &auth, design_id, scope, &stored).await?
        {
            stored = designs::read_version_in_tx(
                &tx,
                &auth,
                Some(&state.live.heads),
                design_id,
                scope,
                Some(written.version),
            )
            .await?;
            converted = Some(written);
        }
    }
    // Sign-off d49: whether this reader's Trail panel is hidden by a folder's rule.
    let trail_hidden = crate::trail_reading::hidden_for(&tx, &auth, scope)
        .await
        .map_err(DesignError::Authority)?;
    let design_text = design_id.to_string();
    match tx.commit().await {
        Ok(()) => {
            if let Some(applied) = converted.as_ref().and_then(|w| w.applied.as_ref()) {
                let version = converted.as_ref().map_or(0, |w| w.version);
                state
                    .live
                    .heads
                    .commit(&design_text, applied.ticket, version, applied.tip.clone());
                state.live.hub.wake_design(&design_text);
            }
        }
        Err(e) => {
            if let Some(applied) = converted.as_ref().and_then(|w| w.applied.as_ref()) {
                state.live.heads.abort(&design_text, applied.ticket);
            }
            return Err(SessionError::Db(e).into());
        }
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        "fathom-design-version",
        stored
            .version
            .to_string()
            .parse()
            .expect("a decimal integer is a valid header value"),
    );
    headers.insert(
        "fathom-payload-schema-version",
        stored
            .payload_schema_version
            .to_string()
            .parse()
            .expect("a decimal integer is a valid header value"),
    );
    if trail_hidden {
        headers.insert(
            "fathom-trail",
            "hidden"
                .parse()
                .expect("a static word is a valid header value"),
        );
    }
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        "application/octet-stream"
            .parse()
            .expect("a static content type is a valid header value"),
    );
    // A design read under one person's authority must not sit in a shared cache; the
    // next caller through that proxy may not be allowed to read it. `api::bytes_response`'s
    // rule, restated because this response is built by hand.
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        "no-store"
            .parse()
            .expect("a static cache-control is a valid header value"),
    );
    Ok((StatusCode::OK, headers, stored.payload).into_response())
}

/// Sign-off r107: when `stored` (the current version) still holds a live Link and
/// the caller holds Draw, write the change that turns each into a cable, as the
/// system account, with a note naming who opened the design. A caller with Read
/// only causes no write: the design opens as it is, Links and all, and is converted
/// the next time someone with Draw opens it.
async fn retire_links_on_open(
    tx: &deadpool_postgres::Transaction<'_>,
    state: &DesignApiState,
    auth: &Authority<'_>,
    design: DesignId,
    scope: Option<ScopeId>,
    stored: &designs::DesignVersion,
) -> Result<Option<designs::ChangeWritten>, RouteError> {
    // `Graph` is not `Send`: it is read inside a block each time, never held over an await.
    let holds_links = fathom_workspace::read_plain(&stored.payload)
        .is_ok_and(|g| !fathom_workspace::live_links(&g).is_empty());
    if !holds_links {
        return Ok(None);
    }
    if !crate::grants::holds(tx, auth, scope, Capability::Draw)
        .await
        .map_err(DesignError::Authority)?
    {
        return Ok(None);
    }
    let opener = auth.ctx.actor().to_string();
    let name: String = tx
        .query_opt(
            "SELECT display_name FROM accounts WHERE id = $1",
            &[&opener],
        )
        .await
        .map_err(SessionError::Db)?
        .map(|r| r.get(0))
        .unwrap_or_default();
    let note = format!("Opened by {name} (account {opener}).");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let system = fathom_graph::Actor::User(fathom_graph::UserId(
        crate::system_account::system_account().0,
    ));
    let change = {
        let graph = fathom_workspace::read_plain(&stored.payload)
            .map_err(|_| DesignError::Corrupt("design payload"))?;
        fathom_workspace::links_to_cables(
            &graph,
            fathom_graph::BatchId(crate::ids::new_ulid()),
            system,
            fathom_graph::Timestamp(now_ms),
            &note,
            crate::ids::new_ulid,
        )
        .map_err(|e| DesignError::ChangeRefused(e.to_string()))?
    };
    let Some(change) = change else {
        return Ok(None);
    };
    let written = designs::write_system_change_in_tx(
        tx,
        auth,
        &state.live.heads,
        design,
        scope,
        &change,
        stored.version,
        &audit::SpoolBounds::from_env(),
    )
    .await?;
    Ok(Some(written))
}

// ---- Files on docs ----

/// `POST /organisations/{organisation}/designs/{design}/files`: the body is the file's bytes.
/// Refused by what the bytes are, by size, and (text) by the same credential scan a `Capture`
/// gets. Answers the file's id and what the content check found.
async fn store_file_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    store_file(state, organisation, design, signed, false).await
}

/// `POST .../files/v2`: the same, from a page that records the hash and size the server answers
/// with for a picture. A page from before that change posts to `.../files`, which refuses a
/// picture (its recorded hash would be of the bytes it sent, not the bytes kept) and says to reload.
async fn store_file_v2_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    store_file(state, organisation, design, signed, true).await
}

async fn store_file(
    state: DesignApiState,
    organisation: String,
    design: String,
    signed: Signed,
    records_kept_hash: bool,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    if signed.body.len() > designs::MAX_FILE_BYTES {
        return Err(DesignError::FileTooLarge {
            bytes: signed.body.len(),
        }
        .into());
    }
    let media = match designs::sniff_file(&signed.body) {
        Some(media) => media,
        None if core::str::from_utf8(&signed.body)
            .is_ok_and(crate::image_clean::looks_like_svg) =>
        {
            return Err(DesignError::FileSvgRefused.into())
        }
        None => return Err(DesignError::FileTypeRefused.into()),
    };
    if media == designs::FileMedia::Image && !records_kept_hash {
        return Err(DesignError::FilePageTooOld.into());
    }

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    // The credential scan costs real time on a big file, so it waits for the signature and the
    // Draw check and runs off the async threads.
    grants::authorise_account(&tx, &auth, scope, Capability::Draw)
        .await
        .map_err(DesignError::Authority)?;
    if media == designs::FileMedia::Text {
        let body = signed.body.to_vec();
        let found = tokio::task::spawn_blocking(move || {
            // Valid UTF-8 by the sniff. A file is a device config as often as prose, so the
            // bare-adjacency check a `Capture` gets applies; the browser's gate ran first.
            let text = core::str::from_utf8(&body).ok()?;
            let text = text.trim_start_matches('\u{feff}');
            Some(match fathom_workspace::long_line(text) {
                Some(line) => Err(line),
                None => Ok(fathom_workspace::credential_line(text, true)),
            })
        })
        .await
        .map_err(|_| DesignError::FileTypeRefused)?
        .ok_or(DesignError::FileTypeRefused)?;
        match found {
            Err(line) => return Err(DesignError::LineTooLong { kind: "File", line }.into()),
            Ok(Some(line)) => {
                return Err(DesignError::CredentialInPayload { kind: "File", line }.into())
            }
            Ok(None) => {}
        }
    }
    // A picture is rewritten with only what draws it (`image_clean`): no location, camera serial
    // number or thumbnail is kept, whatever the browser sent. The bytes kept are not the bytes
    // sent, so the answer carries their hash and size for the design to record.
    let (stored, picture): (std::borrow::Cow<'_, [u8]>, Option<(String, usize)>) =
        if media == designs::FileMedia::Image {
            let body = signed.body.to_vec();
            let cleaned = tokio::task::spawn_blocking(move || crate::image_clean::clean(&body))
                .await
                .map_err(|_| DesignError::FileTypeRefused)?
                .map_err(|_| DesignError::FileTypeRefused)?;
            let hash = hex(&Sha256::digest(&cleaned.bytes));
            let size = cleaned.bytes.len();
            (std::borrow::Cow::Owned(cleaned.bytes), Some((hash, size)))
        } else {
            (std::borrow::Cow::Borrowed(&signed.body[..]), None)
        };
    let id = designs::store_file_in_tx(&tx, &auth, design_id, scope, &stored).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    let answer = match picture {
        Some((hash, size)) => format!("{id} {} {hash} {size}\n", media.as_str()),
        None => format!("{id} {}\n", media.as_str()),
    };
    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        answer,
    )
        .into_response())
}

/// `GET /organisations/{organisation}/pictures/count`: how many stored pictures still carry
/// metadata (`picture_count`). **A Steward of the whole organisation**, for that organisation only.
/// Changes nothing. Answers numbers; when the request's budget ran out it says so and names the
/// design to continue after (`GET .../pictures/count/{after}`).
async fn picture_count_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    count_pictures(state, organisation, None, signed).await
}

/// `GET .../pictures/count/{after}`: the same, from the design after `after`.
async fn picture_count_after_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, after)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    count_pictures(state, organisation, Some(after), signed).await
}

async fn count_pictures(
    state: DesignApiState,
    organisation: String,
    after: Option<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let after = match after {
        Some(text) => Some(parse_design(&text)?.to_string()),
        None => None,
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    // Steward of the whole organisation: the grant at the root, as the other organisation-wide
    // pages ask. Nothing is opened before this.
    grants::authorise_account(&tx, &auth, None, Capability::Steward)
        .await
        .map_err(DesignError::Authority)?;
    let counted =
        crate::picture_count::count(&tx, &auth, after.as_deref(), state.picture_count_budget)
            .await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let n = |v: u64| Json::Int(i64::try_from(v).unwrap_or(i64::MAX));
    let mut map = BTreeMap::new();
    map.insert("designs_checked".to_string(), n(counted.designs_checked));
    map.insert(
        "designs_not_readable".to_string(),
        n(counted.designs_not_readable),
    );
    map.insert("pictures".to_string(), n(counted.pictures));
    map.insert("with_metadata".to_string(), n(counted.with_metadata));
    map.insert(
        "designs_with_metadata".to_string(),
        n(counted.designs_with_metadata),
    );
    map.insert("cannot_clean".to_string(), n(counted.cannot_clean));
    map.insert("svg_text".to_string(), n(counted.svg_text));
    map.insert("no_draw".to_string(), n(counted.no_draw));
    map.insert("unreadable".to_string(), n(counted.unreadable));
    map.insert(
        "stopped_short".to_string(),
        Json::Bool(counted.stopped_short),
    );
    map.insert(
        "next_after".to_string(),
        counted.next_after.map_or(Json::Null, Json::Str),
    );
    Ok((
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        Json::Obj(map).to_canonical_bytes(),
    )
        .into_response())
}

/// `DELETE .../files/{file}`: erases the stored bytes for good. Draw holders only.
async fn delete_file_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, file)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    if !is_file_id(&file) {
        return Err(DesignError::NoSuchFile.into());
    }
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    designs::delete_file_in_tx(&tx, &auth, design_id, scope, &file).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        "deleted\n",
    )
        .into_response())
}

fn is_file_id(file: &str) -> bool {
    file.len() == 32
        && file
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `GET /organisations/{organisation}/designs/{design}/files/{file}`: the stored bytes, only ever
/// as a download: `attachment`, `nosniff`, an opaque type, no caching.
async fn read_file_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, file)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    if !is_file_id(&file) {
        return Err(DesignError::NoSuchFile.into());
    }

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let bytes = designs::read_file_in_tx(&tx, &auth, design_id, scope, &file).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(download_response(bytes))
}

/// Stored bytes handed back as a download, never rendered: `application/octet-stream`,
/// `attachment`, `nosniff`, `no-store`. Doc files and Unsorted photos both answer with it.
fn download_response(bytes: Vec<u8>) -> Response {
    let mut headers = HeaderMap::new();
    for (name, value) in [
        (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
        (axum::http::header::CONTENT_DISPOSITION, "attachment"),
        (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (axum::http::header::CACHE_CONTROL, "no-store"),
    ] {
        headers.insert(name, value.parse().expect("a static header value is valid"));
    }
    (StatusCode::OK, headers, bytes).into_response()
}

// ---- Save ----

/// `POST /organisations/{organisation}/designs/{design}/versions?base=N`: a new
/// version. Requires `draw`; a `read`-only caller is refused, without distinguishing
/// an existing design from a missing one (module doc).
///
/// # ADR-0054 #1: a save names the version it was based on
///
/// `base` is REQUIRED, in the signed query: an optional precondition is no
/// precondition. Missing or non-integer is a `400` before the session is verified.
/// A well-formed `base` that disagrees with the current version is a refusal,
/// decided by [`designs::write_version_in_tx`] under the row lock that also decides
/// the next version number.
///
/// Body: `u32_le(payload_schema_version) ‖ payload_bytes`. The prefix is four fixed
/// bytes because a length-prefixed field would copy up to 64 MiB twice. See
/// [`validate_payload`] for the checks before a transaction opens.
async fn save_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;

    let (schema_version, payload, platforms, batch_tail) = validate_payload(&signed.body)?;

    // ADR-0054 #1: required, a signed query parameter.
    let base: i64 = signed
        .query_param("base")
        .ok_or(SessionError::Malformed("base"))?
        .parse()
        .map_err(|_| SessionError::Malformed("base"))?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;

    // ADR-0054 #5: one transaction. The capability check lives in
    // `write_version_in_tx`, immediately before the write it gates, so nothing can
    // change in between (module doc, "one transaction").
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    let version = designs::write_version_in_tx(
        &tx,
        &auth,
        design_id,
        scope,
        payload,
        schema_version as i32,
        batch_tail.as_deref(),
        base,
        &audit::SpoolBounds::from_env(),
    )
    .await?;
    if let Some(refused) = unproven_refusal(&state, &tx, &auth, Some(design_id), &platforms).await?
    {
        return Ok(refused);
    }

    tx.commit().await.map_err(SessionError::Db)?;
    state.live.hub.wake_design(&design_id.to_string());
    estate_routes::schedule(&state, tenant, design_id, session);

    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        format!("{version}\n"),
    )
        .into_response())
}

/// ADR-0044 Rule 2's server half ([`crate::engine_pins::refuse_unproven`]), run after a write's
/// own grant check and before its commit, so a refusal rolls the write back and tells nobody
/// more than the grant allowed. `Some` is the refusal to answer. With no engines loaded the
/// image's dictionaries are served, and every one names secrets.
async fn unproven_refusal(
    state: &DesignApiState,
    tx: &deadpool_postgres::Transaction<'_>,
    auth: &Authority<'_>,
    design: Option<repo::DesignId>,
    platforms: &BTreeSet<String>,
) -> Result<Option<Response>, RouteError> {
    let Some(engines) = state.engines.as_deref() else {
        return Ok(None);
    };
    match crate::engine_pins::refuse_unproven(tx, auth, engines, design, platforms).await {
        Ok(()) => Ok(None),
        Err(crate::engine_pins::PinError::Design(e)) => Err(RouteError::Design(e)),
        Err(e) => Ok(Some(e.response())),
    }
}

// ---- Live co-editing (ADR-0063) ----

/// The schema minor a change document declares on its second line.
fn change_schema_line(doc: &[u8]) -> Option<&str> {
    doc.split(|&b| b == b'\n')
        .nth(1)
        .and_then(|line| core::str::from_utf8(line).ok())
        .and_then(|line| line.strip_prefix("schema "))
}

/// `POST /organisations/{organisation}/designs/{design}/changes?after=N`: one
/// change, applied to the design's head and stored as the next version. Needs
/// `draw`. Body: `u32_le(schema minor) ‖ change document`. Answers `version\n`.
///
/// The size is bounded at the read (4 MiB) and the document is parsed only
/// inside the transaction, after the signature and the grant, by
/// [`designs::write_change_in_tx`]. The head learns of the commit only after
/// it: a copy applied before is swapped in, or dropped.
async fn post_change_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let after: i64 = signed
        .query_param("after")
        .ok_or(SessionError::Malformed("after"))?
        .parse()
        .map_err(|_| SessionError::Malformed("after"))?;
    let (schema_version, doc) =
        read_u32_le(&signed.body).ok_or(SessionError::Malformed("change body"))?;
    if doc.len() > designs::MAX_CHANGE_BYTES {
        return Err(DesignError::PayloadTooLarge { bytes: doc.len() }.into());
    }
    let declared = change_schema_line(doc).ok_or(SessionError::Malformed("change body"))?;
    if schema_version_as_u32(declared) != Some(schema_version) {
        return Err(DesignError::SchemaVersionPrefixMismatch {
            prefix: schema_version,
            declared: declared.to_owned(),
        }
        .into());
    }

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    if !state.live.hub.allow_change(&ctx.actor().to_string()) {
        return Err(RouteError::Limited("too many changes; slow down"));
    }
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    let written = designs::write_change_in_tx(
        &tx,
        &auth,
        &state.live.heads,
        design_id,
        scope,
        doc,
        schema_version as i32,
        after,
        false,
        &audit::SpoolBounds::from_env(),
    )
    .await?;
    let design_text = design_id.to_string();
    // The change was read once already by the write above, so it reads here.
    let platforms = fathom_workspace::read_change(doc)
        .map(|c| fathom_workspace::capture_platforms_written(&c))
        .unwrap_or_default();
    if let Some(refused) = unproven_refusal(&state, &tx, &auth, Some(design_id), &platforms).await?
    {
        if let Some(applied) = written.applied {
            state.live.heads.abort(&design_text, applied.ticket);
        }
        return Ok(refused);
    }

    match tx.commit().await {
        Ok(()) => {
            if let Some(applied) = written.applied {
                state
                    .live
                    .heads
                    .commit(&design_text, applied.ticket, written.version, applied.tip);
                state.live.hub.wake_design(&design_text);
                estate_routes::schedule(&state, tenant, design_id, session);
            }
        }
        Err(e) => {
            if let Some(applied) = written.applied {
                state.live.heads.abort(&design_text, applied.ticket);
            }
            return Err(SessionError::Db(e).into());
        }
    }

    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        format!("{}\n", written.version),
    )
        .into_response())
}

/// `GET /organisations/{organisation}/designs/{design}/live?since=N`: the feed.
/// Needs `read`. Frames are `u8 type ‖ u64_le version ‖ u32_le length ‖ bytes`
/// (see `live.rs`); the body stays open until the stream is ended (ten
/// minutes, a failed authority check, a resync, or the client going away).
async fn live_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let since: i64 = signed
        .query_param("since")
        .ok_or(SessionError::Malformed("since"))?
        .parse()
        .ok()
        .filter(|v| *v >= 0)
        .ok_or(SessionError::Malformed("since"))?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx =
        authorise_on_design(&tx, &state, &session, tenant, design_id, Capability::Read).await?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    if scope.is_none() {
        return Err(DesignError::NoSuchDesign.into());
    }
    let head: Vec<u8> = tx
        .query_opt(
            "SELECT head_seal FROM organisation_auth_head WHERE organisation_id = $1",
            &[&ctx.tenant().to_string()],
        )
        .await
        .map_err(SessionError::Db)?
        .map(|r| r.get(0))
        .ok_or(SessionError::Corrupt("authority head"))?;
    let account = ctx.actor().to_string();
    let name: String = tx
        .query_opt(
            "SELECT display_name FROM accounts WHERE id = $1",
            &[&account],
        )
        .await
        .map_err(SessionError::Db)?
        .map(|r| r.get(0))
        .unwrap_or_default();
    tx.commit().await.map_err(SessionError::Db)?;
    drop(client);

    let tail = live::open(live::Opening {
        state: state.clone(),
        tenant,
        design: design_id,
        scope,
        session,
        account,
        name,
        since,
        head,
    })
    .map_err(|refusal| {
        RouteError::Limited(match refusal {
            live::Refusal::Account => "too many live streams for this account",
            live::Refusal::AccountDesign => "too many live streams on this design for this account",
            live::Refusal::Design => "too many live streams on this design",
        })
    })?;

    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        "application/octet-stream"
            .parse()
            .expect("a static content type is a valid header value"),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        "no-store"
            .parse()
            .expect("a static cache-control is a valid header value"),
    );
    // So the operator's proxy neither buffers nor idles the stream.
    headers.insert(
        "x-accel-buffering",
        "no".parse()
            .expect("a static header value is a valid header value"),
    );
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(tail));
    Ok((StatusCode::OK, headers, body).into_response())
}

/// `POST /organisations/{organisation}/designs/{design}/presence`: where the
/// signed-in person is. Needs `read`. Body: JSON `{"view": "canvas" |
/// "inventory", "selected": <element id> | null}`, at most 256 bytes
/// ([`live::parse_presence`]). Held only while the person has a stream on this
/// design.
async fn presence_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let (view, selected) =
        live::parse_presence(&signed.body).ok_or(SessionError::Malformed("presence body"))?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx =
        authorise_on_design(&tx, &state, &session, tenant, design_id, Capability::Read).await?;
    let account = ctx.actor().to_string();
    let design_text = design_id.to_string();
    if !state.live.hub.allow_presence(&account, &design_text) {
        return Err(RouteError::Limited("too many presence updates; slow down"));
    }
    tx.commit().await.map_err(SessionError::Db)?;
    state
        .live
        .hub
        .set_presence(&design_text, &account, view, selected);

    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        "ok\n",
    )
        .into_response())
}

/// `POST /organisations/{organisation}/designs/{design}/pointer`: where the
/// signed-in person's pointer is on the canvas, in canvas coordinates. Needs
/// `read`. Body: `{"pointer": {"x": n, "y": n}}` or `{"pointer": null}`, at
/// most 128 bytes ([`live::parse_pointer`]). Relayed to the others on the
/// canvas through the live stream, held in memory and never stored; its own
/// rate limit, apart from presence.
async fn pointer_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let pointer =
        live::parse_pointer(&signed.body).ok_or(SessionError::Malformed("pointer body"))?;

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx =
        authorise_on_design(&tx, &state, &session, tenant, design_id, Capability::Read).await?;
    let account = ctx.actor().to_string();
    let design_text = design_id.to_string();
    if !state.live.hub.allow_pointer(&account, &design_text) {
        return Err(RouteError::Limited("too many pointer updates; slow down"));
    }
    tx.commit().await.map_err(SessionError::Db)?;
    state.live.hub.set_pointer(&design_text, &account, pointer);

    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        "ok\n",
    )
        .into_response())
}

// ---- History ----

/// The most entries one page of History may ask for.
pub const HISTORY_PAGE_MAX: i64 = 500;

/// `GET /organisations/{organisation}/designs/{design}/history[?newest=N[&before=SEQ]]`:
/// the chain entries for this design, in order. Requires at least `read`. A
/// design chain stores its metadata in the clear (§7.3), so no key beyond the
/// open tenant context is needed.
///
/// With `newest`, only the newest `N` (at most [`HISTORY_PAGE_MAX`]) entries,
/// and with `before` only those older than entry `SEQ`: a design with millions
/// of changes (r53) is listed a page at a time, each page read off the end of
/// the chain's primary key. Without, every entry, as before.
async fn history_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let number = |name: &'static str| -> Result<Option<i64>, RouteError> {
        signed
            .query_param(name)
            .map(|v| v.parse::<i64>().map_err(|_| SessionError::Malformed(name)))
            .transpose()
            .map_err(RouteError::from)
    };
    let newest = number("newest")?;
    let before = number("before")?;
    if newest.is_some_and(|n| !(1..=HISTORY_PAGE_MAX).contains(&n))
        || (before.is_some() && newest.is_none())
    {
        return Err(SessionError::Malformed("newest").into());
    }

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx =
        authorise_on_design(&tx, &state, &session, tenant, design_id, Capability::Read).await?;

    // `authorise_on_design` alone does not prove the design exists: an
    // organisation-wide grant clears it for an id nothing was created under.
    let exists = tx
        .query_opt(
            "SELECT 1 FROM designs WHERE id = $1 AND organisation_id = $2",
            &[&design_id.to_string(), &ctx.tenant().to_string()],
        )
        .await
        .map_err(SessionError::Db)?;
    if exists.is_none() {
        return Err(RouteError::Design(DesignError::NoSuchDesign));
    }

    let rows = tx
        .query(
            "SELECT e.seq, e.entry_type, e.chain_key_epoch, e.design_version, \
                    coalesce(c.created_by, p.created_by), \
                    extract(epoch FROM e.created_at)::bigint, k.label, \
                    coalesce(c.batch_id, p.batch_tail) \
             FROM chain_entries e \
             LEFT JOIN design_change c \
               ON c.design_id = e.design_id AND c.organisation_id = e.organisation_id \
              AND c.design_version = e.design_version AND e.entry_type = 'change' \
             LEFT JOIN design_payload p \
               ON p.design_id = e.design_id AND p.organisation_id = e.organisation_id \
              AND p.design_version = e.design_version AND e.entry_type IN ('create', 'update') \
             LEFT JOIN ai_design_changes a \
               ON a.design_id = e.design_id AND a.organisation_id = e.organisation_id \
              AND a.design_version = e.design_version AND e.entry_type = 'change' \
             LEFT JOIN ai_keys k ON k.id = a.key_id AND k.organisation_id = a.organisation_id \
             WHERE e.chain_kind = 'design' AND e.chain_id = $1 AND e.design_id = $1 \
               AND e.organisation_id = $2 AND ($3::bigint IS NULL OR e.seq < $3) \
             ORDER BY e.seq DESC LIMIT $4",
            &[
                &design_id.to_string(),
                &ctx.tenant().to_string(),
                &before,
                &newest,
            ],
        )
        .await
        .map_err(SessionError::Db)?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows.into_iter().rev() {
        let seq: i64 = row.get(0);
        let entry_type_text: String = row.get(1);
        let chain_key_epoch: i32 = row.get(2);
        let design_version: Option<i64> = row.get(3);
        let actor: Option<String> = row.get(4);
        let at_unix: i64 = row.get(5);
        // ADR-0077 decision 5: the connection an AI made this change through, by its label.
        let via_ai: Option<String> = row.get(6);
        // #140: the last batch this version carries (a change's own batch), so History reads what
        // a save changed off the open design instead of downloading two versions.
        let batch_tail: Option<String> = row.get(7);
        let entry_type = chain::StoredEntryType::from_column(&entry_type_text);

        let mut map = BTreeMap::new();
        map.insert("seq".to_string(), Json::Int(seq));
        map.insert(
            "entry_type".to_string(),
            Json::Str(entry_type.as_str().to_string()),
        );
        map.insert(
            "chain_key_epoch".to_string(),
            Json::Int(i64::from(chain_key_epoch)),
        );
        map.insert(
            "design_version".to_string(),
            match design_version {
                Some(v) => Json::Int(v),
                None => Json::Null,
            },
        );
        map.insert("at_unix".to_string(), Json::Int(at_unix));
        map.insert("actor".to_string(), actor.map_or(Json::Null, Json::Str));
        if let Some(label) = via_ai {
            map.insert("via_ai".to_string(), Json::Str(label));
        }
        if let Some(tail) = batch_tail {
            map.insert("batch_tail".to_string(), Json::Str(tail));
        }
        out.push(Json::Obj(map));
    }

    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(out)))
}

// ---- Verify ----

/// `GET /organisations/{organisation}/designs/{design}/verify[?deep=true]`:
/// storage §11.2's three outcomes by name: `verified`, `broken_at`,
/// `cannot_verify_under_key_epoch`. Requires at least `read`. ADR-0054 #5: one
/// transaction (see [`open_design_handler`]).
async fn verify_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let tenant = parse_organisation(&organisation)?;
    let design_id = parse_design(&design)?;
    let deep = matches!(signed.query_param("deep"), Some("1") | Some("true"));

    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let scope = design_scope(&tx, &ctx, design_id).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };

    let report = designs::verify_design_in_tx(&tx, &auth, design_id, scope, deep).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    Ok(json_response(json_of_report(&report)))
}

/// §11.2's three outcomes by name, never a boolean (module doc).
fn json_of_report(report: &chain::Report) -> Json {
    let mut map = BTreeMap::new();

    let outcome_name = match &report.outcome {
        chain::Outcome::Verified { .. } => "verified",
        chain::Outcome::BrokenAt { .. } => "broken_at",
        chain::Outcome::CannotVerifyUnderKeyEpoch { .. } => "cannot_verify_under_key_epoch",
    };
    map.insert("outcome".to_string(), Json::Str(outcome_name.to_string()));

    match &report.outcome {
        chain::Outcome::Verified { entries } => {
            map.insert("entries".to_string(), Json::Int(*entries as i64));
        }
        chain::Outcome::BrokenAt {
            seq,
            reason,
            verified_before,
            metadata: _,
            entry_type,
            chain_key_epoch,
            design_version,
        } => {
            map.insert("seq".to_string(), Json::Int(*seq));
            map.insert("reason".to_string(), Json::Str(format!("{reason:?}")));
            map.insert(
                "verified_before".to_string(),
                Json::Int(*verified_before as i64),
            );
            map.insert(
                "entry_type".to_string(),
                match entry_type {
                    Some(t) => Json::Str(t.as_str().to_string()),
                    None => Json::Null,
                },
            );
            map.insert(
                "chain_key_epoch".to_string(),
                match chain_key_epoch {
                    Some(e) => Json::Int(i64::from(*e)),
                    None => Json::Null,
                },
            );
            map.insert(
                "design_version".to_string(),
                match design_version {
                    Some(v) => Json::Int(*v),
                    None => Json::Null,
                },
            );
        }
        chain::Outcome::CannotVerifyUnderKeyEpoch {
            epochs,
            ranges,
            verified_before,
        } => {
            map.insert(
                "epochs".to_string(),
                Json::Arr(epochs.iter().map(|e| Json::Int(i64::from(*e))).collect()),
            );
            map.insert(
                "ranges".to_string(),
                Json::Arr(
                    ranges
                        .iter()
                        .map(|(a, b)| Json::Arr(vec![Json::Int(*a), Json::Int(*b)]))
                        .collect(),
                ),
            );
            map.insert(
                "verified_before".to_string(),
                Json::Int(*verified_before as i64),
            );
        }
    }

    map.insert(
        "depth".to_string(),
        Json::Str(
            match report.depth {
                chain::Depth::Links => "links",
                chain::Depth::Deep => "deep",
            }
            .to_string(),
        ),
    );
    map.insert(
        "content".to_string(),
        Json::Str(
            match report.content {
                chain::ContentState::Rebound => "rebound",
                chain::ContentState::NotRebound => "not_rebound",
            }
            .to_string(),
        ),
    );
    map.insert(
        "coverage".to_string(),
        match &report.coverage {
            Some(c) => {
                let mut cm = BTreeMap::new();
                cm.insert(
                    "epochs".to_string(),
                    Json::Arr(c.epochs.iter().map(|e| Json::Int(i64::from(*e))).collect()),
                );
                cm.insert(
                    "ranges".to_string(),
                    Json::Arr(
                        c.ranges
                            .iter()
                            .map(|(a, b)| Json::Arr(vec![Json::Int(*a), Json::Int(*b)]))
                            .collect(),
                    ),
                );
                cm.insert("entries".to_string(), Json::Int(c.entries as i64));
                Json::Obj(cm)
            }
            None => Json::Null,
        },
    );
    map.insert("summary".to_string(), Json::Str(report.summary()));

    Json::Obj(map)
}

// ---- Explainers: public reference text, behind a session and nothing else ----

/// Read `<root>/corpus/` and keep only its explainer entries. The whole corpus is
/// loaded because that is the loader that checks it; a corpus that will not load
/// is a startup failure, as the catalogue is.
pub fn load_explainers(root: &Path) -> Result<Vec<ExplainerEntry>, fathom_corpus::LoadError> {
    Ok(fathom_corpus::load::load_corpus(&root.join("corpus"))?.explainers)
}

/// `reviewed_by` still a placeholder (`<named human>`, `pending: …`): nobody has
/// vouched for the entry, and the client labels it Unreviewed (OPEN-QUESTIONS E2).
fn explainer_is_reviewed(reviewed_by: &str) -> bool {
    let r = reviewed_by.trim();
    !(r.is_empty() || r.starts_with('<') || r.starts_with("pending"))
}

fn json_of_explainer(e: &ExplainerEntry) -> Json {
    fn opt(map: &mut BTreeMap<String, Json>, key: &str, v: &Option<String>) {
        map.insert(
            key.to_string(),
            v.as_ref().map_or(Json::Null, |s| Json::Str(s.clone())),
        );
    }
    let mut map = BTreeMap::new();
    map.insert("id".to_string(), Json::Str(e.id.clone()));
    map.insert("class".to_string(), Json::Str(e.class.clone()));
    opt(&mut map, "title", &e.title);
    opt(&mut map, "subject", &e.subject_path);
    map.insert(
        "platforms".to_string(),
        Json::Arr(e.platforms.iter().cloned().map(Json::Str).collect()),
    );
    opt(&mut map, "tab", &e.tab);
    opt(&mut map, "terse", &e.terse);
    opt(&mut map, "explained", &e.explained);
    opt(&mut map, "teaching", &e.teaching);
    opt(&mut map, "breaks_if_wrong", &e.breaks_if_wrong);
    opt(&mut map, "reviewed_on", &e.reviewed_on);
    map.insert(
        "reviewed".to_string(),
        Json::Bool(explainer_is_reviewed(&e.reviewed_by)),
    );
    let sources = e
        .sources
        .iter()
        .map(|s| {
            let mut m = BTreeMap::new();
            opt(&mut m, "publisher", &s.publisher);
            m.insert("doc".to_string(), Json::Str(s.doc.clone()));
            opt(&mut m, "url", &s.url);
            opt(&mut m, "read_on", &s.read_on);
            opt(&mut m, "note", &s.note);
            Json::Obj(m)
        })
        .collect();
    map.insert("sources".to_string(), Json::Arr(sources));
    Json::Obj(map)
}

/// `GET /learn/explainers`: every explainer entry, for the About cards and the
/// Learn library. Reference text from the corpus, the same for every caller.
async fn explainers_handler(
    State(state): State<DesignApiState>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (_, tx) = signed.verify_and_commit(&state, tx).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        state.explainers.iter().map(json_of_explainer).collect(),
    )))
}

/// `GET /organisations/{o}/termix`: the operator's Termix for this person in this organisation
/// (ADR-0078). `{"url": <origin> | null, "off": null | "everyone" | "you"}`. `url` is null when
/// the operator named no Termix, and when a steward turned it off (`off` says for whom).
async fn termix_handler(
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
    let (tx, ctx, _) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let off = crate::termix::off_for(&tx, &ctx.tenant().to_string(), &ctx.actor().to_string())
        .await
        .map_err(SessionError::Db)?;
    let fetch = crate::termix::fetch_on(&tx, &ctx.tenant().to_string())
        .await
        .map_err(SessionError::Db)?;
    tx.commit().await.map_err(SessionError::Db)?;
    let url = match (&state.termix, off) {
        (Some(t), None) => Json::Str(t.origin().to_string()),
        _ => Json::Null,
    };
    let mut body = BTreeMap::new();
    body.insert("url".to_string(), url);
    body.insert(
        "off".to_string(),
        off.map_or(Json::Null, |o| Json::Str(o.to_string())),
    );
    // ADR-0080 decision 9: whether a steward turned Fetch from Termix on here.
    body.insert(
        "fetch".to_string(),
        Json::Bool(fetch && state.termix.is_some() && off.is_none()),
    );
    Ok(json_response(Json::Obj(body)))
}

/// `POST /organisations/{o}/termix`: body `{"off": bool}`. A steward turns Termix off, or back
/// on, for everyone in the organisation. See [`crate::termix::set`].
async fn organisation_termix_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    termix_switch(state, organisation, None, signed).await
}

/// `POST /organisations/{o}/termix/fetch`: body `{"on": bool}`. A steward turns Fetch from Termix
/// on, or off, for everyone in the organisation (ADR-0080 decision 9). See
/// [`crate::termix::set_fetch`].
async fn termix_fetch_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["on"])?;
    let Some(Json::Bool(on)) = m.remove("on") else {
        return Err(SessionError::Malformed("request body").into());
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
    let answer = crate::termix::set_fetch(&tx, &auth, on).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

/// `POST /organisations/{o}/people/{account}/termix`: body `{"off": bool}`. A steward turns
/// Termix off, or back on, for one member. See [`crate::termix::set`].
async fn member_termix_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, account)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let account: repo::AccountId = account
        .parse()
        .map_err(|_| SessionError::Malformed("account id"))?;
    termix_switch(state, organisation, Some(account.to_string()), signed).await
}

async fn termix_switch(
    state: DesignApiState,
    organisation: String,
    account: Option<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["off"])?;
    let Some(Json::Bool(off)) = m.remove("off") else {
        return Err(SessionError::Malformed("request body").into());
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
    let answer = crate::termix::set(&tx, &auth, account.as_deref(), off).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

/// `GET /organisations/{o}/device-read`: whether this server allows device reading, whether its
/// reader answers, and what a Steward set here (ADR-0082 §4.4). Any member may read it, so the
/// device panel knows whether to offer Read now. See [`crate::device_read::view`].
async fn device_read_handler(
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
    let (tx, ctx, _) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let settings = crate::device_read::load(&tx, &ctx.tenant().to_string())
        .await
        .map_err(SessionError::Db)?;
    tx.commit().await.map_err(SessionError::Db)?;
    let reader = match &state.device_reader {
        Some(t) => crate::device_read::ping(t.as_ref()).await,
        None => false,
    };
    Ok(json_response(crate::device_read::view(
        &settings,
        state.device_reader.is_some(),
        reader,
    )))
}

/// `POST /organisations/{o}/device-read`: body `{"on": bool, "ranges"?: [{cidr, snmpPort?,
/// sshPort?}]}`. A Steward turns reading on or off here and sets the management ranges, together;
/// without `ranges` the list stays as it is.
/// See [`crate::device_read::set`].
async fn device_read_set_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["on", "ranges"])?;
    let Some(Json::Bool(on)) = m.remove("on") else {
        return Err(SessionError::Malformed("request body").into());
    };
    let ranges = match m.remove("ranges") {
        None => None,
        Some(j) => match crate::device_read::ranges_from_json(&j) {
            Ok(r) => Some(r),
            // The Steward typed it, so they are told which entry and why.
            Err(why) => return Ok((StatusCode::BAD_REQUEST, format!("{why}\n")).into_response()),
        },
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
    let answer =
        crate::device_read::set(&tx, &auth, on, ranges, state.device_reader.is_some()).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(answer))
}

// ---- Catalogue: public reference data, behind a session and nothing else ----

/// `GET /catalogue/models`: every model this deployment's corpus carries, enough
/// to populate a picker.
async fn catalogue_list_handler(
    State(state): State<DesignApiState>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (_, tx) = signed.verify_and_commit(&state, tx).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let items = state
        .catalogue
        .iter()
        .map(|m| {
            let mut map = BTreeMap::new();
            map.insert("vendor".to_string(), Json::Str(m.vendor.clone()));
            map.insert("model".to_string(), Json::Str(m.model.clone()));
            map.insert("rack_units".to_string(), Json::Int(i64::from(m.rack_units)));
            Json::Obj(map)
        })
        .collect();
    Ok(json_response(Json::Arr(items)))
}

/// `GET /catalogue/models/{vendor}/{model}`: one model's full detail, including
/// every faceplate's ports **already positioned and numbered**
/// (`Faceplate::ports`), so the browser does not recompute the odd/even, 12-port
/// or uplink-right rules.
async fn catalogue_model_handler(
    State(state): State<DesignApiState>,
    PathExtractor((vendor, model)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (_, tx) = signed.verify_and_commit(&state, tx).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    match state
        .catalogue
        .iter()
        .find(|m| m.vendor == vendor && m.model == model)
    {
        Some(m) => Ok(json_response(json_of_model(m))),
        None => Ok((StatusCode::NOT_FOUND, "no such model\n").into_response()),
    }
}

fn json_of_model(m: &Model) -> Json {
    let mut map = BTreeMap::new();
    map.insert("vendor".to_string(), Json::Str(m.vendor.clone()));
    map.insert("model".to_string(), Json::Str(m.model.clone()));
    map.insert("rack_units".to_string(), Json::Int(i64::from(m.rack_units)));
    map.insert("reviewed_by".to_string(), Json::Str(m.reviewed_by.clone()));

    let mut source = BTreeMap::new();
    source.insert("cite".to_string(), Json::Str(m.source.cite.clone()));
    source.insert("read_on".to_string(), Json::Str(m.source.read_on.clone()));
    map.insert("source".to_string(), Json::Obj(source));

    map.insert(
        "psu_slots".to_string(),
        Json::Arr(m.psu_slots.iter().map(json_of_psu_slot).collect()),
    );
    if !m.card_slots.is_empty() {
        map.insert(
            "card_slots".to_string(),
            Json::Arr(
                m.card_slots
                    .iter()
                    .map(|s| {
                        let mut slot = BTreeMap::new();
                        slot.insert("name".to_string(), Json::Str(s.name.clone()));
                        slot.insert(
                            "face".to_string(),
                            Json::Str(json_of_face(s.face).to_string()),
                        );
                        Json::Obj(slot)
                    })
                    .collect(),
            ),
        );
    }

    map.insert(
        "faceplates".to_string(),
        Json::Arr(m.faceplates.iter().map(json_of_faceplate).collect()),
    );
    if let Some(size) = m.size_mm {
        let mut obj = BTreeMap::new();
        obj.insert("width".to_string(), Json::Int(i64::from(size.width)));
        obj.insert("depth".to_string(), Json::Int(i64::from(size.depth)));
        obj.insert("height".to_string(), Json::Int(i64::from(size.height)));
        map.insert("size_mm".to_string(), Json::Obj(obj));
    }

    Json::Obj(map)
}

/// ADR-0050 §3/§4: a PSU bay is a positioned entry on a face, not a count (see
/// `fathom_corpus::catalogue::PsuSlot`).
fn json_of_psu_slot(s: &PsuSlot) -> Json {
    let mut map = BTreeMap::new();
    map.insert("name".to_string(), Json::Str(s.name.clone()));
    map.insert("hot_swap".to_string(), Json::Bool(s.hot_swap));
    map.insert(
        "face".to_string(),
        Json::Str(json_of_face(s.face).to_string()),
    );
    let mut position = BTreeMap::new();
    position.insert(
        "row".to_string(),
        Json::Str(json_of_row(s.position.row).to_string()),
    );
    position.insert(
        "column".to_string(),
        Json::Int(i64::from(s.position.column)),
    );
    map.insert("position".to_string(), Json::Obj(position));
    Json::Obj(map)
}

fn json_of_face(f: Face) -> &'static str {
    match f {
        Face::Front => "front",
        Face::Rear => "rear",
        Face::Left => "left",
        Face::Right => "right",
        Face::Top => "top",
    }
}

fn json_of_row(r: Row) -> &'static str {
    match r {
        Row::Top => "top",
        Row::Bottom => "bottom",
        Row::Single => "single",
    }
}

fn json_of_role(r: Role) -> &'static str {
    match r {
        Role::Access => "access",
        Role::Uplink => "uplink",
        Role::Management => "management",
        Role::Console => "console",
    }
}

fn json_of_faceplate(f: &fathom_corpus::catalogue::Faceplate) -> Json {
    let mut map = BTreeMap::new();
    map.insert(
        "face".to_string(),
        Json::Str(json_of_face(f.face).to_string()),
    );
    map.insert("port_count".to_string(), Json::Int(i64::from(f.port_count)));
    map.insert(
        "ports".to_string(),
        Json::Arr(f.ports().iter().map(json_of_port).collect()),
    );
    Json::Obj(map)
}

/// `number` and `name` are the mirror-image pair `Port` carries (ADR-0050 §5): a
/// numbered port sends `number` and `name: null`; a named port (`me0`, `con`)
/// sends `number: null` and `name`. `uplink` stays beside the fuller `role` (see
/// `Port::uplink`).
fn json_of_port(p: &Port) -> Json {
    let mut map = BTreeMap::new();
    map.insert("kind".to_string(), Json::Str(p.kind.token().to_string()));
    map.insert(
        "number".to_string(),
        p.number.map_or(Json::Null, |n| Json::Int(i64::from(n))),
    );
    map.insert(
        "name".to_string(),
        p.name.clone().map_or(Json::Null, Json::Str),
    );
    map.insert("uplink".to_string(), Json::Bool(p.uplink));
    map.insert(
        "role".to_string(),
        Json::Str(json_of_role(p.role).to_string()),
    );
    map.insert("row".to_string(), Json::Str(json_of_row(p.row).to_string()));
    map.insert("column".to_string(), Json::Int(i64::from(p.column)));
    map.insert(
        "group_gap_before".to_string(),
        Json::Bool(p.group_gap_before),
    );
    Json::Obj(map)
}

// ---- Custom-field definitions (ADR-0062) ----
//
// Bodies are canonical JSON (sorted keys, no whitespace, one trailing LF).

/// Verify the session, open the tenant context and the organisation content key.
async fn begin_org<'a>(
    state: &DesignApiState,
    signed: &Signed,
    client: &'a mut deadpool_postgres::Client,
    organisation: &str,
) -> Result<(Transaction<'a>, TenantContext, crate::keys::DataKey), RouteError> {
    let tenant = parse_organisation(organisation)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    Ok((tx, ctx, tenant_key))
}

/// [`begin_org`], keeping the verified session for [`reopen_org`]: a route that makes a network
/// round between two transactions (an outside vault, ADR-0071 part four) verifies the signed
/// request once and opens its second transaction from the same session, never holding a
/// database transaction across the network.
async fn begin_org_keep<'a>(
    state: &DesignApiState,
    signed: &Signed,
    client: &'a mut deadpool_postgres::Client,
    organisation: &str,
) -> Result<
    (
        Transaction<'a>,
        TenantContext,
        crate::keys::DataKey,
        sessions::VerifiedSession,
    ),
    RouteError,
> {
    let tenant = parse_organisation(organisation)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    Ok((tx, ctx, tenant_key, session))
}

/// The second transaction of such a route: the tenant context opened again from the session
/// the first one verified, so a membership ended in between is noticed.
async fn reopen_org<'a>(
    state: &DesignApiState,
    session: &sessions::VerifiedSession,
    client: &'a mut deadpool_postgres::Client,
    organisation: &str,
) -> Result<(Transaction<'a>, TenantContext, crate::keys::DataKey), RouteError> {
    let tenant = parse_organisation(organisation)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let ctx = sessions::open_tenant_context(&tx, tenant, session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    Ok((tx, ctx, tenant_key))
}

/// The body as an object whose keys are all among `allowed`.
fn object_body(body: &[u8], allowed: &[&str]) -> Result<BTreeMap<String, Json>, SessionError> {
    match Json::parse_canonical(body) {
        Ok(Json::Obj(m)) if m.keys().all(|k| allowed.contains(&k.as_str())) => Ok(m),
        _ => Err(SessionError::Malformed("request body")),
    }
}

fn str_field(m: &mut BTreeMap<String, Json>, key: &str) -> Result<Option<String>, SessionError> {
    match m.remove(key) {
        None => Ok(None),
        Some(Json::Str(s)) => Ok(Some(s)),
        Some(_) => Err(SessionError::Malformed("request body")),
    }
}

fn choices_field(m: &mut BTreeMap<String, Json>) -> Result<Option<Vec<String>>, SessionError> {
    match m.remove("choices") {
        None => Ok(None),
        Some(Json::Arr(items)) => items
            .into_iter()
            .map(|j| match j {
                Json::Str(s) => Ok(s),
                _ => Err(SessionError::Malformed("request body")),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(SessionError::Malformed("request body")),
    }
}

fn if_version_field(m: &mut BTreeMap<String, Json>) -> Result<i64, SessionError> {
    match m.remove("ifVersion") {
        Some(Json::Int(v)) if v >= 1 => Ok(v),
        _ => Err(SessionError::Malformed("request body")),
    }
}

fn parse_definition_id(text: &str) -> Result<String, SessionError> {
    fathom_id::Ulid::decode(text)
        .map(|u| u.to_string())
        .map_err(|_| SessionError::Malformed("field definition id"))
}

/// `GET /organisations/{o}/field-definitions`: every definition, archived ones
/// flagged. Any member.
async fn list_field_definitions_handler(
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
    let defs = field_defs::list(&tx, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        defs.iter()
            .map(field_defs::FieldDefinition::to_json)
            .collect(),
    )))
}

/// `POST /organisations/{o}/field-definitions`: body `{kind, name, type, choices?}`.
/// Needs `draw` somewhere in the organisation.
async fn create_field_definition_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["kind", "name", "type", "choices"])?;
    let kind = str_field(&mut m, "kind")?.ok_or(SessionError::Malformed("request body"))?;
    let name = str_field(&mut m, "name")?.ok_or(SessionError::Malformed("request body"))?;
    let ty = str_field(&mut m, "type")?.ok_or(SessionError::Malformed("request body"))?;
    let choices = choices_field(&mut m)?.unwrap_or_default();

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
    let def = field_defs::create(&tx, &auth, &kind, &name, &ty, &choices).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(def.to_json()))
}

/// `PATCH /organisations/{o}/field-definitions/{id}`: body `{name?, choices?,
/// ifVersion}`. The creator or an organisation admin.
async fn update_field_definition_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, definition)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let id = parse_definition_id(&definition)?;
    let mut m = object_body(&signed.body, &["name", "choices", "ifVersion"])?;
    let if_version = if_version_field(&mut m)?;
    let name = str_field(&mut m, "name")?;
    let choices = choices_field(&mut m)?;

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
    let def = field_defs::update(
        &tx,
        &auth,
        &id,
        if_version,
        name.as_deref(),
        choices.as_deref(),
    )
    .await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(def.to_json()))
}

/// `POST /organisations/{o}/field-definitions/{id}/archive`: body `{ifVersion}`.
/// The creator or an organisation admin.
async fn archive_field_definition_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, definition)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let id = parse_definition_id(&definition)?;
    let mut m = object_body(&signed.body, &["ifVersion"])?;
    let if_version = if_version_field(&mut m)?;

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
    let def = field_defs::archive(&tx, &auth, &id, if_version).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(def.to_json()))
}

// ---- Faceplate templates and Cables lists (migration 0076, sign-off r114) ----

/// `GET /organisations/{o}/faceplate-templates`: the organisation's shared list. Any member.
async fn list_templates_handler(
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
    let found = faceplate_templates::list(&tx, &auth).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        found
            .iter()
            .map(faceplate_templates::FaceplateTemplate::to_json)
            .collect(),
    )))
}

/// `POST /organisations/{o}/faceplate-templates`: body `{name, ports, role?, replaces?}`.
/// Needs `draw` somewhere in the organisation; `replaces` (a template id) is removed in the same
/// transaction, so its maker or a Steward only.
async fn create_template_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["name", "ports", "role", "replaces"])?;
    let name = str_field(&mut m, "name")?.ok_or(SessionError::Malformed("request body"))?;
    let role = match m.remove("role") {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s),
        Some(_) => return Err(SessionError::Malformed("request body").into()),
    };
    let ports = match m.remove("ports") {
        Some(Json::Arr(items)) => faceplate_templates::ports_from_json(items)?,
        _ => return Err(SessionError::Malformed("request body").into()),
    };
    let replaces = str_field(&mut m, "replaces")?
        .map(|r| parse_template_id(&r))
        .transpose()?;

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
    let saved = faceplate_templates::create(
        &tx,
        &auth,
        &name,
        role.as_deref(),
        ports,
        replaces.as_deref(),
    )
    .await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(saved.to_json()))
}

/// `DELETE /organisations/{o}/faceplate-templates/{id}`: its maker or a Steward.
async fn remove_template_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, template)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let id = parse_template_id(&template)?;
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
    faceplate_templates::remove(&tx, &auth, &id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn parse_template_id(text: &str) -> Result<String, SessionError> {
    fathom_id::Ulid::decode(text)
        .map(|u| u.to_string())
        .map_err(|_| SessionError::Malformed("template id"))
}

/// `GET /organisations/{o}/designs/{d}/cable-view`: the caller's own Cables list for the design,
/// as `{view}`, `view` null when none is saved. Needs `read` on the design's place.
async fn get_cable_view_handler(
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
    let view = cable_views::get(&tx, &auth, design_id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    let mut out = BTreeMap::new();
    out.insert("view".to_string(), view.unwrap_or(Json::Null));
    Ok(json_response(Json::Obj(out)))
}

/// `PUT /organisations/{o}/designs/{d}/cable-view`: body `{view}`, the whole Cables list. Last
/// write wins. Needs `read` on the design's place.
async fn put_cable_view_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["view"])?;
    let view = m
        .remove("view")
        .ok_or(SessionError::Malformed("request body"))?;
    cable_views::check(&view)?;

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
    cable_views::put(&tx, &auth, design_id, &view).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---- Cable corrections from the floor ----

/// `GET /organisations/{o}/designs/{d}/corrections`: a `draw` caller sees every open correction
/// on the design, a `read` caller only their own. See [`corrections::list`].
async fn list_corrections_handler(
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
    let found = corrections::list(&tx, &auth, design_id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        found.iter().map(corrections::Correction::to_json).collect(),
    )))
}

/// `POST /organisations/{o}/designs/{d}/corrections`: body `{cable, kind, text?}`. Needs `read`
/// on the design's place; see [`corrections::create`].
async fn create_correction_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["cable", "kind", "text"])?;
    let cable = str_field(&mut m, "cable")?.ok_or(SessionError::Malformed("request body"))?;
    let kind = str_field(&mut m, "kind")?.ok_or(SessionError::Malformed("request body"))?;
    let text = str_field(&mut m, "text")?.unwrap_or_default();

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
    let made = corrections::create(&tx, &auth, design_id, &cable, &kind, &text).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(made.to_json()))
}

async fn decide_correction(
    state: DesignApiState,
    path: (String, String, String),
    signed: Signed,
    verb: corrections::Verb,
) -> Result<Response, RouteError> {
    let (organisation, design, correction) = path;
    let design_id = parse_design(&design)?;
    let id = fathom_id::Ulid::decode(&correction)
        .map(|u| u.to_string())
        .map_err(|_| SessionError::Malformed("correction id"))?;
    let mut m = object_body(&signed.body, &["ifVersion"])?;
    let if_version = if_version_field(&mut m)?;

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
    let done = corrections::decide(&tx, &auth, design_id, &id, if_version, verb).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(done.to_json()))
}

/// `POST .../corrections/{id}/accept`: body `{ifVersion}`. Needs `draw`.
async fn accept_correction_handler(
    State(state): State<DesignApiState>,
    PathExtractor(path): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    decide_correction(state, path, signed, corrections::Verb::Accept).await
}

/// `POST .../corrections/{id}/dismiss`: body `{ifVersion}`. Needs `draw`.
async fn dismiss_correction_handler(
    State(state): State<DesignApiState>,
    PathExtractor(path): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    decide_correction(state, path, signed, corrections::Verb::Dismiss).await
}

/// `POST .../corrections/{id}/reopen`: body `{ifVersion}`. Needs `draw`. An ACCEPTED correction
/// goes back to open (the edit it was accepted for failed); a dismissed one cannot, because its
/// text was scrubbed when it was dismissed.
async fn reopen_correction_handler(
    State(state): State<DesignApiState>,
    PathExtractor(path): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    decide_correction(state, path, signed, corrections::Verb::Reopen).await
}

// ---- Verify: counts ----

/// A ULID path segment in its canonical form; `what` names it in the refusal.
fn parse_ulid(text: &str, what: &'static str) -> Result<String, SessionError> {
    fathom_id::Ulid::decode(text)
        .map(|u| u.to_string())
        .map_err(|_| SessionError::Malformed(what))
}

fn parse_count_id(text: &str) -> Result<String, SessionError> {
    parse_ulid(text, "count id")
}

/// `GET /organisations/{o}/designs/{d}/counts`: a `draw` caller sees every open and finished count
/// and the newest decided ones, a `read` caller only the counts they started. See [`counts::list`].
async fn list_counts_handler(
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
    let found = counts::list(&tx, &auth, design_id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        found.iter().map(counts::Count::to_json).collect(),
    )))
}

/// `POST /organisations/{o}/designs/{d}/counts`: body `{scopeKind, scope, note?}`. Needs `read` on
/// the design's place; see [`counts::start`].
async fn start_count_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["scopeKind", "scope", "note"])?;
    let scope_kind =
        str_field(&mut m, "scopeKind")?.ok_or(SessionError::Malformed("request body"))?;
    let scope = str_field(&mut m, "scope")?.ok_or(SessionError::Malformed("request body"))?;
    let note = str_field(&mut m, "note")?.unwrap_or_default();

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
    let made = counts::start(&tx, &auth, design_id, &scope_kind, &scope, &note).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(made.to_json()))
}

/// `GET .../counts/{id}`: one count with its scans, visible as in [`counts::list`].
async fn get_count_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, count)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let id = parse_count_id(&count)?;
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
    let found = counts::get(&tx, &auth, design_id, &id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(found.to_json()))
}

/// `POST .../counts/{id}/scans`: body `{read, bucket, node?}`. Needs `read`; the count must be
/// open. See [`counts::add_scan`].
async fn add_scan_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, count)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let id = parse_count_id(&count)?;
    let mut m = object_body(&signed.body, &["read", "bucket", "node"])?;
    let read = str_field(&mut m, "read")?.ok_or(SessionError::Malformed("request body"))?;
    let bucket = str_field(&mut m, "bucket")?.ok_or(SessionError::Malformed("request body"))?;
    let node = str_field(&mut m, "node")?;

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
    let made =
        counts::add_scan(&tx, &auth, design_id, &id, &read, &bucket, node.as_deref()).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(made.to_json()))
}

/// What a count's `finish`, `accept` and `dismiss` have in common: the path, `{ifVersion}`, and
/// the answer, the count as it now stands.
#[derive(Clone, Copy)]
enum CountCall {
    Finish,
    Decide(counts::Verb),
}

async fn call_count(
    state: DesignApiState,
    path: (String, String, String),
    signed: Signed,
    call: CountCall,
) -> Result<Response, RouteError> {
    let (organisation, design, count) = path;
    let design_id = parse_design(&design)?;
    let id = parse_count_id(&count)?;
    let mut m = object_body(&signed.body, &["ifVersion"])?;
    let if_version = if_version_field(&mut m)?;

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
    let done = match call {
        CountCall::Finish => counts::finish(&tx, &auth, design_id, &id, if_version).await?,
        CountCall::Decide(verb) => {
            counts::decide(&tx, &auth, design_id, &id, if_version, verb).await?
        }
    };
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(done.to_json()))
}

/// `POST .../counts/{id}/finish`: body `{ifVersion}`. The starter, or anyone with `draw`.
async fn finish_count_handler(
    State(state): State<DesignApiState>,
    PathExtractor(path): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    call_count(state, path, signed, CountCall::Finish).await
}

/// `POST .../counts/{id}/accept`: body `{ifVersion}`. Needs `draw`; the count must be finished.
async fn accept_count_handler(
    State(state): State<DesignApiState>,
    PathExtractor(path): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    call_count(state, path, signed, CountCall::Decide(counts::Verb::Accept)).await
}

/// `POST .../counts/{id}/dismiss`: body `{ifVersion}`. Needs `draw`; the count must be finished.
/// The note and every scan's text are scrubbed.
async fn dismiss_count_handler(
    State(state): State<DesignApiState>,
    PathExtractor(path): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    call_count(
        state,
        path,
        signed,
        CountCall::Decide(counts::Verb::Dismiss),
    )
    .await
}

/// `GET /organisations/{o}/designs/{d}/verified`: for each node, when and by whom an accepted count
/// last found it. `read` or `draw`. See [`counts::last_verified`].
async fn last_verified_handler(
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
    let found = counts::last_verified(&tx, &auth, design_id).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(Json::Arr(
        found.iter().map(counts::Verified::to_json).collect(),
    )))
}

// ---- Response framing ----

/// `Cache-Control: no-store` on all of them, per `api::bytes_response`. Nothing
/// here is a document: it is one caller's answer under one caller's authority,
/// and a shared cache would hold it stale or offer it to the next caller.
fn json_response(j: Json) -> Response {
    (
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        j.to_canonical_bytes(),
    )
        .into_response()
}

// ---- Tests that need no database: the rendering rules ----

#[cfg(test)]
mod tests {
    use super::*;
    use fathom_graph::Graph;
    use fathom_ir::generated::ir_types::NodeKind;

    fn json_text(j: &Json) -> String {
        String::from_utf8(j.to_canonical_bytes()).expect("canonical JSON is UTF-8")
    }

    /// §11.2's three outcomes, named: not a boolean, not collapsed together.
    #[test]
    fn verify_reports_each_of_storage_designs_11_2_three_outcomes_by_name() {
        let verified = chain::Report {
            outcome: chain::Outcome::Verified { entries: 4 },
            depth: chain::Depth::Links,
            content: chain::ContentState::NotRebound,
            coverage: None,
        };
        let text = json_text(&json_of_report(&verified));
        assert!(text.contains("\"outcome\":\"verified\""), "{text}");
        assert!(text.contains("\"entries\":4"), "{text}");

        let broken = chain::Report {
            outcome: chain::Outcome::BrokenAt {
                seq: 2,
                reason: chain::BreakReason::SealDoesNotRecompute,
                verified_before: 1,
                metadata: chain::EntryMetadata::None,
                entry_type: Some(chain::StoredEntryType::Known(chain::EntryType::Update)),
                chain_key_epoch: Some(1),
                design_version: Some(2),
            },
            depth: chain::Depth::Links,
            content: chain::ContentState::NotRebound,
            coverage: None,
        };
        let text = json_text(&json_of_report(&broken));
        assert!(text.contains("\"outcome\":\"broken_at\""), "{text}");
        assert!(text.contains("\"seq\":2"), "{text}");
        assert!(text.contains("\"verified_before\":1"), "{text}");

        let gap = chain::Report {
            outcome: chain::Outcome::CannotVerifyUnderKeyEpoch {
                epochs: vec![7],
                ranges: vec![(3, 5)],
                verified_before: 2,
            },
            depth: chain::Depth::Links,
            content: chain::ContentState::NotRebound,
            coverage: None,
        };
        let text = json_text(&json_of_report(&gap));
        assert!(
            text.contains("\"outcome\":\"cannot_verify_under_key_epoch\""),
            "{text}"
        );
        assert!(text.contains("\"epochs\":[7]"), "{text}");

        // The three outcomes must not read alike.
        assert_ne!(
            json_text(&json_of_report(&verified)),
            json_text(&json_of_report(&broken))
        );
        assert_ne!(
            json_text(&json_of_report(&broken)),
            json_text(&json_of_report(&gap))
        );
    }

    /// A save past the audit spool's bound must surface as itself, not a generic
    /// failure: a different status and a body saying what still works, never the
    /// `500 refused` a corrupt row gets.
    #[tokio::test]
    async fn the_audit_spool_bound_surfaces_as_itself_not_as_a_generic_failure() {
        let spool_response = design_error_response(DesignError::AuditSpoolBeyondBounds {
            bound: crate::audit::Bound::Size,
            oldest_seconds: 120,
            entries: 4,
            bytes: 4096,
        });
        let spool_status = spool_response.status();
        assert_eq!(spool_status, StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(spool_response.into_body(), usize::MAX)
            .await
            .expect("a body");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("NOT saved"), "{text}");
        assert!(text.contains("nothing has been lost"), "{text}");

        let generic_response = design_error_response(DesignError::Corrupt("a stored row"));
        assert_eq!(generic_response.status(), StatusCode::INTERNAL_SERVER_ERROR);

        assert_ne!(
            spool_status,
            generic_response.status(),
            "the typed error must not collapse into the generic one"
        );
    }

    const FIX_DEVICE: &str = "device:01ARZ3NDEKTSV4RRFFQ69G5FAV";
    const FIX_PORT: &str = "physical-port:01ARZ3NDEKTSV4RRFFQ69G5FAW";

    /// A graph with one plan and one step carrying exactly the given texts.
    fn plan_graph(plan: &[(u32, &str)], step: &[(u32, &str)]) -> Graph {
        use fathom_graph::{
            Actor, BatchId, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
        };
        use fathom_id::Ulid;
        let prov = |n: u128| ProvenanceRecord {
            id: ProvenanceId(Ulid(n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(9_999))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "fixture").unwrap();
        let p = g
            .insert_node(NodeKind::MaintenancePlan, Ulid(2), prov(3))
            .unwrap();
        let st = g.insert_node(NodeKind::PlanStep, Ulid(4), prov(5)).unwrap();
        // The two ids the tests below name: an id is exempt from the scan only if it exists.
        for (n, id) in [(6, FIX_DEVICE), (7, FIX_PORT)] {
            let id = fathom_graph::NodeId::parse(id).unwrap();
            g.insert_node(id.kind, id.ulid, prov(n)).unwrap();
        }
        for (i, (key, text)) in plan.iter().enumerate() {
            g.set_field(
                p.into(),
                fathom_ir::bag::FieldKey(*key),
                fathom_ir::scalar::Text((*text).to_owned()),
                prov(10 + i as u128),
            )
            .unwrap();
        }
        for (i, (key, text)) in step.iter().enumerate() {
            g.set_field(
                st.into(),
                fathom_ir::bag::FieldKey(*key),
                fathom_ir::scalar::Text((*text).to_owned()),
                prov(100 + i as u128),
            )
            .unwrap();
        }
        g.end_batch().unwrap();
        g
    }

    /// Plan and step text is scanned like a note; ids in `edit` and `targets` are not
    /// mistaken for credentials, and a credential in any part of them is caught.
    #[test]
    fn find_credential_reads_plan_and_step_text() {
        use fathom_ir::generated::ir_types::{MaintenancePlanField as P, PlanStepField as S};
        let psk = "set security ike policy p pre-shared-key ascii-text $9$Qz7Lx-VYgoJDm5T3";
        let (id, port) = (FIX_DEVICE, FIX_PORT);

        let plan_fields = [
            P::Title.key().0,
            P::WindowStart.key().0,
            P::WindowEnd.key().0,
            P::Author.key().0,
            P::Record.key().0,
        ];
        for k in plan_fields {
            let g = plan_graph(&[(k, psk)], &[]);
            assert_eq!(
                fathom_workspace::find_credential(&g),
                Some(("MaintenancePlan", 1)),
                "{k}"
            );
        }
        let step_fields = [
            S::Change.key().0,
            S::Before.key().0,
            S::After.key().0,
            S::Note.key().0,
            S::DoneAt.key().0,
        ];
        for k in step_fields {
            let g = plan_graph(&[], &[(k, &format!("fine\n{psk}"))]);
            assert_eq!(
                fathom_workspace::find_credential(&g),
                Some(("PlanStep", 2)),
                "{k}"
            );
        }
        // A bare Cisco-style line in a part that holds no prose.
        let g = plan_graph(
            &[],
            &[(
                S::Targets.key().0,
                &format!("{id}\nenable secret 5 Abc12345"),
            )],
        );
        assert_eq!(fathom_workspace::find_credential(&g), Some(("PlanStep", 2)));
        let g = plan_graph(
            &[],
            &[(
                S::Edit.key().0,
                &format!("cut\t{id} password 7 0822455D0A16"),
            )],
        );
        assert_eq!(fathom_workspace::find_credential(&g), Some(("PlanStep", 1)));
        let g = plan_graph(
            &[],
            &[(S::Edit.key().0, &format!("field\t{id}\tDevice.role\t{psk}"))],
        );
        assert_eq!(fathom_workspace::find_credential(&g), Some(("PlanStep", 1)));

        // Honest plans are not refused: ids, prose and a typed value read clean.
        let g = plan_graph(
            &[
                (P::Title.key().0, "Replaced the key switch in rack 4"),
                (P::WindowStart.key().0, "2026-10-03T22:00:00Z"),
            ],
            &[
                (S::Edit.key().0, &format!("cable\t{port}\t{port}")),
                (S::Targets.key().0, &format!("{id}\n{port}")),
                (S::Change.key().0, "Move the uplink to sw-02 before 06:00"),
            ],
        );
        assert_eq!(fathom_workspace::find_credential(&g), None);
        let g = plan_graph(
            &[],
            &[(
                S::Edit.key().0,
                &format!("field\t{id}\tDevice.role\tkey switch"),
            )],
        );
        assert_eq!(fathom_workspace::find_credential(&g), None);
        let g = plan_graph(
            &[],
            &[(S::Edit.key().0, &format!("move\t{id}\t{port}\t4\tfront"))],
        );
        assert_eq!(fathom_workspace::find_credential(&g), None);
    }

    /// A graph with one issue and one step carrying exactly the given texts.
    fn issue_graph(issue_fields: &[(u32, &str)], step: &[(u32, &str)]) -> Graph {
        use fathom_graph::{
            Actor, BatchId, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
        };
        use fathom_id::Ulid;
        let prov = |n: u128| ProvenanceRecord {
            id: ProvenanceId(Ulid(n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(9_999))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "fixture").unwrap();
        let i = g.insert_node(NodeKind::Issue, Ulid(2), prov(3)).unwrap();
        let st = g
            .insert_node(NodeKind::IssueStep, Ulid(4), prov(5))
            .unwrap();
        // The ids the test names: an id is exempt from the scan only if it exists.
        for (n, id) in [
            (6, FIX_DEVICE),
            (7, "maintenance-plan:01ARZ3NDEKTSV4RRFFQ69G5FAW"),
        ] {
            let id = fathom_graph::NodeId::parse(id).unwrap();
            g.insert_node(id.kind, id.ulid, prov(n)).unwrap();
        }
        for (n, (key, text)) in issue_fields.iter().enumerate() {
            let k = fathom_ir::bag::FieldKey(*key);
            let t = fathom_ir::scalar::Text((*text).to_owned());
            g.set_field(i.into(), k, t, prov(10 + n as u128)).unwrap();
        }
        for (n, (key, text)) in step.iter().enumerate() {
            let k = fathom_ir::bag::FieldKey(*key);
            let t = fathom_ir::scalar::Text((*text).to_owned());
            g.set_field(st.into(), k, t, prov(100 + n as u128)).unwrap();
        }
        g.end_batch().unwrap();
        g
    }

    /// Issue and step text is scanned like a plan's; ids in `device`, `plan` and `targets` are not
    /// mistaken for credentials, and a credential in any text part is caught.
    #[test]
    fn find_credential_reads_issue_and_step_text() {
        use fathom_ir::generated::ir_types::{IssueField as I, IssueStepField as S};
        let psk = "set security ike policy p pre-shared-key ascii-text $9$Qz7Lx-VYgoJDm5T3";
        let id = "device:01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let plan = "maintenance-plan:01ARZ3NDEKTSV4RRFFQ69G5FAW";

        for k in [
            I::Title.key().0,
            I::Author.key().0,
            I::OpenedAt.key().0,
            I::Outcome.key().0,
        ] {
            let g = issue_graph(&[(k, psk)], &[]);
            assert_eq!(
                fathom_workspace::find_credential(&g),
                Some(("Issue", 1)),
                "{k}"
            );
        }
        for k in [
            S::Question.key().0,
            S::Detail.key().0,
            S::Note.key().0,
            S::AnsweredAt.key().0,
        ] {
            let g = issue_graph(&[], &[(k, &format!("fine\n{psk}"))]);
            assert_eq!(
                fathom_workspace::find_credential(&g),
                Some(("IssueStep", 2)),
                "{k}"
            );
        }
        let g = issue_graph(
            &[],
            &[(
                S::Targets.key().0,
                &format!("{id}\nenable secret 5 Abc12345"),
            )],
        );
        assert_eq!(
            fathom_workspace::find_credential(&g),
            Some(("IssueStep", 2))
        );
        let g = issue_graph(&[(I::Plan.key().0, "enable secret 5 Abc12345")], &[]);
        assert_eq!(fathom_workspace::find_credential(&g), Some(("Issue", 1)));

        // Honest issues are not refused.
        let g = issue_graph(
            &[
                (I::Title.key().0, "nas-01 is down"),
                (I::Device.key().0, id),
                (I::Plan.key().0, plan),
                (
                    I::Outcome.key().0,
                    "Your answers point at the cable or port 23.",
                ),
            ],
            &[
                (S::Targets.key().0, id),
                (S::Question.key().0, "Link light on sw-02 port 23?"),
                (S::Note.key().0, "Light is off; cable 0412 is warm"),
            ],
        );
        assert_eq!(fathom_workspace::find_credential(&g), None);
    }

    /// A secret that merely has the shape of an id (`word:` plus 26 letters or digits) is not
    /// an id: it must parse and name a node the graph holds, or the scan reads it.
    #[test]
    fn an_id_shaped_secret_is_not_taken_for_an_id() {
        use fathom_ir::generated::ir_types::PlanStepField as S;
        // 26 alphanumerics, not a ULID (`U` and `I` are outside the alphabet).
        let shaped = "secret:AbCdEfGhIjKlMnOpQrStUvWxYz";
        assert_eq!(shaped.split_once(':').unwrap().1.len(), 26);
        let g = plan_graph(
            &[],
            &[(S::Targets.key().0, &format!("{FIX_DEVICE}\n{shaped}"))],
        );
        assert_eq!(fathom_workspace::find_credential(&g), Some(("PlanStep", 2)));
        // A real kind and a valid ULID, but no such node: still read, and a base64-ish ULID
        // trips the detector only if it looks like one, so use a clearly secret-shaped probe.
        let g = plan_graph(
            &[],
            &[(
                S::Edit.key().0,
                &format!("cut\t{shaped}\tenable secret 5 Abc12345"),
            )],
        );
        assert_eq!(fathom_workspace::find_credential(&g), Some(("PlanStep", 1)));
        let missing = "device:01ARZ3NDEKTSV4RRFFQ69G5FAX";
        let g = plan_graph(&[], &[(S::Targets.key().0, missing)]);
        assert!(
            fathom_workspace::find_credential(&g).is_some(),
            "an id that names no node is read as text, and 26 mixed characters read as a secret"
        );
    }

    /// A credential set and then replaced by clean text is in the field's history, and the
    /// history is stored: the door refuses it.
    #[test]
    fn a_replaced_credential_in_history_is_refused() {
        use fathom_graph::{
            Actor, BatchId, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
        };
        use fathom_id::Ulid;
        let prov = |n: u128| ProvenanceRecord {
            id: ProvenanceId(Ulid(n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(9_999))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "fixture").unwrap();
        let n = g.insert_node(NodeKind::Note, Ulid(2), prov(3)).unwrap();
        let key = fathom_ir::generated::ir_types::NoteField::Text.key();
        for (i, t) in [
            "set security ike policy p pre-shared-key ascii-text $9$Qz7Lx-VYgoJDm5T3",
            "all clear",
        ]
        .into_iter()
        .enumerate()
        {
            g.set_field(
                n.into(),
                key,
                fathom_ir::scalar::Text(t.to_owned()),
                prov(10 + i as u128),
            )
            .unwrap();
        }
        g.end_batch().unwrap();
        assert_eq!(fathom_workspace::find_credential(&g), Some(("Note", 1)));
    }

    /// A doc body naming things by id (#59): links and fact blocks to things in the design pass
    /// the door, a template passes, and a password beside them is still refused, with or without
    /// a `:`. The passwords are ones the commands take (Cisco IOS Security Command Reference,
    /// Release 12.2, `enable password`/`username`: 1 to 25 alphanumeric characters, looked up
    /// 2026-12-12) and a Cisco type 5 secret. The full set is in fathom-workspace's doc_text tests.
    #[test]
    fn doc_links_and_fact_blocks_pass_and_a_password_beside_them_does_not() {
        use fathom_graph::{
            Actor, BatchId, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
        };
        use fathom_id::Ulid;
        use fathom_ir::generated::ir_types::{DeviceField, DocField};
        let prov = |n: u128| ProvenanceRecord {
            id: ProvenanceId(Ulid(n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(9_999))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        let graph_with = |extra: &str| {
            let mut g = Graph::new();
            g.begin_batch(BatchId(Ulid(1)), "fixture").unwrap();
            let sw = g.insert_node(NodeKind::Device, Ulid(2), prov(3)).unwrap();
            g.set_field(
                sw.into(),
                DeviceField::Hostname.key(),
                fathom_ir::scalar::Identifier("core-sw1".to_owned()),
                prov(4),
            )
            .unwrap();
            let fw = g.insert_node(NodeKind::Device, Ulid(5), prov(6)).unwrap();
            let other = g.insert_node(NodeKind::Doc, Ulid(7), prov(8)).unwrap();
            let text = format!(
                "[[facts {sw}]]\n\n## What it does\n\
                 The trunk to [[{fw}]] is Et49; see [[{other}]].\n\n\
                 [[facts:ports {sw}]]\n{extra}"
            );
            let n = g.insert_node(NodeKind::Doc, Ulid(9), prov(10)).unwrap();
            g.set_field(
                n.into(),
                DocField::Body.key(),
                fathom_ir::scalar::Text(text),
                prov(11),
            )
            .unwrap();
            g.end_batch().unwrap();
            g
        };
        for passes in [
            "",
            "enable secret <yours>",
            "Rotate the admin password on core-sw1.",
        ] {
            assert_eq!(
                fathom_workspace::find_credential(&graph_with(passes)),
                None,
                "{passes}"
            );
        }
        for refused in [
            "admin password: Hunter2!",
            "enable password Hunter2!",
            "username admin secret Hunter2!",
            "snmp-server community Pub1icRW RW",
            "log in as admin with password Hunter2!",
            "enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0",
            "password [[x:7K3MQ9ZT2W8RVBN4]]",
        ] {
            assert_eq!(
                fathom_workspace::find_credential(&graph_with(refused)),
                Some(("Doc", 7)),
                "{refused}"
            );
        }
    }

    /// The "Why?" comment on a batch is stored with the change: a credential typed there is
    /// refused like one in a note.
    #[test]
    fn a_credential_in_a_batch_comment_is_refused() {
        use fathom_graph::{BatchId, Graph};
        use fathom_id::Ulid;
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "fixture").unwrap();
        g.set_batch_comment(fathom_ir::scalar::Text(
            "fine\nset security ike policy p pre-shared-key ascii-text $9$Qz7Lx-VYgoJDm5T3".into(),
        ))
        .unwrap();
        g.end_batch().unwrap();
        assert_eq!(
            fathom_workspace::find_credential(&g),
            Some(("Batch comment", 2))
        );
    }
}
