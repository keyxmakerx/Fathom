//! The Fathom server: accounts, organisations, membership and the scope
//! hierarchy (`repo`, `ids`), the key hierarchy and encrypted design storage
//! (`keyprovider`, `crypto`, `keys`, `designs`, `chain`), and everything listed
//! under "What is here" below.
//!
//! # The key boundary, which is no longer open
//!
//! `docs/OPEN-QUESTIONS.md` A1 -- where the master key lives -- was the reason
//! nothing key-protected could be stored. **ADR-0043 answered it**: 32 bytes
//! in a file on the Fathom server, with `command://` and `env://` behind the
//! same interface. `docs/PHASE-2-STORAGE-DESIGN.md` §12 settled every
//! primitive. So the hierarchy exists:
//!
//! ```text
//! master key (a file PostgreSQL cannot read)
//!   └─ wraps → tenant key (one per organisation)
//!        └─ wraps → design key (one per design, MANDATORY -- §12.3)
//!             └─ encrypts → the design payload, whole
//! ```
//!
//! **And the server can read all of it** (§2a). The client sends plaintext
//! over TLS; this process encrypts, seals and stores. Encryption protects the
//! database, the backups and the disk -- not the running process. Nothing
//! customer-facing may describe design data as unreadable by Fathom.
//!
//! `tests/no_key_protected_data.rs` changed shape with this: the gate is no
//! longer "no table holds key-protected data" but "every table that does says
//! which column holds it, and a marker written through the real write path
//! appears in no stored byte of any table".
//!
//! # What the order this crate arrived under was actually about
//!
//! Not the server. `49` §20: zero external dependencies is *"the project's
//! greatest current security advantage, and it is about to be spent. Spend it
//! deliberately."* The five layers that spend it are `scripts/gate-zero.sh`,
//! `deny.toml`, `cargo audit`, the reviewed lockfile diff (with
//! `scripts/lockfile-lookalikes.sh` doing its mechanical half) and
//! `scripts/crate-cooldown.sh`. All four gates found something real on the way
//! in; `deps/decisions/00-CLOSURE-SERVER.md` records what.
//!
//! # What is here
//!
//! Sessions and sign-in (`sessions`, `signed`), authority (`grants`), the HTTP
//! API (`api`, `design_api` and the routers beside them), live editing, the
//! encrypted design store (`designs`, `keys`) and the credential vault (`vault`).
//! `docs/STATE.md` says what each part does today.

#![forbid(unsafe_code)]

pub mod about;
pub mod access_log;
pub mod access_ship;
pub mod admin;
pub mod admin_console;
pub mod admin_exposure;
pub mod admin_health;
pub mod ai;
pub mod ai_api;
pub mod ai_change;
pub mod ai_ipam;
pub mod ai_ipam_ideas;
pub mod ai_order_notes;
pub mod ai_reading;
pub mod ai_value;
pub mod ai_work;
pub mod api;
pub mod audit;
pub mod authority;
pub mod backup;
pub mod backup_cli;
pub mod backup_status;
pub mod browser_label;
pub mod cable_views;
pub mod chain;
pub mod chains;
pub mod change_guards;
pub mod client;
pub mod client_address;
pub mod config;
pub mod corrections;
pub mod counts;
pub mod crypto;
pub mod db;
pub mod design_api;
pub mod design_payload;
pub mod designs;
pub mod device_read;
pub mod device_read_admin;
pub mod device_reading;
pub mod discovery;
pub mod doc_rules;
pub mod drawn_models;
pub mod engine;
pub mod engine_cli;
pub mod engine_pack;
pub mod engine_pins;
pub mod engines;
pub mod estate;
pub mod estate_wifi;
pub mod faceplate_templates;
pub mod field_defs;
pub mod firmware;
pub mod firmware_by_hand;
pub mod firmware_commands;
pub mod firmware_settings;
pub mod foreign_json;
pub mod grants;
pub mod heads;
pub mod health;
pub mod healthcheck;
pub mod ids;
pub mod image_clean;
pub mod invitations;
pub mod ipam;
pub mod jpeg_clean;
pub mod json_in;
pub mod keyprovider;
pub mod keys;
pub mod live;
pub mod log_ship;
pub mod mail;
pub mod mcp;
pub mod migrate;
pub mod oauth;
pub mod operators;
pub mod order_holds;
pub mod orders;
pub mod org_sealed;
pub mod org_tags;
pub mod outbound_tls;
pub mod passkeys;
pub mod picture_count;
pub mod plan_approval;
pub mod plan_stops;
pub mod purchase_access;
pub mod purchase_files;
pub mod purchase_grants;
pub mod purchase_placing;
pub mod purchase_slips;
pub mod purchase_units;
pub mod purchases;
pub mod repo;
pub mod rls;
pub mod roles;
pub(crate) mod sealed_list;
pub mod secret;
pub mod sessions;
pub mod shared_views;
pub mod signed;
pub mod system_account;
pub mod teaching;
pub mod teams;
pub mod termix;
pub mod trail_reading;
pub mod unsorted;
pub mod vault;
pub mod vault_breach;
pub mod vault_fathom;
pub mod vault_outside;
pub mod view_links;
pub mod webauthn;
pub mod wire;
pub mod work_clashes;
// ADR-0055 stream (a): the person's credential — a password, an app code, ten
// backup codes and the two ways back in. Added at the END of this list so the
// other two ADR-0055 streams' additions land beside it and the merge is
// mechanical.
pub mod credentials;
// ADR-0055 stream (c) -- console placement, the SMTP envelope and the two
// headers. At the end of the list rather than in alphabetical place so that
// three streams building ADR-0055 at once merge mechanically.
pub mod placement;

use std::sync::Arc;

use axum::extract::FromRef;
use axum::routing::get;
use axum::Router;

use crate::config::Config;
use crate::engine::EngineState;
use crate::health::HealthState;

/// The one startup line the server logs about its own configuration.
///
/// **It lives here rather than inline in `main` so that WO-11 §6 G6's test can
/// drive the real thing.** A test that re-types the log statement it is
/// checking proves that the copy is safe, which is not the claim anyone wants.
pub fn log_startup(config: &Config) {
    tracing::info!(
        database = %config.database_for_logging(),
        bind = %config.bind,
        "starting"
    );
}

/// Everything the router hands handlers via `State`.
///
/// Two independent pieces held together only because axum wants one state
/// type per router: `HealthState` reads the database and never the schema;
/// `EngineState` reads the schema and never the database. `FromRef` below is
/// what lets `health::handler` and `engine::kinds_handler` keep asking for
/// their own piece (`State<Arc<HealthState>>`, `State<Arc<EngineState>>`)
/// rather than this struct.
#[derive(Clone)]
pub struct AppState {
    pub health: Arc<HealthState>,
    pub engine: Arc<EngineState>,
}

impl FromRef<AppState> for Arc<HealthState> {
    fn from_ref(app: &AppState) -> Self {
        app.health.clone()
    }
}

impl FromRef<AppState> for Arc<EngineState> {
    fn from_ref(app: &AppState) -> Self {
        app.engine.clone()
    }
}

/// The router. `/health` (WO-11's), and `/schema/kinds` (this order's) —
/// still read-only, still nothing stored.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health::handler))
        .route("/schema/kinds", get(engine::kinds_handler))
        .with_state(state)
}

// ADR-0055 stream (c) ------------------------------------------------------

/// [`router`], plus the unauthenticated console-host flag.
///
/// `GET /placement/flag` is **outside `/admin`** on purpose (ADR-0055
/// decision 9): the answer a client needs on a host that is NOT the console
/// host is "no", and a route under `/admin` is answered 404 exactly there by
/// `admin_exposure`. It carries its own state, so it is appended here rather
/// than folded into [`AppState`] — a field on that struct is a conflict in
/// every file that constructs one, and three streams are building ADR-0055 at
/// once.
pub fn router_with_placement(state: AppState, exposure: admin_exposure::AdminExposure) -> Router {
    router(state).merge(placement::flag_router(exposure))
}
