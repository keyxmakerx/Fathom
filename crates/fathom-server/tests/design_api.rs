//! The drawing surface's HTTP endpoints, against a real PostgreSQL and
//! through the real router — `src/design_api.rs`.
//!
//! Follows `tests/sessions.rs`'s own conventions: a real signed HTTP request
//! over a real socket, `support::migrated_pool`, and `support::lock_the_site_chain`
//! held for the duration of every test that signs in, because sign-in appends
//! to the one site chain this shared test database has.
//!
//! **Every test here is written against a claim, and its name is the claim**
//! (CLAUDE.md rule 2):
//!
//! - the read-only caller's refusal is compared **byte for byte** against the
//!   refusal for a design that was never created, because the claim is that
//!   the two are indistinguishable, not merely that both are `403`;
//! - the account with no capability's list is compared against the empty
//!   array exactly, because the claim is that the design is *absent*, not
//!   present-but-marked-forbidden;
//! - the broken chain is broken with `support::tamper` against `chain_entries`
//!   directly, the way `tests/design_storage.rs` already does it, because the
//!   claim is about what a real tamper reports, not what a mock would.

mod support;

use std::net::SocketAddr;
use std::sync::Arc;

use deadpool_postgres::Pool;

use fathom_graph::{
    Actor, BatchId, Confidence, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::ir_types::{
    CaptureField, DocField, DocLinkField, EdgeKind, IssueField, IssueStepAnswer, IssueStepField,
    IssueStepTopic, NodeKind, NoteField,
};
use fathom_ir::scalar;
use fathom_server::api::{
    HEADER_COUNTER, HEADER_NONCE, HEADER_SESSION, HEADER_SIGNATURE, HEADER_TIMESTAMP, HEADER_TOKEN,
};
use fathom_server::audit;
use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
use fathom_server::chains;
use fathom_server::client_address::ClientAddress;
use fathom_server::crypto::Key32;
use fathom_server::design_api::{self, DesignApiState};
use fathom_server::designs;
use fathom_server::grants::{
    self, Authority, AuthorityError, EpochWatch, GenesisGrant, GrantRequest,
};
use fathom_server::keys::{self, KeyRing};
use fathom_server::repo::{self, AccountId, DesignId, OrganisationId, ScopeId, ScopeKind};
use fathom_server::sessions::{self, SessionStore, SignInLimits};

/// The one master key this test database is encrypted under (ADR-0043 §4:
/// one configured key id per database).
const MASTER: [u8; 32] = [21; 32];

/// **The site chain master, not a per-suite one** — see `tests/sessions.rs`'s
/// identical fixture for the reasoning: sign-in appends to the one site chain
/// this shared test database has, and every test here signs in.
fn ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::from_keys(
        Key32::from_bytes(MASTER),
        Key32::from_bytes(support::SITE_CHAIN_MASTER),
    ))
}

use fathom_server::crypto::now_unix;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn unique(prefix: &str) -> String {
    format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

// ---------------------------------------------------------------------------
// Fixtures — mirrors `tests/sessions.rs`'s
// ---------------------------------------------------------------------------

struct Person {
    account: AccountId,
    address: String,
    key: SoftwareKey,
}

struct Estate {
    organisation: OrganisationId,
    steward: Person,
}

async fn an_account(pool: &Pool, name: &str) -> Person {
    let address = unique(name);
    let account = repo::create_account(pool, &address, name)
        .await
        .expect("create account")
        .id;
    Person {
        account,
        address,
        key: SoftwareKey::random().expect("a keypair"),
    }
}

async fn bootstrap(pool: &Pool, ring: &KeyRing) -> Estate {
    bootstrap_stewards(pool, ring, 1).await.0
}

/// An organisation whose genesis names `n` Stewards of the whole organisation: the estate (the
/// first of them) and the others, each enrolled.
async fn bootstrap_stewards(pool: &Pool, ring: &KeyRing, n: usize) -> (Estate, Vec<Person>) {
    let root = SoftwareKey::random().expect("a root keypair");
    let salt = [0x5au8; 16];
    let organisation_id = authority::derive_organisation_id(&root.public_key(), &salt);
    let root_fpr = authority::key_fingerprint(&root.public_key());

    let mut stewards = Vec::new();
    for _ in 0..n {
        stewards.push(an_account(pool, "steward").await);
    }
    let now = now_unix();
    let requests: Vec<GenesisGrant> = stewards
        .iter()
        .map(|steward| {
            let subject_key_fpr = authority::key_fingerprint(&steward.key.public_key());
            let facts = GrantFacts {
                organisation: &organisation_id,
                root_pubkey_fpr: &root_fpr,
                scope: "",
                subject: &steward.account.to_string(),
                subject_key_fpr: &subject_key_fpr,
                capability: Capability::Steward,
                granter: None,
                granter_key_fpr: &root_fpr,
                effective_from_unix: now,
                expires_at_unix: now + 365 * 24 * 3600,
                sole_steward_appointment: false,
                auth_epoch: 1,
            };
            GenesisGrant {
                subject: steward.account,
                subject_key_fpr,
                capability: Capability::Steward,
                effective_from_unix: now,
                expires_at_unix: now + 365 * 24 * 3600,
                signature: root.sign(&authority::grant_bytes(&facts)),
            }
        })
        .collect();
    let steward = stewards.remove(0);

    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let genesis = grants::bootstrap_organisation(
        &tx,
        ring,
        steward.account,
        &unique("Org"),
        &root.public_key(),
        &salt,
        &requests,
    )
    .await
    .expect("genesis");
    tx.commit().await.expect("commit");

    enrol(pool, ring, genesis.organisation, &steward).await;
    for other in &stewards {
        repo::add_member(
            pool,
            genesis.organisation,
            steward.account,
            other.account,
            repo::Role::Member,
        )
        .await
        .expect("membership");
        enrol(pool, ring, genesis.organisation, other).await;
    }

    (
        Estate {
            organisation: genesis.organisation,
            steward,
        },
        stewards,
    )
}

async fn enrol(pool: &Pool, ring: &KeyRing, organisation: OrganisationId, person: &Person) {
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, organisation, person.account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    grants::enrol_software_key(&tx, &auth, &person.key.public_key())
        .await
        .expect("enrol");
    tx.commit().await.expect("commit");
}

/// A member of the organisation with a key enrolled and, optionally, an
/// organisation-wide grant signed by the genesis steward.
async fn a_member_with(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    capability: Option<Capability>,
) -> Person {
    let person = an_account(pool, name).await;
    repo::add_member(
        pool,
        estate.organisation,
        estate.steward.account,
        person.account,
        repo::Role::Member,
    )
    .await
    .expect("membership");
    enrol(pool, ring, estate.organisation, &person).await;

    if let Some(capability) = capability {
        let mut client = pool.get().await.expect("connection");
        let tx = client.transaction().await.expect("begin");
        let ctx = repo::open_tenant_context(&tx, estate.organisation, estate.steward.account)
            .await
            .expect("tenant context");
        let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
        let watch = EpochWatch::new();
        let auth = Authority {
            ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let proposal = grants::propose_grant(
            &tx,
            &auth,
            &GrantRequest {
                scope: None,
                subject: person.account,
                capability,
                expires_at_unix: now_unix() + 30 * 24 * 3600,
            },
        )
        .await
        .expect("proposed");
        let signature = estate.steward.key.sign(&proposal.bytes);
        grants::sign_grant(&tx, &auth, &proposal, &signature)
            .await
            .expect("signed");
        tx.commit().await.expect("commit");
    }
    person
}

/// Like [`a_member_with`], but the grant (when `capability` is `Some`) is
/// scoped to `scope` rather than the whole organisation (`scope: None`) —
/// what test 2 for `GET /organisations/{organisation}/scopes` needs: a
/// capability that covers one subtree and nothing above or beside it.
async fn a_member_with_scope(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    scope: ScopeId,
    capability: Capability,
) -> Person {
    let person = an_account(pool, name).await;
    repo::add_member(
        pool,
        estate.organisation,
        estate.steward.account,
        person.account,
        repo::Role::Member,
    )
    .await
    .expect("membership");
    enrol(pool, ring, estate.organisation, &person).await;

    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, estate.steward.account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let proposal = grants::propose_grant(
        &tx,
        &auth,
        &GrantRequest {
            scope: Some(scope),
            subject: person.account,
            capability,
            expires_at_unix: now_unix() + 30 * 24 * 3600,
        },
    )
    .await
    .expect("proposed");
    let signature = estate.steward.key.sign(&proposal.bytes);
    grants::sign_grant(&tx, &auth, &proposal, &signature)
        .await
        .expect("signed");
    tx.commit().await.expect("commit");
    person
}

/// A Steward of `scope` alone, usable at once: proposed by the estate's Steward and seconded
/// by `second`, a second root Steward (see [`bootstrap_stewards`]), so §3.5's quorum is met.
async fn a_seconded_scope_steward(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    second: &Person,
    name: &str,
    scope: ScopeId,
) -> Person {
    let person = an_account(pool, name).await;
    repo::add_member(
        pool,
        estate.organisation,
        estate.steward.account,
        person.account,
        repo::Role::Member,
    )
    .await
    .expect("membership");
    enrol(pool, ring, estate.organisation, &person).await;

    let watch = EpochWatch::new();
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, estate.steward.account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let proposal = grants::propose_grant(
        &tx,
        &auth,
        &GrantRequest {
            scope: Some(scope),
            subject: person.account,
            capability: Capability::Steward,
            expires_at_unix: now_unix() + 30 * 24 * 3600,
        },
    )
    .await
    .expect("proposed");
    let signature = estate.steward.key.sign(&proposal.bytes);
    let grant_id = grants::sign_grant(&tx, &auth, &proposal, &signature)
        .await
        .expect("signed");
    tx.commit().await.expect("commit");

    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, second.account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let seconding = second.key.sign(&authority::second_bytes(
        &proposal.bytes,
        &proposal.granter_key_fpr,
    ));
    grants::second_grant(&tx, &auth, &grant_id, &seconding)
        .await
        .expect("seconded");
    tx.commit().await.expect("commit");
    person
}

async fn store(pool: &Pool, ring: Arc<KeyRing>) -> SessionStore {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    // Every test here signs in over a real socket from the loopback address,
    // so every one of them shares §13 item 7's source bucket -- unlike
    // `tests/sessions.rs`'s own rate-limit tests, none of these is ABOUT that
    // cap, and `SignInLimits::defaults`'s 30-per-source window is easily
    // crossed by this file's own test count on a second run within the same
    // fifteen minutes. Generous, fixed limits here so this suite tests what
    // its names say and `tests/sessions.rs` keeps sole ownership of the cap
    // itself.
    let limits = SignInLimits {
        window: std::time::Duration::from_secs(900),
        max_per_account: 10_000,
        max_per_source: 10_000,
    };
    SessionStore::new(pool.clone(), ring, deployment, limits)
}

/// A scope (a root network) and one design hung off it, created by the
/// estate's steward — plain repository calls, exactly as `create_design`'s
/// own doc says a caller reaches it: no HTTP surface builds a design yet, and
/// the original brief does not ask for one.
async fn a_scope_and_design(pool: &Pool, estate: &Estate) -> (ScopeId, DesignId) {
    let scope = repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("create scope");
    let design =
        designs::create_design(pool, estate.organisation, estate.steward.account, scope.id)
            .await
            .expect("create design");
    (scope.id, design)
}

/// A three-level tree the scopes tests share: one network, two buildings
/// under it, and one rack under the first building. `(network, building_a,
/// building_b, rack_under_a)`.
async fn a_scope_tree(pool: &Pool, estate: &Estate) -> (ScopeId, ScopeId, ScopeId, ScopeId) {
    let network = repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("create network")
    .id;
    let building_a = repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        Some(network),
        ScopeKind::Building,
        &unique("building-a"),
    )
    .await
    .expect("create building a")
    .id;
    let building_b = repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        Some(network),
        ScopeKind::Building,
        &unique("building-b"),
    )
    .await
    .expect("create building b")
    .id;
    let rack_under_a = repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        Some(building_a),
        ScopeKind::Rack,
        &unique("rack-a"),
    )
    .await
    .expect("create rack under a")
    .id;
    (network, building_a, building_b, rack_under_a)
}

/// The header `app` trusts for the source bucket, so this file's own tests
/// can each carry a source of their own (see `a_source_of_its_own`) rather
/// than sharing one real loopback address with every other test binary that
/// runs against this database in the same fifteen-minute window — which is
/// exactly what `tests/sessions.rs`'s own fixture comment warns tripped it
/// on 2026-09-13.
const TEST_SOURCE_HEADER: &str = "x-fathom-test-source";

/// A source address this call and no other test will ever use — mirrors
/// `tests/sessions.rs`'s helper of the same purpose.
fn a_source_of_its_own() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "203.0.113.9-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The real router: `api::router` for sign-in and nonces, merged with
/// `design_api::router` for everything this task built — exactly the shape
/// `src/main.rs` is meant to assemble, and the reason `call`'s `/session/...`
/// steps have anywhere to land. Building only `design_api::router` on its own
/// answers every one of those with a `404`, since this module deliberately
/// has no session-establishment routes of its own (module doc).
async fn app(
    pool: &Pool,
    ring: Arc<KeyRing>,
    catalogue: Vec<fathom_corpus::catalogue::Model>,
) -> axum::Router {
    app_with_reader(pool, ring, catalogue, None).await
}

async fn app_with_reader(
    pool: &Pool,
    ring: Arc<KeyRing>,
    catalogue: Vec<fathom_corpus::catalogue::Model>,
    device_reader: Option<Arc<dyn fathom_server::device_read::Transport>>,
) -> axum::Router {
    app_with_all(pool, ring, catalogue, device_reader, None).await
}

async fn app_with_engines(
    pool: &Pool,
    ring: Arc<KeyRing>,
    catalogue: Vec<fathom_corpus::catalogue::Model>,
    engines: Option<Arc<fathom_server::engines::EngineContext>>,
) -> axum::Router {
    app_with_all(pool, ring, catalogue, None, engines).await
}

async fn app_with_all(
    pool: &Pool,
    ring: Arc<KeyRing>,
    catalogue: Vec<fathom_corpus::catalogue::Model>,
    device_reader: Option<Arc<dyn fathom_server::device_read::Transport>>,
    engines: Option<Arc<fathom_server::engines::EngineContext>>,
) -> axum::Router {
    app_built(
        pool,
        ring,
        catalogue,
        device_reader,
        engines,
        fathom_server::picture_count::Budget::STANDARD,
    )
    .await
}

/// [`app_with_all`] with the stored-picture count's per-request budget named.
async fn app_built(
    pool: &Pool,
    ring: Arc<KeyRing>,
    catalogue: Vec<fathom_corpus::catalogue::Model>,
    device_reader: Option<Arc<dyn fathom_server::device_read::Transport>>,
    engines: Option<Arc<fathom_server::engines::EngineContext>>,
    picture_count_budget: fathom_server::picture_count::Budget,
) -> axum::Router {
    let sessions = Arc::new(store(pool, Arc::clone(&ring)).await);
    let watch = Arc::new(EpochWatch::new());

    let api_state = fathom_server::api::ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::clone(&watch),
        ring: Arc::clone(&ring),
        client_address: ClientAddress::header(TEST_SOURCE_HEADER),
    };
    // ADR-0063: the stream hub, and the one connection that listens for commits
    // and authority changes.
    let live = fathom_server::live::Live::new(1, 64 * 1024 * 1024);
    let app_url = support::test_database_url();
    let app_config = fathom_server::config::Config::from_lookup(|k| {
        (k == "DATABASE_URL").then(|| app_url.clone())
    })
    .expect("a DATABASE_URL-only config must always parse");
    live.listen(fathom_server::db::listener_config(&app_config).expect("a listener config"));
    let design_state = DesignApiState {
        sessions,
        watch,
        ring,
        fathom_key: Some(Arc::new(fathom_server::vault_fathom::FathomKey::from_key(
            fathom_server::crypto::Key32::from_bytes([77; 32]),
        ))),
        outside: Arc::new(fathom_server::vault_outside::Outside::refusing()),
        catalogue: Arc::new(catalogue),
        explainers: Arc::new(
            design_api::load_explainers(&repo_root()).expect("load the real corpus explainers"),
        ),
        // The sign-in routes' test header, so a test that is ABOUT a per-address budget
        // (`one_address_guessing_view_link_tokens_…`) names its own address; a request without
        // it is the peer, as before.
        client_address: ClientAddress::header(TEST_SOURCE_HEADER),
        live,
        invitation_limits: fathom_server::invitations::Limits::STANDARD,
        picture_count_budget,
        ai_connector: None,
        termix: Some(
            fathom_server::termix::Termix::parse("https://termix.example.lan").expect("an origin"),
        ),
        device_reader,
        engines,
        log_ship: Default::default(),
    };
    fathom_server::api::router(api_state).merge(design_api::router(design_state))
}

/// A `DesignId` this database will never have created a row for — built from
/// the same generator `designs.rs` mints real ones from
/// (`fathom_server::ids::new_ulid`), so it is shaped exactly like a real id
/// and not distinguishable from one by its syntax alone.
fn a_design_id_nothing_was_ever_created_under() -> DesignId {
    DesignId(fathom_server::ids::new_ulid())
}

/// A real `fathom-plain 1` document (ADR-0049 #2: `save_design_handler` now
/// reads every payload back with `fathom_workspace::read_plain` before
/// storing it, so a save test's body has to be one of these rather than
/// arbitrary bytes). `seed` only keeps the ULIDs distinct across the tests
/// that call this more than once; the content otherwise carries nothing
/// these tests read back.
fn a_plain_face_payload(seed: u128) -> Vec<u8> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "design_api test fixture")
        .expect("open batch");
    g.insert_node(
        NodeKind::Device,
        Ulid(seed * 10 + 1),
        ProvenanceRecord {
            id: ProvenanceId(Ulid(seed * 10 + 2)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
            confidence: Confidence::Asserted,
            supersedes: None,
        },
    )
    .expect("bare device");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// ADR-0049 #4's wire number for the schema version currently declared on
/// line 3 of every payload [`a_plain_face_payload`] writes -- `"0.34"` at time
/// of writing, whose minor component this is. Kept as its own named constant
/// rather than a bare `14` at each call site so a future schema bump has one
/// place to change.
const CURRENT_SCHEMA_WIRE_VERSION: u32 = 58;

fn save_body(schema_version: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = schema_version.to_le_bytes().to_vec();
    out.extend_from_slice(payload);
    out
}

// ---------------------------------------------------------------------------
// Speaking HTTP by hand — `tests/sessions.rs`'s own pattern; there is no HTTP
// client crate in this closure.
// ---------------------------------------------------------------------------

async fn serve(router: axum::Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral loopback port");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    addr
}

async fn post_bytes(
    addr: SocketAddr,
    path: &str,
    body: &[u8],
    headers: &[(&str, String)],
) -> (String, Vec<u8>) {
    raw_request(addr, "POST", path, headers, body).await
}

async fn raw_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> (String, Vec<u8>) {
    let (status, _head, body) = raw_request_full(addr, method, path, headers, body).await;
    (status, body)
}

async fn raw_request_full(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> (String, String, Vec<u8>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to the test router");
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.expect("write head");
    stream.write_all(body).await.expect("write body");

    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("read response");
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a response has a blank line");
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let resp_body = buf[split + 4..].to_vec();
    let status = head
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    (status, head, resp_body)
}

fn lp(out: &mut Vec<u8>, field: &[u8]) {
    out.extend_from_slice(&(field.len() as u32).to_le_bytes());
    out.extend_from_slice(field);
}

fn read_lp(bytes: &[u8]) -> (&[u8], &[u8]) {
    let len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    (&bytes[4..4 + len], &bytes[4 + len..])
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// Sign in as a browser would, take a request nonce, sign one request over
/// the real HTTP surface, and return its status and raw body.
async fn call(
    addr: SocketAddr,
    person: &Person,
    method: &str,
    path: &str,
    body: &[u8],
) -> (String, Vec<u8>) {
    let (status, _head, body) = call_full(addr, person, method, path, body).await;
    (status, body)
}

/// [`call`] with the response HEAD kept, for the claims that are about a
/// header rather than a body.
async fn call_full(
    addr: SocketAddr,
    person: &Person,
    method: &str,
    path: &str,
    body: &[u8],
) -> (String, String, Vec<u8>) {
    let headers = sign_request(addr, person, method, path, body).await;
    raw_request_full(addr, method, path, &headers, body).await
}

/// Sign in, take a nonce and sign one request: the headers that carry it.
async fn sign_request(
    addr: SocketAddr,
    person: &Person,
    method: &str,
    path: &str,
    body: &[u8],
) -> Vec<(&'static str, String)> {
    let session = sign_in_session(addr, person).await;
    sign_with(addr, &session, method, path, body, 1).await
}

/// A signed-in session whose requests the caller signs one by one.
struct LiveSession {
    id: String,
    token: Vec<u8>,
    key: SoftwareKey,
}

async fn sign_in_session(addr: SocketAddr, person: &Person) -> LiveSession {
    let session_key = SoftwareKey::random().unwrap();
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();

    let mut chal = Vec::new();
    lp(&mut chal, b"steward");
    lp(&mut chal, person.address.as_bytes());
    lp(&mut chal, &pubkey);
    let (status, answer) = post_bytes(
        addr,
        "/session/challenge",
        &chal,
        &[(TEST_SOURCE_HEADER, source.clone())],
    )
    .await;
    assert_eq!(status, "200", "challenge");
    let (nonce, rest) = read_lp(&answer);
    let (deployment, _) = read_lp(rest);
    let deployment = String::from_utf8(deployment.to_vec()).unwrap();
    let nonce: [u8; 32] = nonce.try_into().unwrap();

    let digest = sessions::session_challenge(&pubkey, &nonce, &deployment);
    let mut signin = Vec::new();
    lp(&mut signin, b"steward");
    lp(&mut signin, &pubkey);
    lp(&mut signin, &nonce);
    lp(&mut signin, &person.key.sign(&digest));

    // ADR-0055 decision 10 widened `POST /session` from four length-prefixed
    // fields to six, ADR-0057 decision 2 to eight, and decision 6 to nine: a
    // credential, an app code, the operator plane's account-session
    // endorsement and its grace token, all empty on the key-only steward
    // branch this test drives. `read_fields` still refuses an inexact count,
    // so the five empty fields are not optional.
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    let (status, answer) =
        post_bytes(addr, "/session", &signin, &[(TEST_SOURCE_HEADER, source)]).await;
    assert_eq!(status, "200", "sign-in");
    let (session_id, rest) = read_lp(&answer);
    let (token, _) = read_lp(rest);
    let session_id = String::from_utf8(session_id.to_vec()).unwrap();
    LiveSession {
        id: session_id,
        token: token.to_vec(),
        key: session_key,
    }
}

/// One signed request on `session`: a fresh nonce, then the signature.
async fn sign_with(
    addr: SocketAddr,
    session: &LiveSession,
    method: &str,
    path: &str,
    body: &[u8],
    counter: i64,
) -> Vec<(&'static str, String)> {
    let session_id = session.id.clone();
    let (status, answer) = post_bytes(
        addr,
        "/session/nonce",
        b"",
        &[
            (HEADER_SESSION, session_id.clone()),
            (HEADER_TOKEN, hex(&session.token)),
        ],
    )
    .await;
    assert_eq!(status, "200", "nonce");
    let (nonce, _) = read_lp(&answer);
    let nonce: [u8; 32] = nonce.try_into().unwrap();

    let unix_ms = now_ms();
    let message = sessions::request_bytes(
        &session_id,
        method,
        path,
        &sessions::body_digest(body),
        &nonce,
        unix_ms,
        counter,
    );
    let signature = session.key.sign(&message);
    vec![
        (HEADER_SESSION, session_id),
        (HEADER_NONCE, hex(nonce)),
        (HEADER_TIMESTAMP, unix_ms.to_string()),
        (HEADER_COUNTER, counter.to_string()),
        (HEADER_SIGNATURE, hex(signature)),
    ]
}

/// [`call`], but with the last byte of the signature flipped after it is
/// computed — a real session, a real nonce, and a signature that does not
/// verify. Otherwise identical, on purpose: the only thing this must prove
/// differently from an unsigned request is that a *wrong* signature is
/// refused too, not only a missing one.
async fn call_badly_signed(
    addr: SocketAddr,
    person: &Person,
    method: &str,
    path: &str,
    body: &[u8],
) -> (String, Vec<u8>) {
    let session_key = SoftwareKey::random().unwrap();
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();

    let mut chal = Vec::new();
    lp(&mut chal, b"steward");
    lp(&mut chal, person.address.as_bytes());
    lp(&mut chal, &pubkey);
    let (status, answer) = post_bytes(
        addr,
        "/session/challenge",
        &chal,
        &[(TEST_SOURCE_HEADER, source.clone())],
    )
    .await;
    assert_eq!(status, "200", "challenge");
    let (nonce, rest) = read_lp(&answer);
    let (deployment, _) = read_lp(rest);
    let deployment = String::from_utf8(deployment.to_vec()).unwrap();
    let nonce: [u8; 32] = nonce.try_into().unwrap();

    let digest = sessions::session_challenge(&pubkey, &nonce, &deployment);
    let mut signin = Vec::new();
    lp(&mut signin, b"steward");
    lp(&mut signin, &pubkey);
    lp(&mut signin, &nonce);
    lp(&mut signin, &person.key.sign(&digest));

    // ADR-0055 decision 10 widened `POST /session` from four length-prefixed
    // fields to six, ADR-0057 decision 2 to eight, and decision 6 to nine: a
    // credential, an app code, the operator plane's account-session
    // endorsement and its grace token, all empty on the key-only steward
    // branch this test drives. `read_fields` still refuses an inexact count,
    // so the five empty fields are not optional.
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    lp(&mut signin, b"");
    let (status, answer) =
        post_bytes(addr, "/session", &signin, &[(TEST_SOURCE_HEADER, source)]).await;
    assert_eq!(status, "200", "sign-in");
    let (session_id, rest) = read_lp(&answer);
    let (token, _) = read_lp(rest);
    let session_id = String::from_utf8(session_id.to_vec()).unwrap();

    let (status, answer) = post_bytes(
        addr,
        "/session/nonce",
        b"",
        &[
            (HEADER_SESSION, session_id.clone()),
            (HEADER_TOKEN, hex(token)),
        ],
    )
    .await;
    assert_eq!(status, "200", "nonce");
    let (nonce, _) = read_lp(&answer);
    let nonce: [u8; 32] = nonce.try_into().unwrap();

    let unix_ms = now_ms();
    let counter = 1i64;
    let message = sessions::request_bytes(
        &session_id,
        method,
        path,
        &sessions::body_digest(body),
        &nonce,
        unix_ms,
        counter,
    );
    let mut signature = session_key.sign(&message);
    signature[63] ^= 0xff;
    raw_request(
        addr,
        method,
        path,
        &[
            (HEADER_SESSION, session_id),
            (HEADER_NONCE, hex(nonce)),
            (HEADER_TIMESTAMP, unix_ms.to_string()),
            (HEADER_COUNTER, counter.to_string()),
            (HEADER_SIGNATURE, hex(signature)),
        ],
        body,
    )
    .await
}

// ---------------------------------------------------------------------------
// Save: a `read`-only caller is refused, and the refusal does not leak
// whether the design exists
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_read_only_caller_is_refused_a_save_and_the_refusal_does_not_leak_whether_the_design_exists(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    // A real `fathom-plain` payload (ADR-0049 #2 now refuses anything else
    // before the capability check below is even reached), so this test
    // still proves what its name says: the capability check, not the
    // payload's own shape.
    let body = save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_plain_face_payload(1));

    let real_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (real_status, real_body) = call(addr, &reader, "POST", &real_path, &body).await;

    let fake = a_design_id_nothing_was_ever_created_under();
    let fake_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, fake
    );
    let (fake_status, fake_body) = call(addr, &reader, "POST", &fake_path, &body).await;

    assert_eq!(
        real_status, "403",
        "a read-only caller must be refused a save: {real_body:?}"
    );
    assert_eq!(
        real_status, fake_status,
        "a real design the caller cannot draw on and a design that never existed must answer \
         identically"
    );
    assert_eq!(
        real_body, fake_body,
        "the refusal body must not differ either, or the two are distinguishable after all"
    );

    // The positive control: nothing was written even for the real design.
    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await;
    assert!(
        matches!(latest, Err(designs::DesignError::NoSuchVersion)),
        "the reader's refused save must not have written a version: {latest:?}"
    );
}

// ---------------------------------------------------------------------------
// List: no capability, no entry — absent, not forbidden
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_caller_with_no_capability_gets_a_list_that_omits_the_design_entirely() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let path = format!("/organisations/{}/designs", estate.organisation);

    let (status, body) = call(addr, &outsider, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        body,
        b"[]\n",
        "a member with no grant must see an empty list, not a design marked forbidden: {}",
        String::from_utf8_lossy(&body)
    );

    // The positive control: the steward, who holds the genesis grant, does
    // see it — proving the empty answer above is about capability and not a
    // broken list.
    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains(&design.to_string()),
        "the steward must see the design it created: {text}"
    );
    assert!(text.contains("\"capability\":\"steward\""), "{text}");
}

// ---------------------------------------------------------------------------
// Cross-tenant: an account in one organisation cannot open another's design
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_account_in_one_organisation_cannot_open_anothers_design() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();

    let estate_a = bootstrap(&pool, &ring).await;
    let (_scope, design_a) = a_scope_and_design(&pool, &estate_a).await;
    designs::write_version(
        &pool,
        &ring,
        estate_a.organisation,
        estate_a.steward.account,
        design_a,
        b"organisation A's own estate",
        1,
    )
    .await
    .expect("A can write its own design");

    let estate_b = bootstrap(&pool, &ring).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let path = format!(
        "/organisations/{}/designs/{}",
        estate_a.organisation, design_a
    );
    let (status, body) = call(addr, &estate_b.steward, "GET", &path, b"").await;
    assert_eq!(
        status,
        "403",
        "B holds no membership in A's organisation at all: {}",
        String::from_utf8_lossy(&body)
    );

    // The positive control: A's own steward can open it.
    let (status, body) = call(addr, &estate_a.steward, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(body, b"organisation A's own estate");
}

// ---------------------------------------------------------------------------
// Save and open, round trip; history; verify (verified, then broken)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_drawer_saves_a_version_and_the_steward_opens_the_same_bytes_back() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    // A real `fathom-plain` payload -- ADR-0049 #2, exactly as the read-only
    // caller test above notes.
    let payload = a_plain_face_payload(2);
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(body, b"1\n", "the first version this design has ever had");

    let open_path = format!("/organisations/{}/designs/{}", estate.organisation, design);
    let (status, body) = call(addr, &estate.steward, "GET", &open_path, b"").await;
    assert_eq!(status, "200");
    assert_eq!(
        body, payload,
        "the steward must read back exactly what the drawer saved"
    );

    // History names the write.
    let history_path = format!(
        "/organisations/{}/designs/{}/history",
        estate.organisation, design
    );
    let (status, body) = call(addr, &estate.steward, "GET", &history_path, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"entry_type\":\"create\""), "{text}");
    assert!(text.contains("\"design_version\":1"), "{text}");
    // The History panel names who and when: the saving account and the clock time.
    assert!(text.contains("\"at_unix\":"), "{text}");
    assert!(
        text.contains(&format!("\"actor\":\"{}\"", drawer.account)),
        "{text}"
    );
}

/// A past version opens by number for anyone with Read, still reads back its own bytes
/// after later saves, and is refused to someone with no grant.
#[tokio::test]
async fn a_past_version_opens_by_number_and_needs_read() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let first = a_plain_face_payload(2);
    let second = a_plain_face_payload(3);
    for (base, payload) in [(0, &first), (1, &second)] {
        let path = format!(
            "/organisations/{}/designs/{}/versions?base={base}",
            estate.organisation, design
        );
        let (status, body) = call(
            addr,
            &drawer,
            "POST",
            &path,
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, payload),
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    }

    let v1 = format!(
        "/organisations/{}/designs/{}?version=1",
        estate.organisation, design
    );
    let (status, body) = call(addr, &estate.steward, "GET", &v1, b"").await;
    assert_eq!(status, "200");
    assert_eq!(
        body, first,
        "version 1 keeps its own bytes after version 2 landed"
    );

    let (status, _) = call(addr, &outsider, "GET", &v1, b"").await;
    assert_ne!(status, "200", "a past version is not readable without Read");

    // Restoring is an ordinary save of the old bytes: a third entry, the first two kept.
    let path = format!(
        "/organisations/{}/designs/{}/versions?base=2",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &first),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let history = format!(
        "/organisations/{}/designs/{}/history",
        estate.organisation, design
    );
    let (_, body) = call(addr, &estate.steward, "GET", &history, b"").await;
    let text = String::from_utf8_lossy(&body);
    for v in 1..=3 {
        assert!(
            text.contains(&format!("\"design_version\":{v}")),
            "version {v} stays listed: {text}"
        );
    }
    // #140: each saved version names its last batch, so History reads a save off the open design.
    let tail = |seed: u128| format!("\"batch_tail\":\"{}\"", Ulid(seed * 10).encode());
    assert_eq!(
        text.matches(&tail(2)).count(),
        2,
        "versions 1 and 3 end with the first payload's batch: {text}"
    );
    assert_eq!(
        text.matches(&tail(3)).count(),
        1,
        "version 2 ends with its own: {text}"
    );
    let (_, body) = call(addr, &estate.steward, "GET", &v1, b"").await;
    assert_eq!(body, first);

    // A page at a time, newest first (r53): the newest two, then the one before them.
    let page = |q: &str| format!("{history}?{q}");
    let versions = |body: &[u8]| -> Vec<i64> {
        let parsed = fathom_canon::Json::parse_canonical(body).expect("canonical");
        let fathom_canon::Json::Arr(entries) = parsed else {
            panic!("an array")
        };
        entries
            .iter()
            .map(|e| match e {
                fathom_canon::Json::Obj(m) => match m.get("design_version") {
                    Some(fathom_canon::Json::Int(v)) => *v,
                    _ => panic!("a version"),
                },
                _ => panic!("an object"),
            })
            .collect()
    };
    let seq_of = |body: &[u8]| -> i64 {
        let text = String::from_utf8_lossy(body).into_owned();
        let at = text.find("\"seq\":").expect("a seq") + 6;
        text[at..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let (status, newest) = call(addr, &estate.steward, "GET", &page("newest=2"), b"").await;
    assert_eq!(status, "200");
    assert_eq!(
        versions(&newest),
        vec![2, 3],
        "oldest first, as the whole list is"
    );
    let before = seq_of(&newest);
    let (status, older) = call(
        addr,
        &estate.steward,
        "GET",
        &page(&format!("newest=2&before={before}")),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert_eq!(versions(&older), vec![1]);
    for bad in ["newest=0", "newest=501", "before=3", "newest=x"] {
        let (status, _) = call(addr, &estate.steward, "GET", &page(bad), b"").await;
        assert_eq!(status, "400", "{bad}");
    }
    let (status, _) = call(addr, &outsider, "GET", &page("newest=2"), b"").await;
    assert_ne!(status, "200", "a page is not readable without Read");
}

// ---------------------------------------------------------------------------
// ADR-0049 #2 and #4: the server reads every design payload back before
// storing it, and the wire prefix must agree with the payload's own line 3
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_payload_written_by_write_plain_saves_and_opens_back_byte_for_byte() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let payload = a_plain_face_payload(3);
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
    )
    .await;
    assert_eq!(
        status,
        "200",
        "a payload write_plain wrote must be accepted: {}",
        String::from_utf8_lossy(&body)
    );

    let open_path = format!("/organisations/{}/designs/{}", estate.organisation, design);
    let (status, body) = call(addr, &drawer, "GET", &open_path, b"").await;
    assert_eq!(status, "200");
    assert_eq!(
        body, payload,
        "the bytes read back must equal the bytes write_plain produced, byte for byte"
    );
}

/// **Opening a design says `Cache-Control: no-store`.**
///
/// The read route builds its response by hand, for the two version headers it
/// carries, and until the 2026-09-22 review that meant it carried no
/// `Cache-Control` at all. A design is one organisation's estate of record read
/// under one person's grant: a proxy holding those bytes may offer them to the
/// next caller through it, who may hold no grant on that scope at all.
#[tokio::test]
async fn opening_a_design_says_no_store() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let payload = a_plain_face_payload(1);
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let open_path = format!("/organisations/{}/designs/{}", estate.organisation, design);
    let (status, head, _) = call_full(addr, &drawer, "GET", &open_path, b"").await;
    assert_eq!(status, "200", "the design opens: {head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("cache-control: no-store"),
        "a design came back without `cache-control: no-store`, so a cache between the browser \
         and this server may keep one organisation's estate and offer it to the next \
         caller:\n{head}"
    );
}

/// Line 2 of a `fathom-plain` payload is [`fathom_workspace::PLAIN_WARNING`],
/// byte for byte -- flipping the case of its first letter edits it away
/// without moving any other offset in the file.
fn corrupt_warning_line(payload: &[u8]) -> Vec<u8> {
    let mut out = payload.to_vec();
    let first_nl = out
        .iter()
        .position(|&b| b == b'\n')
        .expect("line 1 ends in a newline");
    let warning_start = first_nl + 1;
    assert_eq!(
        out[warning_start], b'T',
        "line 2 must start with the T of THIS -- fathom_workspace::PLAIN_WARNING"
    );
    out[warning_start] = b't';
    out
}

#[tokio::test]
async fn a_payload_whose_warning_line_is_edited_is_refused_with_the_named_error() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let corrupted = corrupt_warning_line(&a_plain_face_payload(4));
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &corrupted),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(
        status, "422",
        "an edited warning line must be refused, never stored: {text}"
    );
    assert!(
        text.contains("MissingPlaintextBanner"),
        "the refusal must name the plain-face error rather than a generic failure: {text}"
    );

    // Positive control: nothing was written.
    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await;
    assert!(
        matches!(latest, Err(designs::DesignError::NoSuchVersion)),
        "the refused save must not have written a version: {latest:?}"
    );
}

#[tokio::test]
async fn a_payload_whose_prefix_disagrees_with_line_3_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let payload = a_plain_face_payload(5);
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        // The payload's own line 3 declares CURRENT_SCHEMA_WIRE_VERSION; the
        // wire prefix disagrees on purpose.
        &save_body(CURRENT_SCHEMA_WIRE_VERSION + 1, &payload),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(
        status, "422",
        "a prefix that disagrees with line 3 must be refused, never stored: {text}"
    );
    assert!(
        text.contains("schema version"),
        "the refusal must name the disagreement rather than a generic failure: {text}"
    );

    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await;
    assert!(
        matches!(latest, Err(designs::DesignError::NoSuchVersion)),
        "the refused save must not have written a version: {latest:?}"
    );
}

// ---------------------------------------------------------------------------
// ADR-0054 #1: a save names the version it was based on
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_save_with_no_base_at_all_is_refused_with_400() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let versions_path = format!(
        "/organisations/{}/designs/{}/versions",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_plain_face_payload(6)),
    )
    .await;
    assert_eq!(
        status,
        "400",
        "a save with no base at all must be refused, never treated as no precondition: {}",
        String::from_utf8_lossy(&body)
    );

    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await;
    assert!(
        matches!(latest, Err(designs::DesignError::NoSuchVersion)),
        "the refused save must not have written a version: {latest:?}"
    );
}

#[tokio::test]
async fn a_save_with_a_non_integer_base_is_refused_with_400() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=not-a-number",
        estate.organisation, design
    );
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_plain_face_payload(7)),
    )
    .await;
    assert_eq!(status, "400");
}

/// The ADR's own two-session proof, all four of its clauses: A opens at
/// version 0 and saves; B, still holding base 0, is refused with a `409`
/// naming version 1 and sees A's own bytes on a fresh open, and the history
/// has exactly one entry; B reloads (base 1) and now saves; a stale base (7)
/// is refused; no base at all is a `400`.
#[tokio::test]
async fn two_sessions_saving_in_turn_get_adr_0054s_precondition() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let a = a_member_with(&pool, &ring, &estate, "session-a", Some(Capability::Draw)).await;
    let b = a_member_with(&pool, &ring, &estate, "session-b", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let versions_path = |base: &str| {
        format!(
            "/organisations/{}/designs/{}/versions?base={base}",
            estate.organisation, design
        )
    };

    // A, base 0 -> 200 "1".
    let (status, body) = call(
        addr,
        &a,
        "POST",
        &versions_path("0"),
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_plain_face_payload(8)),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(body, b"1\n");

    // B, still on base 0 -> 409 naming 1; open still returns A's bytes;
    // history has one entry.
    let b_payload = a_plain_face_payload(9);
    let (status, body) = call(
        addr,
        &b,
        "POST",
        &versions_path("0"),
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &b_payload),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "409", "{text}");
    assert!(
        text.contains("you opened version 0") && text.contains("it is now version 1"),
        "the refusal must name both numbers in one sentence: {text}"
    );
    assert!(text.contains("Reload"), "{text}");

    let open_path = format!("/organisations/{}/designs/{}", estate.organisation, design);
    let (status, body) = call(addr, &a, "GET", &open_path, b"").await;
    assert_eq!(status, "200");
    assert_eq!(
        body,
        a_plain_face_payload(8),
        "B's refused save must not have overwritten A's version"
    );

    let history_path = format!(
        "/organisations/{}/designs/{}/history",
        estate.organisation, design
    );
    let (status, body) = call(addr, &a, "GET", &history_path, b"").await;
    assert_eq!(status, "200");
    let history_text = String::from_utf8_lossy(&body);
    assert_eq!(
        history_text.matches("\"seq\":").count(),
        1,
        "B's refused save must not have appended a chain entry either: {history_text}"
    );

    // B reloads (base 1) -> 200 "2".
    let (status, body) = call(
        addr,
        &b,
        "POST",
        &versions_path("1"),
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &b_payload),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(body, b"2\n");

    // B, a stale base -> 409.
    let (status, body) = call(
        addr,
        &b,
        "POST",
        &versions_path("7"),
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &b_payload),
    )
    .await;
    assert_eq!(status, "409", "{}", String::from_utf8_lossy(&body));

    // No base at all -> 400.
    let no_base_path = format!(
        "/organisations/{}/designs/{}/versions",
        estate.organisation, design
    );
    let (status, _) = call(
        addr,
        &b,
        "POST",
        &no_base_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &b_payload),
    )
    .await;
    assert_eq!(status, "400");
}

#[tokio::test]
async fn a_reader_cannot_save_but_can_still_open_and_verify() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    designs::write_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        b"already on file before the reader ever shows up",
        1,
    )
    .await
    .expect("seed a version");
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let open_path = format!("/organisations/{}/designs/{}", estate.organisation, design);
    let (status, body) = call(addr, &reader, "GET", &open_path, b"").await;
    assert_eq!(
        status,
        "200",
        "read holds at least read: {}",
        String::from_utf8_lossy(&body)
    );

    let verify_path = format!(
        "/organisations/{}/designs/{}/verify",
        estate.organisation, design
    );
    let (status, body) = call(addr, &reader, "GET", &verify_path, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"outcome\":\"verified\""), "{text}");

    // ADR-0052 §5 ("canDraw = capability !==
    // 'read'"): the client gate the drawing/editor apply is proven honest
    // only if the server refuses the save it is meant to stop a reader from
    // ever reaching in the first place — this function's own name has
    // promised exactly that since it was written, but the body above never
    // actually attempted one, so the promise was untested. Completed here
    // rather than left beside `a_read_only_caller_is_refused_a_save_and_the_refusal_does_not_leak_whether_the_design_exists`
    // (which proves the same 403 against a *fresh* design with no prior
    // version) — this one proves it against a design the reader can already
    // open and verify, so a version already on file is not itself what was
    // making the read-only save win nothing: it never reaches version 2.
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=1",
        estate.organisation, design
    );
    let save_attempt = save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_plain_face_payload(2));
    let (save_status, save_body_bytes) =
        call(addr, &reader, "POST", &versions_path, &save_attempt).await;
    assert_eq!(
        save_status,
        "403",
        "a reader's save must be refused: {}",
        String::from_utf8_lossy(&save_body_bytes)
    );

    // Positive control: the version this test seeded before the reader ever
    // showed up is still the latest one — the refused save neither replaced
    // it nor landed beside it as a second version.
    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await
    .expect("the seeded version is still readable");
    assert_eq!(
        latest.version, 1,
        "the reader's refused save must not have written version 2"
    );
}

#[tokio::test]
async fn verify_reports_broken_at_the_tampered_entry() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    for n in 1..=2 {
        designs::write_version(
            &pool,
            &ring,
            estate.organisation,
            estate.steward.account,
            design,
            format!("v{n}").as_bytes(),
            1,
        )
        .await
        .expect("write");
    }

    // The same tamper `tests/design_storage.rs` uses to prove the same
    // claim against `designs::verify_design` directly: a database-write
    // attacker with no chain key, caught without decrypting anything.
    let su = support::superuser_client_on_test_database().await;
    let changed = support::tamper(
        &su,
        "chain_entries",
        "UPDATE chain_entries SET metadata = $2 WHERE design_id = $1 AND seq = 2",
        &[
            &design.to_string(),
            &br#"{"actor":"someone else"}"#.to_vec(),
        ],
    )
    .await;
    assert_eq!(changed, 1);

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let verify_path = format!(
        "/organisations/{}/designs/{}/verify",
        estate.organisation, design
    );
    let (status, body) = call(addr, &estate.steward, "GET", &verify_path, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"outcome\":\"broken_at\""), "{text}");
    assert!(text.contains("\"seq\":2"), "{text}");
    assert!(
        text.contains("\"verified_before\":1"),
        "entry 1 must still report verified: {text}"
    );
}

/// The repository root: the crate lives two levels under it.
fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf()
}

// ---------------------------------------------------------------------------
// Termix (ADR-0078)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_termix_address_needs_a_session_and_is_the_origin_alone() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, ring, Vec::new()).await).await;
    let path = format!("/organisations/{}/termix", estate.organisation);

    let (status, _) = raw_request(addr, "GET", &path, &[], b"").await;
    assert_eq!(status, "401");

    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(status, "200");
    assert_eq!(
        String::from_utf8_lossy(&body),
        "{\"fetch\":false,\"off\":null,\"url\":\"https://termix.example.lan\"}\n"
    );

    // Fetch from Termix is off until a steward turns it on (ADR-0080 decision 9), and saying the
    // same thing twice changes nothing.
    let fetch = format!("{path}/fetch");
    let (status, body) = call(addr, &estate.steward, "POST", &fetch, b"{\"on\":true}\n").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"changed\":true"), "{text}");
    let (_, body) = call(addr, &estate.steward, "POST", &fetch, b"{\"on\":true}\n").await;
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"changed\":false"), "{text}");
    let (_, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(
        String::from_utf8_lossy(&body),
        "{\"fetch\":true,\"off\":null,\"url\":\"https://termix.example.lan\"}\n"
    );
    let (status, _) = call(addr, &estate.steward, "POST", &fetch, b"{\"on\":\"yes\"}\n").await;
    assert_eq!(status, "400");

    // Turned off by a steward, the address is not given out (ADR-0078 decision 6).
    let (status, _) = call(addr, &estate.steward, "POST", &path, b"{\"off\":true}\n").await;
    assert_eq!(status, "200");
    let (_, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(
        String::from_utf8_lossy(&body),
        "{\"fetch\":false,\"off\":\"everyone\",\"url\":null}\n"
    );
    let people = format!("/organisations/{}/people", estate.organisation);
    let (_, body) = call(addr, &estate.steward, "GET", &people, b"").await;
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"termix\":true"), "{text}");
    assert!(text.contains("\"termix_off\":true"), "{text}");
    assert!(text.contains("\"termix_fetch\":true"), "{text}");
}

// ---------------------------------------------------------------------------
// The explainers (ADR-0066 item 1.1)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_explainers_need_a_session_and_say_when_nobody_reviewed_them() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, ring, Vec::new()).await).await;

    let (status, _) = raw_request(addr, "GET", "/learn/explainers", &[], b"").await;
    assert_eq!(status, "401", "reference text still sits behind a session");

    let (status, body) = call(addr, &estate.steward, "GET", "/learn/explainers", b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("\"id\":\"explain:concept:arista.eos-basics\""),
        "{text}"
    );
    assert!(text.contains("\"platforms\":[\"eos\"]"), "{text}");
    assert!(
        text.contains("\"reviewed\":false"),
        "every explainer is still unreviewed, and the wire must say so"
    );
    assert!(text.contains("\"sources\":[{"), "{text}");
}

// ---------------------------------------------------------------------------
// The catalogue needs a session
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_catalogue_routes_refuse_an_unsigned_request() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();

    let addr = serve(app(&pool, ring, Vec::new()).await).await;

    let (status, _) = raw_request(addr, "GET", "/catalogue/models", &[], b"").await;
    assert_eq!(
        status, "401",
        "the catalogue is public reference data, but it still sits behind a session"
    );
}

#[tokio::test]
async fn a_signed_in_caller_reads_the_catalogue_list_and_one_models_full_detail() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf();
    let models = design_api::load_catalogue(&root).expect("load the real corpus catalogue");
    assert!(
        !models.is_empty(),
        "the corpus must carry at least one model for this to test anything"
    );
    let first = models[0].clone();

    let addr = serve(app(&pool, ring, models).await).await;

    let (status, body) = call(addr, &estate.steward, "GET", "/catalogue/models", b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains(&format!("\"vendor\":\"{}\"", first.vendor)),
        "{text}"
    );

    let path = format!("/catalogue/models/{}/{}", first.vendor, first.model);
    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"ports\":["), "{text}");
    assert!(
        !text.contains("\"kind\":\"SFP+\"")
            || first
                .faceplates
                .iter()
                .any(|f| f.groups.iter().any(|g| g.kind.token() == "SFP+")),
        "must not invent a port kind the model does not have"
    );

    // The tower UPS's NEMA outlets round-trip through the same route, with
    // the lowercase `nema_5_15r` token PortKind::token() sends over the wire
    // (crates/fathom-corpus/src/catalogue.rs) — not the connector's own
    // "NEMA 5-15R" spelling.
    let ups_path = "/catalogue/models/cyberpower/PR1500LCDRT2U";
    let (status, body) = call(addr, &estate.steward, "GET", ups_path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let ups_text = String::from_utf8_lossy(&body);
    assert!(ups_text.contains("\"kind\":\"nema_5_15r\""), "{ups_text}");
    assert!(!ups_text.contains("\"kind\":\"NEMA 5-15R\""), "{ups_text}");

    // The shelf and the outlet box both round-trip too — the catalogue list
    // must carry every vendor directory `load_catalogue` found, not just the
    // one `first` happened to be.
    let (status, list_body) = call(addr, &estate.steward, "GET", "/catalogue/models", b"").await;
    assert_eq!(status, "200");
    let list_text = String::from_utf8_lossy(&list_body);
    assert!(
        list_text.contains("\"model\":\"SRSHELF2P1U\""),
        "{list_text}"
    );
    assert!(
        list_text.contains("\"model\":\"IC107SBTWH\""),
        "{list_text}"
    );
}

// ---------------------------------------------------------------------------
// Custom-field definitions (ADR-0062)
// ---------------------------------------------------------------------------

/// A member of the organisation with a key enrolled and the given role.
async fn a_member_as(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    role: repo::Role,
) -> Person {
    let person = an_account(pool, name).await;
    repo::add_member(
        pool,
        estate.organisation,
        estate.steward.account,
        person.account,
        role,
    )
    .await
    .expect("membership");
    enrol(pool, ring, estate.organisation, &person).await;
    person
}

type Obj = std::collections::BTreeMap<String, fathom_canon::Json>;

fn canon(fields: Vec<(&str, fathom_canon::Json)>) -> Vec<u8> {
    fathom_canon::Json::Obj(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
    .to_canonical_bytes()
}

fn jstr(s: &str) -> fathom_canon::Json {
    fathom_canon::Json::Str(s.to_string())
}

fn jarr(items: &[&str]) -> fathom_canon::Json {
    fathom_canon::Json::Arr(items.iter().map(|s| jstr(s)).collect())
}

fn create_body(kind: &str, name: &str, ty: &str, choices: &[&str]) -> Vec<u8> {
    canon(vec![
        ("kind", jstr(kind)),
        ("name", jstr(name)),
        ("type", jstr(ty)),
        ("choices", jarr(choices)),
    ])
}

fn if_version(v: i64) -> (&'static str, fathom_canon::Json) {
    ("ifVersion", fathom_canon::Json::Int(v))
}

fn parsed(body: &[u8]) -> Obj {
    match fathom_canon::Json::parse_canonical(body) {
        Ok(fathom_canon::Json::Obj(m)) => m,
        other => panic!(
            "not a JSON object: {other:?} {}",
            String::from_utf8_lossy(body)
        ),
    }
}

fn text_of(m: &Obj, key: &str) -> String {
    match &m[key] {
        fathom_canon::Json::Str(s) => s.clone(),
        other => panic!("{key} is not a string: {other:?}"),
    }
}

fn int_of(m: &Obj, key: &str) -> i64 {
    match &m[key] {
        fathom_canon::Json::Int(i) => *i,
        other => panic!("{key} is not an integer: {other:?}"),
    }
}

fn list_of(body: &[u8]) -> Vec<Obj> {
    match fathom_canon::Json::parse_canonical(body) {
        Ok(fathom_canon::Json::Arr(items)) => items
            .into_iter()
            .map(|j| match j {
                fathom_canon::Json::Obj(m) => m,
                other => panic!("not an object: {other:?}"),
            })
            .collect(),
        other => panic!("not a JSON array: {other:?}"),
    }
}

#[tokio::test]
async fn a_member_creates_renames_and_archives_a_field_and_every_member_sees_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let member = a_member_with(&pool, &ring, &estate, "member", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/field-definitions", estate.organisation);

    let (status, body) = call(
        addr,
        &member,
        "POST",
        &base,
        &create_body("device", "Owner", "text", &[]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let made = parsed(&body);
    let id = text_of(&made, "id");
    assert_eq!(text_of(&made, "kind"), "device");
    assert_eq!(text_of(&made, "name"), "Owner");
    assert_eq!(text_of(&made, "type"), "text");
    assert_eq!(int_of(&made, "version"), 1);
    assert_eq!(text_of(&made, "createdBy"), member.account.to_string());
    assert_eq!(made["archived"], fathom_canon::Json::Bool(false));

    let (status, body) = call(
        addr,
        &member,
        "POST",
        &base,
        &create_body("rack", "Zone", "choice", &["A", "B"]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let zone = text_of(&parsed(&body), "id");

    // The creator renames: version moves on, the type does not.
    let one = format!("{base}/{id}");
    let (status, body) = call(
        addr,
        &member,
        "PATCH",
        &one,
        &canon(vec![("name", jstr("Responsible")), if_version(1)]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let renamed = parsed(&body);
    assert_eq!(text_of(&renamed, "name"), "Responsible");
    assert_eq!(int_of(&renamed, "version"), 2);

    // Choices change on a choice field.
    let zone_path = format!("{base}/{zone}");
    let (status, body) = call(
        addr,
        &member,
        "PATCH",
        &zone_path,
        &canon(vec![("choices", jarr(&["A", "B", "C"])), if_version(1)]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(parsed(&body)["choices"], jarr(&["A", "B", "C"]));

    // Archive replaces delete: still listed, flagged.
    let (status, body) = call(
        addr,
        &member,
        "POST",
        &format!("{one}/archive"),
        &canon(vec![if_version(2)]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let archived = parsed(&body);
    assert_eq!(archived["archived"], fathom_canon::Json::Bool(true));
    assert_eq!(int_of(&archived, "version"), 3);

    // Another member reads both, archived flag included.
    let reader = a_member_as(&pool, &ring, &estate, "reader", repo::Role::Member).await;
    let (status, body) = call(addr, &reader, "GET", &base, b"").await;
    assert_eq!(status, "200");
    let all = list_of(&body);
    assert_eq!(all.len(), 2);
    let by_id = |want: &str| all.iter().find(|m| text_of(m, "id") == want).unwrap();
    assert_eq!(by_id(&id)["archived"], fathom_canon::Json::Bool(true));
    assert_eq!(text_of(by_id(&id), "name"), "Responsible");
    assert_eq!(by_id(&zone)["archived"], fathom_canon::Json::Bool(false));
    assert_eq!(by_id(&zone)["choices"], jarr(&["A", "B", "C"]));

    // An archived field takes no further edit.
    let (status, _) = call(
        addr,
        &member,
        "PATCH",
        &one,
        &canon(vec![("name", jstr("Again")), if_version(3)]),
    )
    .await;
    assert_eq!(status, "400");
}

#[tokio::test]
async fn a_stale_version_is_a_conflict_and_changes_nothing() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/field-definitions", estate.organisation);

    let (_, body) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &create_body("port", "VLAN", "text", &[]),
    )
    .await;
    let one = format!("{base}/{}", text_of(&parsed(&body), "id"));

    let (status, _) = call(
        addr,
        &estate.steward,
        "PATCH",
        &one,
        &canon(vec![("name", jstr("VLAN id")), if_version(1)]),
    )
    .await;
    assert_eq!(status, "200");
    let (status, _) = call(
        addr,
        &estate.steward,
        "PATCH",
        &one,
        &canon(vec![("name", jstr("Stale")), if_version(1)]),
    )
    .await;
    assert_eq!(status, "409");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{one}/archive"),
        &canon(vec![if_version(1)]),
    )
    .await;
    assert_eq!(status, "409");

    let (_, body) = call(addr, &estate.steward, "GET", &base, b"").await;
    let all = list_of(&body);
    assert_eq!(text_of(&all[0], "name"), "VLAN id");
    assert_eq!(all[0]["archived"], fathom_canon::Json::Bool(false));
    assert_eq!(int_of(&all[0], "version"), 2);
}

#[tokio::test]
async fn only_the_creator_or_an_admin_may_change_a_field_and_a_stranger_cannot_tell_if_it_exists() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let creator = a_member_with(&pool, &ring, &estate, "creator", Some(Capability::Draw)).await;
    let other = a_member_with(&pool, &ring, &estate, "other", Some(Capability::Draw)).await;
    // Sign-off r61: an admin is a Steward by grant (here the founder, who did not
    // create the field). The `admin` membership role alone is no admin here.
    let admin = &estate.steward;
    let role_only = a_member_as(&pool, &ring, &estate, "role-only", repo::Role::Admin).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/field-definitions", estate.organisation);

    let (_, body) = call(
        addr,
        &creator,
        "POST",
        &base,
        &create_body("cable", "Label", "text", &[]),
    )
    .await;
    let real = format!("{base}/{}", text_of(&parsed(&body), "id"));
    let ghost = format!("{base}/{}", fathom_server::ids::new_ulid());
    let rename = canon(vec![("name", jstr("Mine")), if_version(1)]);
    let archive = canon(vec![if_version(1)]);

    // A non-creator member is refused, and the refusal for a real field is the
    // same, byte for byte, as for one that was never created.
    let refused_real = call(addr, &other, "PATCH", &real, &rename).await;
    let refused_ghost = call(addr, &other, "PATCH", &ghost, &rename).await;
    assert_eq!(refused_real.0, "403");
    assert_eq!(refused_real, refused_ghost);
    let refused_real = call(addr, &other, "POST", &format!("{real}/archive"), &archive).await;
    let refused_ghost = call(addr, &other, "POST", &format!("{ghost}/archive"), &archive).await;
    assert_eq!(refused_real.0, "403");
    assert_eq!(refused_real, refused_ghost);

    let refused_role_only = call(addr, &role_only, "PATCH", &real, &rename).await;
    assert_eq!(refused_role_only.0, "403");

    // An admin who did not create it may; for a missing one an admin is told 404.
    let (status, _) = call(addr, admin, "PATCH", &real, &rename).await;
    assert_eq!(status, "200");
    let (status, _) = call(addr, admin, "PATCH", &ghost, &rename).await;
    assert_eq!(status, "404");
    let (status, _) = call(
        addr,
        &creator,
        "POST",
        &format!("{real}/archive"),
        &canon(vec![if_version(2)]),
    )
    .await;
    assert_eq!(status, "200");
}

#[tokio::test]
async fn a_read_only_member_sees_fields_but_may_not_create_rename_or_archive_one() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let viewer = a_member_with(&pool, &ring, &estate, "viewer", Some(Capability::Read)).await;
    let ungranted = a_member_as(&pool, &ring, &estate, "ungranted", repo::Role::Member).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/field-definitions", estate.organisation);

    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &base,
        &create_body("device", "Owner", "text", &[]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let real = format!("{base}/{}", text_of(&parsed(&body), "id"));
    let rename = canon(vec![("name", jstr("Mine")), if_version(1)]);
    let archive = canon(vec![if_version(1)]);

    for who in [&viewer, &ungranted] {
        let (status, _) = call(addr, who, "GET", &base, b"").await;
        assert_eq!(status, "200", "a read-only member still sees the fields");
        let (status, _) = call(
            addr,
            who,
            "POST",
            &base,
            &create_body("device", "Mine", "text", &[]),
        )
        .await;
        assert_eq!(status, "403");
        let (status, _) = call(addr, who, "PATCH", &real, &rename).await;
        assert_eq!(status, "403");
        let (status, _) = call(addr, who, "POST", &format!("{real}/archive"), &archive).await;
        assert_eq!(status, "403");
    }
    let (status, body) = call(addr, &drawer, "GET", &base, b"").await;
    assert_eq!(status, "200");
    let all = list_of(&body);
    assert_eq!(all.len(), 1, "the refused creates stored nothing");
    assert_eq!(text_of(&all[0], "name"), "Owner");
}

#[tokio::test]
async fn another_organisation_cannot_see_or_learn_that_a_field_exists() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let outsider = bootstrap(&pool, &ring).await;
    let outsider_member = a_member_with(
        &pool,
        &ring,
        &outsider,
        "out-member",
        Some(Capability::Draw),
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/field-definitions", estate.organisation);
    let theirs = format!("/organisations/{}/field-definitions", outsider.organisation);

    let (_, body) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &create_body("device", "Secret", "text", &[]),
    )
    .await;
    let id = text_of(&parsed(&body), "id");
    let rename = canon(vec![("name", jstr("Mine")), if_version(1)]);

    // Through our organisation: not a member, refused outright.
    let (status, _) = call(addr, &outsider.steward, "GET", &base, b"").await;
    assert_eq!(status, "403");
    let (status, _) = call(
        addr,
        &outsider.steward,
        "POST",
        &base,
        &create_body("device", "x", "text", &[]),
    )
    .await;
    assert_eq!(status, "403");
    let (status, _) = call(
        addr,
        &outsider.steward,
        "PATCH",
        &format!("{base}/{id}"),
        &rename,
    )
    .await;
    assert_eq!(status, "403");

    // Through their own: the list is empty and our id answers as a missing one.
    let (_, body) = call(addr, &outsider.steward, "GET", &theirs, b"").await;
    assert!(list_of(&body).is_empty());
    let (status, _) = call(
        addr,
        &outsider.steward,
        "PATCH",
        &format!("{theirs}/{id}"),
        &rename,
    )
    .await;
    assert_eq!(status, "404");
    let ours = call(
        addr,
        &outsider_member,
        "PATCH",
        &format!("{theirs}/{id}"),
        &rename,
    )
    .await;
    let ghost = call(
        addr,
        &outsider_member,
        "PATCH",
        &format!("{theirs}/{}", fathom_server::ids::new_ulid()),
        &rename,
    )
    .await;
    assert_eq!(ours.0, "403");
    assert_eq!(ours, ghost);

    // And the field is untouched.
    let (_, body) = call(addr, &estate.steward, "GET", &base, b"").await;
    assert_eq!(text_of(&list_of(&body)[0], "name"), "Secret");
}

#[tokio::test]
async fn field_names_choices_kinds_and_types_are_checked() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/field-definitions", estate.organisation);

    let long_name = "x".repeat(101);
    let many: Vec<String> = (0..101).map(|i| format!("c{i}")).collect();
    let many_refs: Vec<&str> = many.iter().map(String::as_str).collect();
    let long_choice = "y".repeat(101);
    for (what, body) in [
        ("empty name", create_body("device", "  ", "text", &[])),
        ("long name", create_body("device", &long_name, "text", &[])),
        (
            "control char",
            create_body("device", "a\u{7}b", "text", &[]),
        ),
        (
            "bidi override",
            create_body("device", "a\u{202E}b", "text", &[]),
        ),
        (
            "zero width",
            create_body("device", "a\u{200B}b", "text", &[]),
        ),
        (
            "line separator",
            create_body("device", "a\u{2028}b", "text", &[]),
        ),
        ("bad kind", create_body("scope", "Ok", "text", &[])),
        ("bad type", create_body("device", "Ok", "boolean", &[])),
        (
            "choice with none",
            create_body("device", "Ok", "choice", &[]),
        ),
        (
            "text with choices",
            create_body("device", "Ok", "text", &["a"]),
        ),
        (
            "duplicate choices",
            create_body("device", "Ok", "choice", &["a", "a"]),
        ),
        (
            "empty choice",
            create_body("device", "Ok", "choice", &["a", " "]),
        ),
        (
            "long choice",
            create_body("device", "Ok", "choice", &[&long_choice]),
        ),
        (
            "too many choices",
            create_body("device", "Ok", "choice", &many_refs),
        ),
        (
            "bidi choice",
            create_body("device", "Ok", "choice", &["a\u{202E}"]),
        ),
        (
            "unknown key",
            canon(vec![
                ("kind", jstr("device")),
                ("name", jstr("Ok")),
                ("type", jstr("text")),
                ("extra", jstr("x")),
            ]),
        ),
        ("not canonical", b"{ \"kind\": \"device\" }".to_vec()),
    ] {
        let (status, _) = call(addr, &estate.steward, "POST", &base, &body).await;
        assert_eq!(status, "400", "{what}");
    }

    // Boundaries pass: 100 characters, and 100 choices of 100 characters.
    let name100 = "n".repeat(100);
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &create_body("network", &name100, "text", &[]),
    )
    .await;
    assert_eq!(status, "200");
    let hundred: Vec<String> = (0..100)
        .map(|i| format!("{i:03}{}", "z".repeat(97)))
        .collect();
    let hundred_refs: Vec<&str> = hundred.iter().map(String::as_str).collect();
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &create_body("network", "Many", "choice", &hundred_refs),
    )
    .await;
    assert_eq!(status, "200");

    // The same rules bind a rename and new choices.
    let (_, body) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &create_body("device", "Fine", "choice", &["a"]),
    )
    .await;
    let one = format!("{base}/{}", text_of(&parsed(&body), "id"));
    for (what, body) in [
        (
            "rename bidi",
            canon(vec![("name", jstr("a\u{202E}b")), if_version(1)]),
        ),
        (
            "rename long",
            canon(vec![("name", jstr(&long_name)), if_version(1)]),
        ),
        (
            "empty choices on choice",
            canon(vec![("choices", jarr(&[])), if_version(1)]),
        ),
        (
            "duplicate choices",
            canon(vec![("choices", jarr(&["a", "a"])), if_version(1)]),
        ),
        ("nothing to change", canon(vec![if_version(1)])),
        ("no ifVersion", canon(vec![("name", jstr("x"))])),
    ] {
        let (status, _) = call(addr, &estate.steward, "PATCH", &one, &body).await;
        assert_eq!(status, "400", "{what}");
    }
}

#[tokio::test]
async fn a_field_definition_is_never_stored_in_the_clear_and_is_bound_to_its_row() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/field-definitions", estate.organisation);

    let name = "Maintenance contract reference";
    let option = "Gold-support-tier";
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &create_body("device", name, "choice", &[option, "Basic"]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let id = text_of(&parsed(&body), "id");

    // Sealed at rest: no column of the row, however rendered, holds the words.
    let client = support::superuser_client_on_test_database().await;
    let rows = client
        .query(
            "SELECT t::text, ciphertext, nonce FROM field_definitions t WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    let rendered: String = rows[0].get(0);
    let ciphertext: Vec<u8> = rows[0].get(1);
    let nonce: Vec<u8> = rows[0].get(2);
    for needle in [name, option, "choice"] {
        assert!(!rendered.contains(needle), "{needle} in {rendered}");
        assert!(
            !ciphertext
                .windows(needle.len())
                .any(|w| w == needle.as_bytes()),
            "{needle} in the ciphertext"
        );
    }

    // Moving the sealed bytes onto another row is refused, not shown.
    let (_, other) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &create_body("device", "Other", "text", &[]),
    )
    .await;
    let other_id = text_of(&parsed(&other), "id");
    client
        .execute(
            "UPDATE field_definitions SET ciphertext = $1, nonce = $2 WHERE id = $3",
            &[&ciphertext, &nonce, &other_id],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &estate.steward, "GET", &base, b"").await;
    assert_eq!(status, "500");
}

// ---------------------------------------------------------------------------
// GET /organisations — which tenants the signed-in account belongs to
// ---------------------------------------------------------------------------

fn contains_org(text: &str, id: OrganisationId) -> bool {
    text.contains(&format!("\"organisation_id\":\"{id}\""))
}

/// Enrol a key on the site chain at "invitation" time, exactly as an account
/// with no organisation yet would be enrolled (`grants::enrol_software_key_at_invitation`'s
/// own doc: "the first key of an invited person is enrolled before any
/// organisation knows their name"). Needed for the "belongs to none" case
/// below, since `enrol` (this file's other fixture) opens a tenant context
/// and so requires a membership that a lonely account does not have.
async fn enrol_at_invitation(pool: &Pool, ring: &KeyRing, person: &Person) {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped");
    drop(client);

    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    // `account_keys_insertable` (`0011_authority.sql`) checks `account_id =
    // app.account_id`; the token-redemption path this mirrors sets it from
    // the token's own row (`operators.rs`'s `set_account_id`) for the same
    // reason.
    tx.execute(
        "SELECT set_config('app.account_id', $1, true)",
        &[&person.account.to_string()],
    )
    .await
    .expect("set app.account_id");
    grants::enrol_software_key_at_invitation(
        &tx,
        ring,
        &deployment,
        &person.account.to_string(),
        &person.key.public_key(),
    )
    .await
    .expect("enrol at invitation");
    tx.commit().await.expect("commit");
}

#[tokio::test]
async fn an_account_sees_exactly_the_organisations_it_belongs_to_and_none_it_does_not() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();

    let estate_a = bootstrap(&pool, &ring).await;
    let estate_b = bootstrap(&pool, &ring).await;

    // estate_b's steward is ALSO a member of A -- one account, two
    // organisations. Membership alone is enough for this route: the account's
    // key, enrolled once in `bootstrap`, is account-scoped, not
    // organisation-scoped (`grants::insert_account_key`'s own doc), so no
    // second enrolment is needed to sign in.
    repo::add_member(
        &pool,
        estate_a.organisation,
        estate_a.steward.account,
        estate_b.steward.account,
        repo::Role::Member,
    )
    .await
    .expect("add estate_b's steward to A as well");

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    // The account in two organisations sees exactly both.
    let (status, body) = call(addr, &estate_b.steward, "GET", "/organisations", b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(
        contains_org(&text, estate_a.organisation) && contains_org(&text, estate_b.organisation),
        "an account in both organisations must see both: {text}"
    );
    assert_eq!(
        text.matches("\"organisation_id\":\"").count(),
        2,
        "and exactly those two, no more: {text}"
    );
    // ADR-0060 decision 7: each row carries the account's own role, so Home
    // offers the Organisation tab only where the account may administer. It
    // founded B and was added to A as a member.
    assert!(
        text.contains(&format!(
            "\"organisation_id\":\"{}\",\"role\":\"admin\"",
            estate_b.organisation
        )) && text.contains(&format!(
            "\"organisation_id\":\"{}\",\"role\":\"member\"",
            estate_a.organisation
        )),
        "admin of the organisation it founded, member of the one it joined: {text}"
    );

    // The assertion that matters: the account that belongs ONLY to A must
    // never see B, even though B exists and this same database just proved
    // another account can see it. If RLS's `account_id` branch were bypassed
    // this would silently return every organisation in the database instead.
    let (status, body) = call(addr, &estate_a.steward, "GET", "/organisations", b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(
        contains_org(&text, estate_a.organisation),
        "must still see its own organisation: {text}"
    );
    assert!(
        !contains_org(&text, estate_b.organisation),
        "an account must never see an organisation it is not a member of: {text}"
    );
    assert_eq!(text.matches("\"organisation_id\":\"").count(), 1, "{text}");
}

#[tokio::test]
async fn an_account_that_belongs_to_no_organisation_gets_an_empty_list() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();

    let lonely = an_account(&pool, "lonely").await;
    enrol_at_invitation(&pool, &ring, &lonely).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let (status, body) = call(addr, &lonely, "GET", "/organisations", b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        body,
        b"[]\n",
        "an account in no organisation gets an empty list, not an error: {}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn organisations_refuses_unsigned_and_badly_signed_requests_like_every_other_route() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let (status, _) = raw_request(addr, "GET", "/organisations", &[], b"").await;
    assert_eq!(
        status, "401",
        "an unsigned request must be refused before any handler runs, exactly like every other \
         signed route"
    );

    let (status, _) = call_badly_signed(addr, &estate.steward, "GET", "/organisations", b"").await;
    assert_eq!(
        status, "401",
        "a session that is real but a signature that does not verify must be refused the same \
         way an unsigned request is"
    );
}

/// **The finding this guards:** every route through `design_api::Signed`
/// used to read its body at `design_api::MAX_SIGNED_BODY` (64 MiB) before
/// `begin_request` -- the nonce spend and the signature check -- ever ran, so
/// a caller who never held a valid session, presenting headers of the right
/// SHAPE (this test's own signature is real cryptographic garbage: a
/// well-formed session and a bit flipped in the signature, exactly
/// `call_badly_signed`'s own shape), could still make this process buffer 64
/// MiB on a plain `GET /organisations`, which has no legitimate body at all.
///
/// The proof is a comparison, not a guess about what is happening inside the
/// server: `organisations_refuses_unsigned_and_badly_signed_requests_like_every_other_route`
/// (immediately above) sends the IDENTICAL bad signature with an EMPTY body
/// and gets `401` -- the signature was checked and failed. Here, the same bad
/// signature with a 2 MiB body -- comfortably over `api::MAX_SIGNED_BODY`'s
/// one mebibyte this route reads at, comfortably under the 64 MiB the two
/// write routes are allowed (`design_api::is_large_body_route`, and
/// `/organisations` is not one of them) -- must come back `400`, the fixed
/// `malformed request` sentence `axum::body::to_bytes` exceeding its cap
/// produces, and MUST NOT come back `401`: a `401` here would mean the whole
/// 2 MiB was buffered and a signature check was even attempted, which is
/// exactly the finding.
#[tokio::test]
async fn a_two_mebibyte_body_with_an_invented_signature_is_refused_by_the_cap_before_the_signature_is_ever_checked(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let body = vec![0u8; 2 * 1024 * 1024];
    let (status, response) =
        call_badly_signed(addr, &estate.steward, "GET", "/organisations", &body).await;
    assert_eq!(
        status, "400",
        "the small cap must refuse this body before begin_request runs at all -- NOT the 401 \
         the identical bad signature earns over an empty body once begin_request actually \
         checks it"
    );
    assert_eq!(
        String::from_utf8_lossy(&response),
        "malformed request\n",
        "the fixed sentence `api::Refusal` gives every `SessionError::Malformed`, which is what \
         a body over `axum::body::to_bytes`'s cap produces"
    );
}

/// The residual the module doc now states explicitly: `is_large_body_route`
/// narrows which routes read at the 64 MiB cap, it does not require
/// authority first. A bad signature over a 2 MiB body -- comfortably over
/// `api::MAX_SIGNED_BODY`'s one mebibyte, comfortably under the 64 MiB this
/// route is allowed -- to `POST .../versions` must still come back `401`,
/// not `400`: a `400` would mean the small cap caught it, which would mean
/// this is not actually one of the two large-body routes any more. The body
/// must be a well-formed plain-face payload, not arbitrary bytes: this
/// handler's own [`validate_payload`] parses and credential-scans the body
/// BEFORE `signed.verify` ever runs (its own doc: "a malformed request costs
/// nothing from the database either way"), so a body that fails to parse
/// answers `422` without ever reaching the signature check at all -- a
/// second, worse-shaped instance of the same residual (parsing runs before
/// authority too), not exercised by this test. `401` here proves the whole
/// 2 MiB was parsed AND buffered and a signature check was attempted against
/// invented header values, before any session was looked up -- exactly the
/// residual the module doc names, recorded rather than left implied closed.
#[tokio::test]
async fn a_two_mebibyte_body_with_an_invented_signature_on_a_large_body_route_is_still_buffered_before_the_signature_is_checked(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );

    // A valid, large plain-face payload: a 2 MiB `Capture.text` of ordinary
    // words, so `validate_payload` accepts it and the request reaches
    // `signed.verify`, the thing this test actually checks. Not `"x"`
    // repeated with no separator -- that is one giant token, and
    // `looks_like_credential_bare`'s own `base64ish` shape detector (any
    // run of 24+ base64-alphabet characters) trips on it, which would make
    // this test measure a credential-detector false positive instead of the
    // signature-check residual it is for. In lines of about 1 KiB, because a
    // line longer than `MAX_CHECKED_LINE` (1 MiB) is refused unread (#525):
    // the residual is about the body's size, not one line's.
    let line = format!("{}\n", "filler ".repeat(1024 / "filler ".len()));
    let big_line = line.repeat(2 * 1024 * 1024 / line.len());
    let capture_payload = a_payload_with_capture_text(310, &big_line);
    let body = save_body(CURRENT_SCHEMA_WIRE_VERSION, &capture_payload);
    let (status, _response) =
        call_badly_signed(addr, &estate.steward, "POST", &versions_path, &body).await;
    assert_eq!(
        status, "401",
        "a 2 MiB body on a large-body route must still be buffered, parsed and reach the \
         signature check -- a 400 or 422 here would mean it never got that far"
    );
}

// ---------------------------------------------------------------------------
// GET /organisations/{organisation}/scopes — D11
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_steward_sees_every_scope_in_the_organisation_in_path_order_root_first() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (network, building_a, building_b, rack_under_a) = a_scope_tree(&pool, &estate).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!("/organisations/{}/scopes", estate.organisation);
    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body).into_owned();

    for scope in [network, building_a, building_b, rack_under_a] {
        assert!(
            text.contains(&format!("\"scope_id\":\"{scope}\"")),
            "every scope in the organisation must be present: missing {scope}: {text}"
        );
    }
    // Object keys are a `BTreeMap`, so alphabetical: "parent_scope_id" is
    // always immediately followed by "path" in the emitted JSON.
    assert!(
        text.contains(&format!("\"parent_scope_id\":null,\"path\":\"{network}\"")),
        "the root's parent_scope_id must be JSON null: {text}"
    );

    // Root first, path order: the network's own row must appear before
    // either building's, and each building's row before the rack under it.
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle} not found in {text}"))
    };
    let network_at = at(&format!("\"scope_id\":\"{network}\""));
    let building_a_at = at(&format!("\"scope_id\":\"{building_a}\""));
    let building_b_at = at(&format!("\"scope_id\":\"{building_b}\""));
    let rack_at = at(&format!("\"scope_id\":\"{rack_under_a}\""));
    assert!(
        network_at < building_a_at && network_at < building_b_at,
        "the root must be listed before its children: {text}"
    );
    assert!(
        building_a_at < rack_at,
        "a parent must be listed before its own descendant: {text}"
    );
}

/// **The finding this guards:** `list_scopes_handler` used to call
/// `grants::authorise_account` once per row, and that function does §3.4's
/// whole seven steps from scratch every time -- steps 2 through 5 read and
/// verify the organisation's entire authority head, state and genesis, none
/// of which depends on which row is being checked. A hundred scopes in one
/// organisation meant that work done a hundred times over one list. This
/// asserts the fix directly, by counting: `grants::verify_authority_state`
/// (steps 2-5) must run exactly ONCE for this whole list, no matter how many
/// scopes are in it -- `grants::verify_authority_state_calls` is instrumented
/// for exactly this (see its own doc).
#[tokio::test]
async fn listing_a_hundred_scopes_verifies_the_whole_authority_state_once_not_once_per_row() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;

    let network = repo::create_scope(
        &pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net-100"),
    )
    .await
    .expect("create network")
    .id;
    let building = repo::create_scope(
        &pool,
        estate.organisation,
        estate.steward.account,
        Some(network),
        ScopeKind::Building,
        &unique("building-100"),
    )
    .await
    .expect("create building")
    .id;
    for i in 0..100 {
        repo::create_scope(
            &pool,
            estate.organisation,
            estate.steward.account,
            Some(building),
            ScopeKind::Rack,
            &unique(&format!("rack-{i}")),
        )
        .await
        .expect("create rack");
    }

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!("/organisations/{}/scopes", estate.organisation);
    let organisation = estate.organisation.to_string();

    let before = grants::verify_authority_state_calls(&organisation);
    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let after = grants::verify_authority_state_calls(&organisation);

    let text = String::from_utf8_lossy(&body).into_owned();
    let rows = text.matches("\"scope_id\":").count();
    assert_eq!(
        rows, 102,
        "network, building and 100 racks -- every row must still be listed: {text}"
    );
    assert_eq!(
        after - before,
        1,
        "one verification for the whole list of {rows} scopes, not one per row"
    );
}

#[tokio::test]
async fn an_account_granted_read_on_one_child_scope_sees_only_that_subtree_not_its_parent_or_siblings(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (network, building_a, building_b, rack_under_a) = a_scope_tree(&pool, &estate).await;

    let narrow = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "narrow",
        building_a,
        Capability::Read,
    )
    .await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!("/organisations/{}/scopes", estate.organisation);
    let (status, body) = call(addr, &narrow, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body).into_owned();

    // The assertion that matters: the granted scope and its own descendant
    // are present...
    assert!(
        text.contains(&format!("\"scope_id\":\"{building_a}\"")),
        "the scope the grant covers must be present: {text}"
    );
    assert!(
        text.contains(&format!("\"scope_id\":\"{rack_under_a}\"")),
        "a descendant of the granted scope must be present too: {text}"
    );
    // ...but its parent and its sibling, which exist in this same
    // organisation and were just proven present for the steward, must be
    // absent — not present-but-marked-forbidden, simply absent.
    assert!(
        !text.contains(&format!("\"scope_id\":\"{network}\"")),
        "the granted scope's parent must be absent even though it exists: {text}"
    );
    assert!(
        !text.contains(&format!("\"scope_id\":\"{building_b}\"")),
        "a sibling scope must be absent even though it exists: {text}"
    );

    // The positive control: the steward sees all four, proving the omission
    // above is about capability and not a broken tree.
    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    for scope in [network, building_a, building_b, rack_under_a] {
        assert!(
            text.contains(&format!("\"scope_id\":\"{scope}\"")),
            "the steward, unlike the narrow grant above, must see every scope: {text}"
        );
    }
}

#[tokio::test]
async fn an_account_with_no_grant_in_the_organisation_gets_an_empty_scope_list() {
    // Matches `list_designs_handler`'s own answer to the identical question
    // (`a_caller_with_no_capability_gets_a_list_that_omits_the_design_entirely`,
    // above): a member with no grant sees `[]`, not a refusal. Membership
    // alone opens the tenant context; `authorise_account` is what actually
    // gates every row, and it is called per scope here exactly as it is
    // called per design there.
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let _tree = a_scope_tree(&pool, &estate).await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!("/organisations/{}/scopes", estate.organisation);
    let (status, body) = call(addr, &outsider, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        body,
        b"[]\n",
        "a member with no grant must see an empty list, not scopes marked forbidden: {}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn scopes_refuses_unsigned_and_badly_signed_requests_like_every_other_route() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let _tree = a_scope_tree(&pool, &estate).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!("/organisations/{}/scopes", estate.organisation);

    let (status, _) = raw_request(addr, "GET", &path, &[], b"").await;
    assert_eq!(
        status, "401",
        "an unsigned request must be refused before any handler runs, exactly like every other \
         signed route"
    );

    let (status, _) = call_badly_signed(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(
        status, "401",
        "a session that is real but a signature that does not verify must be refused the same \
         way an unsigned request is"
    );
}

// ---------------------------------------------------------------------------
// ADR-0054 #2: a drawer creates a design on a scope, in one transaction
// ---------------------------------------------------------------------------

/// The client's own `emptyDocument()` (`client/src/document/model.ts`),
/// carried through `fathom_workspace::write_plain` exactly as a real drawer
/// creating a design would send it.
fn empty_document_payload() -> Vec<u8> {
    fathom_workspace::write_plain(&Graph::new()).expect("an empty graph writes")
}

#[tokio::test]
async fn a_drawer_creates_a_design_on_a_scope_and_a_reader_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = repo::create_scope(
        &pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("scope");
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!(
        "/organisations/{}/scopes/{}/designs",
        estate.organisation, scope.id
    );
    let body = save_body(CURRENT_SCHEMA_WIRE_VERSION, &empty_document_payload());

    // A reader is refused, and nothing is created for the attempt.
    let (status, resp) = call(addr, &reader, "POST", &path, &body).await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&resp));

    // A drawer succeeds and gets the design list's own element shape back.
    let (status, resp) = call(addr, &drawer, "POST", &path, &body).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&resp));
    let text = String::from_utf8_lossy(&resp).into_owned();
    assert!(
        text.contains(&format!("\"scope_id\":\"{}\"", scope.id)),
        "{text}"
    );
    assert!(text.contains("\"latest_version\":1"), "{text}");
    assert!(
        text.contains(&format!("\"capability\":\"{}\"", Capability::Draw.as_str())),
        "{text}"
    );

    // The design and its first version were both actually created, in one
    // transaction: opening it returns the empty document, not "no such
    // version" -- a bodiless design was never minted.
    let design_id_text = text
        .split("\"design_id\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("a design_id in the answer")
        .to_string();
    let open_path = format!(
        "/organisations/{}/designs/{}",
        estate.organisation, design_id_text
    );
    let (status, opened) = call(addr, &drawer, "GET", &open_path, b"").await;
    assert_eq!(status, "200");
    assert_eq!(opened, empty_document_payload());

    // Exactly one design exists: the refused reader attempt created none of
    // its own.
    let list_path = format!("/organisations/{}/designs", estate.organisation);
    let (status, list_body) = call(addr, &estate.steward, "GET", &list_path, b"").await;
    assert_eq!(status, "200");
    let list_text = String::from_utf8_lossy(&list_body);
    assert_eq!(
        list_text.matches("\"design_id\":").count(),
        1,
        "the refused reader attempt must not have created a design of its own: {list_text}"
    );
}

#[tokio::test]
async fn creating_a_design_on_a_foreign_or_missing_scope_answers_like_one_that_never_existed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let body = save_body(CURRENT_SCHEMA_WIRE_VERSION, &empty_document_payload());

    // A scope id nothing was ever created under.
    let missing = ScopeId(fathom_server::ids::new_ulid());
    let missing_path = format!(
        "/organisations/{}/scopes/{}/designs",
        estate.organisation, missing
    );
    let (missing_status, missing_body) = call(addr, &drawer, "POST", &missing_path, &body).await;

    // A scope that is real, but in a different organisation entirely.
    let estate_b = bootstrap(&pool, &ring).await;
    let scope_b = repo::create_scope(
        &pool,
        estate_b.organisation,
        estate_b.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("scope in B");
    let foreign_path = format!(
        "/organisations/{}/scopes/{}/designs",
        estate.organisation, scope_b.id
    );
    let (foreign_status, foreign_body) = call(addr, &drawer, "POST", &foreign_path, &body).await;

    assert_eq!(
        missing_status,
        "403",
        "{}",
        String::from_utf8_lossy(&missing_body)
    );
    assert_eq!(missing_status, foreign_status);
    assert_eq!(
        missing_body, foreign_body,
        "a missing scope and a foreign one must answer identically"
    );
}

#[tokio::test]
async fn creating_a_design_past_the_spool_bound_leaves_no_row() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = repo::create_scope(
        &pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("scope");

    // Seed the spool so it is not empty, under the real defaults -- the
    // positive control `tests/audit_chains.rs` uses for the same claim
    // against a save.
    let seed_design =
        designs::create_design(&pool, estate.organisation, estate.steward.account, scope.id)
            .await
            .expect("seed design");
    designs::write_version_under(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        seed_design,
        b"seed",
        1,
        audit::SpoolBounds::defaults(),
    )
    .await
    .expect("seed write");

    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, estate.steward.account)
        .await
        .expect("ctx");
    let tenant_key = keys::tenant_key(&tx, &ring, &ctx)
        .await
        .expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring: &ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };

    let beyond = audit::SpoolBounds {
        max_age: audit::SpoolBounds::DEFAULT_MAX_AGE,
        max_bytes: 1,
    };
    let err = designs::create_design_with_first_version_in_tx(
        &tx,
        &auth,
        scope.id,
        &empty_document_payload(),
        CURRENT_SCHEMA_WIRE_VERSION as i32,
        None,
        &beyond,
    )
    .await
    .expect_err("past the bound, a create must be refused");
    assert!(
        matches!(err, designs::DesignError::AuditSpoolBeyondBounds { .. }),
        "{err:?}"
    );
    tx.rollback().await.expect("rollback");

    // No row: exactly the one design this test itself seeded, and no more.
    let su = support::superuser_client_on_test_database().await;
    let count: i64 = su
        .query_one(
            "SELECT count(*) FROM designs WHERE scope_id = $1",
            &[&scope.id.to_string()],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(
        count, 1,
        "a create refused for the spool bound must leave no design row behind"
    );
}

// ---------------------------------------------------------------------------
// ADR-0054 #3: a steward of the parent creates a scope
// ---------------------------------------------------------------------------

fn scope_create_body(parent: Option<ScopeId>, label: &str) -> Vec<u8> {
    let mut body = Vec::new();
    lp(
        &mut body,
        parent.map(|p| p.to_string()).unwrap_or_default().as_bytes(),
    );
    lp(&mut body, label.as_bytes());
    body
}

#[tokio::test]
async fn a_steward_creates_scopes_down_the_tree_and_a_drawer_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!("/organisations/{}/scopes", estate.organisation);

    // A drawer, even organisation-wide, may not create a root network.
    let net_label = unique("net");
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &path,
        &scope_create_body(None, &net_label),
    )
    .await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));

    // A steward of the organisation creates the root network.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &path,
        &scope_create_body(None, &net_label),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body).into_owned();
    assert!(text.contains("\"kind\":\"network\""), "{text}");
    assert!(text.contains("\"parent_scope_id\":null"), "{text}");
    assert!(
        text.contains(&format!("\"display_name\":\"{net_label}\"")),
        "{text}"
    );
    assert!(text.contains("\"capability\":\"steward\""), "{text}");
    let network_id: ScopeId = text
        .split("\"scope_id\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("a scope_id")
        .parse()
        .expect("a well-formed scope id");

    // Stewardship inherits down the path: the same organisation-wide
    // steward creates a building under the network it just made.
    let building_label = unique("building");
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &path,
        &scope_create_body(Some(network_id), &building_label),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"kind\":\"building\""), "{text}");
    assert!(
        text.contains(&format!("\"parent_scope_id\":\"{network_id}\"")),
        "{text}"
    );

    // A drawer may not create a building under it either.
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &path,
        &scope_create_body(Some(network_id), &unique("building")),
    )
    .await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));
}

// ---------------------------------------------------------------------------
// ADR-0074 §1 and §2: a folder says what kind of place it is, and whether it is a hub
// ---------------------------------------------------------------------------

fn place_body(form: &str, role: &str) -> Vec<u8> {
    let mut body = Vec::new();
    lp(&mut body, form.as_bytes());
    lp(&mut body, role.as_bytes());
    body
}

fn scope_id_in(text: &str) -> ScopeId {
    text.split("\"scope_id\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("a scope_id")
        .parse()
        .expect("a well-formed scope id")
}

#[tokio::test]
async fn a_steward_sets_a_folders_place_kind_and_hub_role_and_a_drawer_may_not() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let scopes = format!("/organisations/{}/scopes", estate.organisation);

    // A site made with its kind and role in the same request.
    let mut body = scope_create_body(None, &unique("hub site"));
    body.extend(place_body("central_office", "hub"));
    let (status, reply) = call(addr, &estate.steward, "POST", &scopes, &body).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    let text = String::from_utf8_lossy(&reply).into_owned();
    assert!(text.contains("\"place_form\":\"central_office\""), "{text}");
    assert!(text.contains("\"place_role\":\"hub\""), "{text}");
    let site = scope_id_in(&text);

    // An older client's two-field create still works, with no place words.
    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &scopes,
        &scope_create_body(Some(site), &unique("building")),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    let text = String::from_utf8_lossy(&reply).into_owned();
    assert!(text.contains("\"place_form\":null"), "{text}");
    assert!(text.contains("\"place_role\":null"), "{text}");
    let building = scope_id_in(&text);

    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &scopes,
        &scope_create_body(Some(building), &unique("closet")),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    let closet = scope_id_in(&String::from_utf8_lossy(&reply));

    let place = |scope: ScopeId| format!("{scopes}/{scope}/place");

    // The steward sets the building's kind and role afterwards.
    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &place(building),
        &place_body("data_centre", "branch"),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    let text = String::from_utf8_lossy(&reply).into_owned();
    assert!(text.contains("\"place_form\":\"data_centre\""), "{text}");
    assert!(text.contains("\"place_role\":\"branch\""), "{text}");
    assert!(text.contains("\"kind\":\"building\""), "{text}");

    // A closet takes a room kind, and never a role.
    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &place(closet),
        &place_body("ups_room", ""),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    for (form, role) in [("ups_room", "hub"), ("central_office", ""), ("", "boss")] {
        let (status, reply) = call(
            addr,
            &estate.steward,
            "POST",
            &place(closet),
            &place_body(form, role),
        )
        .await;
        assert_eq!(
            status,
            "400",
            "{form}/{role}: {}",
            String::from_utf8_lossy(&reply)
        );
    }
    // A site may not take a room kind.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &place(site),
        &place_body("closet", ""),
    )
    .await;
    assert_eq!(status, "400");

    // A drawer may not change a folder's place.
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &place(building),
        &place_body("hut", "hub"),
    )
    .await;
    assert_eq!(status, "403");

    // The list carries both words; empty fields clear them.
    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &place(building),
        &place_body("", ""),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    let (status, reply) = call(addr, &estate.steward, "GET", &scopes, &[]).await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&reply).into_owned();
    let row_of = |id: ScopeId| {
        text.split('{')
            .find(|row| row.contains(&format!("\"scope_id\":\"{id}\"")))
            .expect("the folder is listed")
            .to_string()
    };
    assert!(row_of(site).contains("\"place_role\":\"hub\""), "{text}");
    assert!(row_of(building).contains("\"place_form\":null"), "{text}");
    assert!(
        row_of(closet).contains("\"place_form\":\"ups_room\""),
        "{text}"
    );
}

#[tokio::test]
async fn a_steward_of_both_folders_moves_a_design_and_the_move_is_filed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let mk = |parent: Option<ScopeId>, kind: ScopeKind, name: &'static str| {
        let pool = pool.clone();
        let estate = &estate;
        async move {
            repo::create_scope(
                &pool,
                estate.organisation,
                estate.steward.account,
                parent,
                kind,
                &unique(name),
            )
            .await
            .expect("scope")
            .id
        }
    };
    let site = mk(None, ScopeKind::Network, "site").await;
    let building = mk(Some(site), ScopeKind::Building, "building").await;
    let closet = mk(Some(building), ScopeKind::Rack, "closet").await;
    let design = designs::create_design(&pool, estate.organisation, estate.steward.account, site)
        .await
        .expect("design");
    let closet_steward = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "closet steward",
        closet,
        Capability::Steward,
    )
    .await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!(
        "/organisations/{}/designs/{design}/folder",
        estate.organisation
    );
    let to_closet = closet.to_string();

    // A steward of the closet alone may not pull a design out of the site above it, and a
    // drawer may not move one at all.
    for who in [&closet_steward, &drawer] {
        let (status, body) = call(addr, who, "POST", &path, to_closet.as_bytes()).await;
        assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));
    }

    let moves_before = org_entries_of(estate.organisation, "design_moved").await;
    let (status, body) = call(addr, &estate.steward, "POST", &path, to_closet.as_bytes()).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body).into_owned();
    assert!(
        text.contains(&format!("\"scope_id\":\"{closet}\"")),
        "{text}"
    );
    assert!(text.contains("\"changed_seq\":"), "{text}");
    assert!(!text.contains("\"changed_seq\":null"), "{text}");
    assert_eq!(
        org_entries_of(estate.organisation, "design_moved").await,
        moves_before + 1
    );

    // The design list now files it in the closet.
    let (_, body) = call(
        addr,
        &estate.steward,
        "GET",
        &format!("/organisations/{}/designs", estate.organisation),
        &[],
    )
    .await;
    let listed = String::from_utf8_lossy(&body).into_owned();
    assert!(
        listed.contains(&format!("\"design_id\":\"{design}\""))
            && listed.contains(&format!("\"scope_id\":\"{closet}\"")),
        "{listed}"
    );

    // Moving it where it already is changes and files nothing; a body that is no id is 400.
    let (status, body) = call(addr, &estate.steward, "POST", &path, to_closet.as_bytes()).await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("\"changed_seq\":null"));
    assert_eq!(
        org_entries_of(estate.organisation, "design_moved").await,
        moves_before + 1
    );
    let (status, _) = call(addr, &estate.steward, "POST", &path, b"not an id").await;
    assert_eq!(status, "400");
}

/// How many entries of `entry_type` the organisation's chain holds, read as the superuser
/// (the runtime role's tenant policy is not set outside a request).
async fn org_entries_of(organisation: OrganisationId, entry_type: &str) -> i64 {
    support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE chain_kind = 'org' AND chain_id = $1 \
             AND entry_type = $2",
            &[&organisation.to_string(), &entry_type],
        )
        .await
        .expect("count")
        .get(0)
}

// ---------------------------------------------------------------------------
// A Capture or a Note carrying a credential
// ---------------------------------------------------------------------------

fn a_graph_prov(seed: u128) -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    }
}

/// A plain-face payload carrying one `Capture` node whose `text` is `line`,
/// verbatim -- the wire shape a redaction-gate miss (or a client that never
/// ran the gate at all) would produce.
fn a_payload_with_capture_text(seed: u128, line: &str) -> Vec<u8> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "credential test fixture")
        .expect("open batch");
    let capture = g
        .insert_node(NodeKind::Capture, Ulid(seed * 10 + 1), a_graph_prov(seed))
        .expect("capture node");
    g.set_field(
        capture.into(),
        CaptureField::Text.key(),
        scalar::Text(line.to_string()),
        a_graph_prov(seed),
    )
    .expect("set capture text");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// The same, for a `Note` node instead.
fn a_payload_with_note_text(seed: u128, line: &str) -> Vec<u8> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "credential test fixture")
        .expect("open batch");
    let note = g
        .insert_node(NodeKind::Note, Ulid(seed * 10 + 1), a_graph_prov(seed))
        .expect("note node");
    g.set_field(
        note.into(),
        NoteField::Text.key(),
        scalar::Text(line.to_string()),
        a_graph_prov(seed),
    )
    .expect("set note text");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// A payload with a `Doc` whose body, and a `DocLink` whose address, are given. A clean
/// one when both are plain.
fn a_payload_with_doc(seed: u128, title: &str, body: &str, url: &str) -> Vec<u8> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "doc test fixture")
        .expect("open batch");
    let doc = g
        .insert_node(NodeKind::Doc, Ulid(seed * 10 + 1), a_graph_prov(seed))
        .expect("doc node");
    for (key, value) in [(DocField::Title.key(), title), (DocField::Body.key(), body)] {
        g.set_field(
            doc.into(),
            key,
            scalar::Text(value.to_string()),
            a_graph_prov(seed),
        )
        .expect("set doc text");
    }
    let link = g
        .insert_node(NodeKind::DocLink, Ulid(seed * 10 + 4), a_graph_prov(seed))
        .expect("link node");
    g.set_field(
        link.into(),
        DocLinkField::Url.key(),
        scalar::Text(url.to_string()),
        a_graph_prov(seed),
    )
    .expect("set link url");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

#[tokio::test]
async fn a_doc_or_its_link_carrying_a_credential_refuses_the_write_and_a_reader_cannot_save_a_doc()
{
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );

    // The same real-length Junos pre-shared-key hash the note test uses (rule 2), in a
    // doc body, in a doc title and as a query value in a link address.
    let psk =
        "set security ike proposal IKE-PROP pre-shared-key ascii-text $9$EXAMPLEnotARealKey01234";
    let clean_title = "Runbook";
    let clean_body = "# Steps\n\nreplaced the key switch";
    let clean_url = "https://drive.example.com/open?id=1AbCdEfGhIjKlMnOpQrStUvWx";
    let cases = [
        ("body", a_payload_with_doc(301, clean_title, psk, clean_url)),
        ("title", a_payload_with_doc(302, psk, clean_body, clean_url)),
    ];
    for (what, payload) in cases {
        let (status, body) = call(
            addr,
            &drawer,
            "POST",
            &versions_path,
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
        )
        .await;
        let text = String::from_utf8_lossy(&body);
        assert_eq!(status, "422", "{what}: {text}");
        assert!(text.contains("Doc"), "{what}: {text}");
    }

    // A clean doc saves for a drawer and is refused for a reader, whatever it holds.
    let clean = a_payload_with_doc(304, clean_title, clean_body, clean_url);
    let (status, _) = call(
        addr,
        &reader,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &clean),
    )
    .await;
    assert_eq!(status, "403");
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &clean),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn doc_files_are_checked_by_content_sealed_served_as_downloads_and_survive_rotation() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    designs::write_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        b"already on file before the files",
        1,
    )
    .await
    .expect("seed a version");
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let files = format!(
        "/organisations/{}/designs/{}/files",
        estate.organisation, design
    );

    let notes = b"core-01 upgrade notes\nreboot one member at a time\n".to_vec();
    let (status, body) = call(addr, &drawer, "POST", &files, &notes).await;
    let answer = String::from_utf8_lossy(&body).to_string();
    assert_eq!(status, "200", "{answer}");
    let (id, media) = answer.trim().split_once(' ').expect("id and media");
    assert_eq!((id.len(), media), (32, "text"));

    // The same bytes come back, as a download and nothing else.
    let one = format!("{files}/{id}");
    let (status, head, got) = call_full(addr, &reader, "GET", &one, b"").await;
    assert_eq!(status, "200");
    assert_eq!(got, notes);
    let head = head.to_ascii_lowercase();
    assert!(head.contains("content-disposition: attachment"), "{head}");
    assert!(head.contains("x-content-type-options: nosniff"), "{head}");
    assert!(
        head.contains("content-type: application/octet-stream"),
        "{head}"
    );

    // A reader cannot add; a file nobody stored is absent.
    let (status, _) = call(addr, &reader, "POST", &files, &notes).await;
    assert_eq!(status, "403");
    let (status, _) = call(
        addr,
        &reader,
        "GET",
        &format!("{files}/{}", "0".repeat(32)),
        b"",
    )
    .await;
    assert_eq!(status, "404");
    let (status, _) = call(addr, &reader, "GET", &format!("{files}/not-an-id"), b"").await;
    assert_eq!(status, "404");

    // Refused by what the bytes are, whatever the file is called.
    for (what, bytes) in [
        ("an executable", b"MZ\x90\x00\x03\x00\x00\x00".to_vec()),
        ("a zip", b"PK\x03\x04rest".to_vec()),
        ("empty", Vec::new()),
    ] {
        let (status, _) = call(addr, &drawer, "POST", &files, &bytes).await;
        assert_eq!(status, "415", "{what}");
    }
    // A PDF and an image are accepted by signature.
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &files,
        b"%PDF-1.7\n%\xe2\xe3\n1 0 obj",
    )
    .await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&body).ends_with(" pdf\n"));

    // A text file that still carries a real-length key is refused, naming the line.
    let psk = b"hostname fw\nset security ike proposal IKE-PROP pre-shared-key ascii-text $9$EXAMPLEnotARealKey01234\n";
    let (status, body) = call(addr, &drawer, "POST", &files, psk).await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "422", "{text}");
    assert!(text.contains("line 2"), "{text}");
    // Space-separated device syntax a delimiter check would miss.
    let ios = b"username admin privilege 15 secret 0 Cisco123\n";
    let (status, _) = call(addr, &drawer, "POST", &files, ios).await;
    assert_eq!(status, "422");

    // A byte-order mark does not hide a key line; a long line with no spaces is cheap to scan.
    let bom = b"\xef\xbb\xbfusername admin privilege 15 secret 0 Cisco123\n";
    let (status, _) = call(addr, &drawer, "POST", &files, bom).await;
    assert_eq!(status, "422");
    let long = "a:".repeat(20_000).into_bytes();
    let started = std::time::Instant::now();
    let (status, _) = call(addr, &drawer, "POST", &files, &long).await;
    assert_eq!(status, "200");
    assert!(started.elapsed() < std::time::Duration::from_secs(4));

    // Rotation re-seals files under the new key; the file still opens.
    designs::rotate_design(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        "test",
    )
    .await
    .expect("rotate");
    let (status, got) = call(addr, &reader, "GET", &one, b"").await;
    assert_eq!(status, "200");
    assert_eq!(got, notes);
    let client = support::superuser_client_on_test_database().await;
    let stale = client
        .query_one(
            "SELECT count(*) FROM design_files f WHERE f.design_id = $1 AND f.key_epoch < \
             (SELECT max(key_epoch) FROM design_keys k WHERE k.design_id = f.design_id)",
            &[&design.to_string()],
        )
        .await
        .expect("count")
        .get::<_, i64>(0);
    assert_eq!(stale, 0, "every file was re-sealed under the new epoch");
}

/// A real photo from an Apple iPhone 5 with a GPS position (`tests/photos/SOURCE.md`).
const PHONE_PHOTO: &[u8] = include_bytes!("photos/apple-iphone-5-gps.jpg");

fn png_with(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    // Pillow's one-pixel PNG, with one extra chunk before the picture.
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    let chunk = |kind: &[u8; 4], data: &[u8]| {
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        let mut c = (data.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(&body);
        c.extend_from_slice(&crc32(&body).to_be_bytes());
        c
    };
    let mut p = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    p.extend(chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]));
    p.extend(chunk(kind, data));
    p.extend(chunk(
        b"IDAT",
        &[0x78, 1, 1, 2, 0, 0xfd, 0xff, 0, 0, 0, 2, 0, 1],
    ));
    p.extend(chunk(b"IEND", b""));
    p
}

#[tokio::test]
async fn a_picture_is_kept_without_its_location_whatever_the_browser_sent() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    designs::write_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        b"already on file before the files",
        1,
    )
    .await
    .expect("seed a version");
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let files = format!(
        "/organisations/{}/designs/{}/files",
        estate.organisation, design
    );
    let v2 = format!("{files}/v2");
    let has = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);

    // The phone's own photo, as a browser that skipped its redraw would send it.
    assert!(has(PHONE_PHOTO, b"Exif\0\0"), "the photo carries Exif");
    let (status, body) = call(addr, &drawer, "POST", &v2, PHONE_PHOTO).await;
    let answer = String::from_utf8_lossy(&body).to_string();
    assert_eq!(status, "200", "{answer}");
    let parts: Vec<&str> = answer.split_whitespace().collect();
    assert_eq!((parts.len(), parts[1]), (4, "image"), "{answer}");
    let (id, hash, size) = (parts[0], parts[2], parts[3]);
    let id0 = id.to_string();

    // What is stored is the cleaned picture, and the answer names its hash and size.
    let (status, got) = call(addr, &drawer, "GET", &format!("{files}/{id}"), b"").await;
    assert_eq!(status, "200");
    assert!(
        got.len() + 10_000 < PHONE_PHOTO.len(),
        "the thumbnail and the rest are gone"
    );
    assert!(got.len() < PHONE_PHOTO.len());
    assert_eq!(size, got.len().to_string());
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(&got)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(hash, digest);

    // A PNG that carries Exif and text loses both; a TIFF is not a picture it will keep.
    let exif = &PHONE_PHOTO[PHONE_PHOTO
        .windows(6)
        .position(|w| w == b"Exif\0\0")
        .unwrap()
        + 6..][..200];
    let (status, body) = call(addr, &drawer, "POST", &v2, &png_with(b"eXIf", exif)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let id = String::from_utf8_lossy(&body)
        .split(' ')
        .next()
        .unwrap()
        .to_string();
    let (_, got) = call(addr, &drawer, "GET", &format!("{files}/{id}"), b"").await;
    assert!(
        !has(&got, &exif[..32]),
        "only the orientation is left of the Exif"
    );
    let (status, body) = call(addr, &drawer, "POST", &v2, &png_with(b"tEXt", b"GPS\0here")).await;
    assert_eq!(status, "200");
    let id = String::from_utf8_lossy(&body)
        .split(' ')
        .next()
        .unwrap()
        .to_string();
    let (_, got) = call(addr, &drawer, "GET", &format!("{files}/{id}"), b"").await;
    assert!(!has(&got, b"tEXt") && !has(&got, b"here"));
    let (status, _) = call(addr, &drawer, "POST", &v2, b"II*\0\x08\0\0\0\0\0").await;
    assert_eq!(status, "415", "a TIFF is not kept");
    // A photo cut in half is refused rather than kept with whatever is left.
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &v2,
        &PHONE_PHOTO[..PHONE_PHOTO.len() / 2],
    )
    .await;
    assert_eq!(status, "415");

    // The phone's orientation is kept (the photo was taken upside down), its GPS is not.
    let (_, stored) = call(addr, &drawer, "GET", &format!("{files}/{id0}"), b"").await;
    assert!(stored
        .windows(26)
        .any(|w| w.starts_with(b"MM\0*") && w[8..10] == [0, 1] && w[18..20] == [0, 3]));
    assert!(
        !stored.windows(4).any(|w| w == [0x88, 0x25, 0x00, 0x04]),
        "no GPS tag"
    );

    // A page from before this change posts to the old route: a picture is refused with a reason
    // (its recorded hash would be of the bytes it sent), and text and PDFs go on as they were.
    let (status, body) = call(addr, &drawer, "POST", &files, PHONE_PHOTO).await;
    assert_eq!(status, "409", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("reload"));
    let (status, _) = call(addr, &drawer, "POST", &files, b"%PDF-1.7\nscan").await;
    assert_eq!(status, "200");

    // An SVG, whichever route, and a picture behind a PDF header are not kept.
    let svg = b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"><metadata>home</metadata></svg>";
    for route in [&files, &v2] {
        let (status, body) = call(addr, &drawer, "POST", route, svg).await;
        assert_eq!(status, "415");
        assert!(
            String::from_utf8_lossy(&body).contains("SVG"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let polyglot = [&b"%PDF-1.4\n"[..], PHONE_PHOTO].concat();
        let (status, _) = call(addr, &drawer, "POST", route, &polyglot).await;
        assert_eq!(status, "415");
    }
}

#[tokio::test]
async fn receive_keeps_a_jpeg_without_its_metadata_and_takes_no_other_picture() {
    // Receive's photos are at most 1 MB, which a real phone photo is not once it is not redrawn
    // by the phone, so the real photo is tried on the files route above; this checks Receive's own
    // rule: a JPEG, cleaned, and no PNG even when it is clean.
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);
    let entry = receive(addr, &ann, &path, "ZQX-9001-PHONE-BOX").await;
    let entry = text_of(&entry, "id");
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{entry}/photos"),
        &a_jpeg("here"),
    )
    .await;
    assert_eq!(status, "200");
    let (status, got) = call(addr, &ann, "GET", &format!("{path}/{entry}/photos/1"), b"").await;
    assert_eq!(status, "200");
    assert_eq!(got, a_clean_jpeg("here"));
    let png = png_with(b"tEXt", b"GPS\0here");
    let (status, _) = call(addr, &ann, "POST", &format!("{path}/{entry}/photos"), &png).await;
    assert_eq!(status, "400");
}

#[tokio::test]
async fn deleting_a_file_for_good_erases_the_bytes_and_only_a_drawer_can() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    designs::write_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        b"already on file before the files",
        1,
    )
    .await
    .expect("seed a version");
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let files = format!(
        "/organisations/{}/designs/{}/files",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &files,
        b"%PDF-1.7\nscan of a router label",
    )
    .await;
    assert_eq!(status, "200");
    let id = String::from_utf8_lossy(&body)
        .split(' ')
        .next()
        .unwrap()
        .to_string();
    let one = format!("{files}/{id}");

    let (status, _) = call(addr, &reader, "DELETE", &one, b"").await;
    assert_eq!(status, "403", "a reader cannot delete");
    let (status, _) = call(addr, &reader, "GET", &one, b"").await;
    assert_eq!(status, "200", "and the file is still there");

    let (status, _) = call(
        addr,
        &drawer,
        "DELETE",
        &format!("{files}/{}", "0".repeat(32)),
        b"",
    )
    .await;
    assert_eq!(status, "404");
    let (status, _) = call(addr, &drawer, "DELETE", &one, b"").await;
    assert_eq!(status, "200");
    let (status, _) = call(addr, &drawer, "DELETE", &one, b"").await;
    assert_eq!(status, "200", "asking again is not an error");
    for who in [&reader, &drawer] {
        let (status, body) = call(addr, who, "GET", &one, b"").await;
        assert_eq!(status, "410");
        assert!(String::from_utf8_lossy(&body).contains("deleted for good on 20"));
    }

    // Nothing of the file is left in the table, and a rotation steps over the empty row.
    let su = support::superuser_client_on_test_database().await;
    let row = su
        .query_one(
            "SELECT octet_length(ciphertext), deleted_by IS NOT NULL FROM design_files \
             WHERE file_id = $1",
            &[&id],
        )
        .await
        .expect("row");
    assert_eq!(row.get::<_, i32>(0), 0);
    assert!(row.get::<_, bool>(1));
    designs::rotate_design(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        "test",
    )
    .await
    .expect("rotate over a deleted file");
    let (status, _) = call(addr, &reader, "GET", &one, b"").await;
    assert_eq!(status, "410");
    let (status, _) = call(
        addr,
        &drawer,
        "GET",
        &format!(
            "/organisations/{}/designs/{}/verify",
            estate.organisation, design
        ),
        b"",
    )
    .await;
    assert_eq!(status, "200", "the design's history still verifies");
}

#[tokio::test]
async fn a_capture_or_note_carrying_a_junos_psk_refuses_the_write_naming_the_kind_and_line() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );

    // A real-length Junos pre-shared-key crypt hash, the shape a device
    // itself would accept (CLAUDE.md rule 2) -- `$9$` plus twenty-one more
    // characters, well past `crypt_prefix`'s own bar. Unquoted: `pieces`
    // splits a token on `=`/`:`/`,` but not `"`, so a quoted value would
    // start with the quote character, not `$`, and `crypt_prefix` would
    // never see it -- the same reason `fathom-ingest`'s own unit test for
    // this exact shape (`looks_like_credential_catches_real_credential_shapes`)
    // carries it unquoted too.
    let psk_line =
        "set security ike proposal IKE-PROP pre-shared-key ascii-text $9$EXAMPLEnotARealKey01234";

    let capture_payload = a_payload_with_capture_text(201, psk_line);
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &capture_payload),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "422", "{text}");
    assert!(text.contains("Capture"), "{text}");
    assert!(text.contains("line 1"), "{text}");

    // #525: a line one byte longer than the checks read is refused unread, named as too long.
    let long = format!(
        "show configuration\n{}",
        "filler ".repeat(fathom_workspace::MAX_CHECKED_LINE / 7 + 1)
    );
    let long = &long[.."show configuration\n".len() + fathom_workspace::MAX_CHECKED_LINE + 1];
    let long_payload = a_payload_with_capture_text(203, long);
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &long_payload),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "422", "{text}");
    assert!(
        text.contains(
            "Capture text, line 2: this line is too long to check; break it into shorter lines"
        ),
        "{text}"
    );

    let note_payload = a_payload_with_note_text(202, psk_line);
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &note_payload),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "422", "{text}");
    assert!(text.contains("Note"), "{text}");

    // Neither refused save wrote anything.
    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await;
    assert!(
        matches!(latest, Err(designs::DesignError::NoSuchVersion)),
        "{latest:?}"
    );
}

/// CLAUDE.md rule 2: a safety gate is tested against what a real device
/// accepts, not against the one shape its detector cannot miss. These carry
/// no `$x$` crypt prefix, no long hex/base64 run and no `:`/`=` delimiter —
/// the space-separated form Cisco IOS and Junos set-form overwhelmingly use
/// — so a detector that only matched the delimited or crypt-prefixed shape
/// (`looks_like_credential` alone) would let every one of these through.
#[tokio::test]
async fn a_capture_carrying_a_space_separated_real_device_credential_refuses_the_write() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;

    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );

    for (seed, line) in [
        (301u128, "snmp-server community s3cr3tR0 RO"),
        (302, "enable secret cisco123"),
        (303, "crypto isakmp key Sh4redS3cret address 10.0.0.1"),
        // F5 BIG-IP's `tmsh list` forms (F5-4): a master-key-encrypted secret, an SNMP
        // community, a password typed in clear at the tmsh prompt, and a Secure Vault
        // cryptogram under a word that names nothing (an iApp variable's `value`).
        (304, "    secret $M$Ti$Jh/EsK9GLFOp02s5m8kgjg=="),
        (305, "            community-name Pub1ic"),
        (306, "modify auth user ops1 password Ops1Clear"),
        (307, "            value $M$Kd$U3ludGhWYXVsdE9ubHk="),
        // A request body inside a quoted string (a health monitor's `send`), as JSON or a form,
        // escaped or not (the 2026-12-19 re-check of #517).
        (
            308,
            r#"    send "POST /login HTTP/1.1\r\n\r\n{\"user\":\"probe\",\"password\":\"Js77\"}""#,
        ),
        (309, r#"{"client_secret": "CsX8"}"#),
        (
            310,
            r#"    send "POST /auth HTTP/1.0\r\n\r\nusername=probe&password=Fp55""#,
        ),
        (
            311,
            r#"    send "POST /token HTTP/1.1\r\n\r\ngrant_type=client_credentials&client_secret=CsX8""#,
        ),
        (
            312,
            r#"    send "GET /health?apikey=Ak9Q HTTP/1.1\r\n\r\n""#,
        ),
        (
            313,
            r#"    send "POST /token HTTP/1.1\r\n\r\n{\"client_secret\": \"CsX8\"}""#,
        ),
    ] {
        let capture_payload = a_payload_with_capture_text(seed, line);
        let (status, body) = call(
            addr,
            &drawer,
            "POST",
            &versions_path,
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, &capture_payload),
        )
        .await;
        let text = String::from_utf8_lossy(&body);
        assert_eq!(status, "422", "{line}: {text}");
        assert!(text.contains("Capture"), "{line}: {text}");
    }
}

/// A plain-face payload carrying one `Issue` (device down) and one answered `IssueStep`
/// whose `note` is `note`, verbatim: what the troubleshooting panel saves.
fn a_payload_with_issue(seed: u128, note: &str) -> Vec<u8> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "issue test fixture")
        .expect("open batch");
    let issue = g
        .insert_node(NodeKind::Issue, Ulid(seed * 10 + 1), a_graph_prov(seed))
        .expect("issue node");
    let step = g
        .insert_node(NodeKind::IssueStep, Ulid(seed * 10 + 4), a_graph_prov(seed))
        .expect("step node");
    g.insert_edge(
        EdgeKind::HasIssueStep,
        Ulid(seed * 10 + 5),
        issue,
        step,
        a_graph_prov(seed),
    )
    .expect("has issue step");
    let mut text = |node: fathom_graph::NodeId, key: fathom_ir::bag::FieldKey, t: &str| {
        g.set_field(
            node.into(),
            key,
            scalar::Text(t.to_string()),
            a_graph_prov(seed),
        )
        .expect("set text");
    };
    text(issue, IssueField::Title.key(), "nas-01 is down");
    text(
        issue,
        IssueField::OpenedAt.key(),
        "2026-10-03T21:40:00.000Z",
    );
    text(
        step,
        IssueStepField::Question.key(),
        "Link light on sw-02 port 23?",
    );
    text(step, IssueStepField::Note.key(), note);
    g.set_field(
        issue.into(),
        IssueField::Stage.key(),
        fathom_ir::generated::ir_types::IssueStage::Open,
        a_graph_prov(seed),
    )
    .expect("stage");
    g.set_field(
        step.into(),
        IssueStepField::Topic.key(),
        IssueStepTopic::Link,
        a_graph_prov(seed),
    )
    .expect("topic");
    g.set_field(
        step.into(),
        IssueStepField::Answer.key(),
        IssueStepAnswer::NotOk,
        a_graph_prov(seed),
    )
    .expect("answer");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// Troubleshooting (ADR-0061): an `Issue` is an ordinary write. A reader may open a design that
/// holds one but is refused saving one, a drawer saves an honest one, and one whose step note
/// carries a device credential is refused naming the kind.
#[tokio::test]
async fn a_reader_cannot_save_an_issue_and_a_credential_in_its_note_refuses_the_write() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let honest = a_payload_with_issue(401, "Light is off; cable 0412 is warm");

    // The reader's save is the same 403 as for any write, and writes nothing.
    let (status, body) = call(
        addr,
        &reader,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &honest),
    )
    .await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));
    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await;
    assert!(
        matches!(latest, Err(designs::DesignError::NoSuchVersion)),
        "{latest:?}"
    );

    // A pasted, shaped credential in a step note is refused naming the kind, with nothing stored.
    let leaky = a_payload_with_issue(
        402,
        "set security ike policy IKE-POL pre-shared-key ascii-text $9$EXAMPLEnotARealKey01234",
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &leaky),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "422", "{text}");
    assert!(text.contains("IssueStep"), "{text}");

    // The honest issue saves for a drawer, and the reader can then open it.
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &honest),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let open_path = format!("/organisations/{}/designs/{}", estate.organisation, design);
    let (status, _) = call(addr, &reader, "GET", &open_path, b"").await;
    assert_eq!(status, "200");

    // Pinned gap (ADR-0053 section 5): the server scan is delimiter-only, so a secret typed as plain words,
    // with no delimiter or shape, is stored as typed. The client says so beside the field.
    let unscanned = a_payload_with_issue(
        403,
        "The pre shared key on the switch reads hunter2tangerine",
    );
    let next_path = format!(
        "/organisations/{}/designs/{}/versions?base=1",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &next_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &unscanned),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
}

// ---------------------------------------------------------------------------
// ADR-0054 #5: a grant revoked between the check and the act stops the write
// ---------------------------------------------------------------------------

/// Like [`a_member_with`], but hands back the grant's own id too, so the
/// test below can revoke exactly this grant.
async fn a_member_with_revocable_grant(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    capability: Capability,
) -> (Person, String) {
    let person = an_account(pool, name).await;
    repo::add_member(
        pool,
        estate.organisation,
        estate.steward.account,
        person.account,
        repo::Role::Member,
    )
    .await
    .expect("membership");
    enrol(pool, ring, estate.organisation, &person).await;

    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, estate.steward.account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let proposal = grants::propose_grant(
        &tx,
        &auth,
        &GrantRequest {
            scope: None,
            subject: person.account,
            capability,
            expires_at_unix: now_unix() + 30 * 24 * 3600,
        },
    )
    .await
    .expect("proposed");
    let signature = estate.steward.key.sign(&proposal.bytes);
    let grant_id = grants::sign_grant(&tx, &auth, &proposal, &signature)
        .await
        .expect("signed");
    tx.commit().await.expect("commit");
    (person, grant_id)
}

/// The bytes a revocation of `grant_id` signs over -- copied from
/// `tests/authority.rs`'s own `grant_bytes_for` (private to that file; this
/// is the same reconstruction, off the public columns and
/// `authority::grant_bytes`, for this file's own use).
async fn grant_bytes_for(tx: &deadpool_postgres::Transaction<'_>, grant_id: &str) -> Vec<u8> {
    let row = tx
        .query_one(
            "SELECT organisation_id, scope_id, subject_id, subject_key_fpr, capability, \
                    granted_by, granter_key_fpr, auth_epoch, \
                    EXTRACT(EPOCH FROM effective_from)::bigint, \
                    COALESCE(EXTRACT(EPOCH FROM expires_at)::bigint, 0), \
                    sole_steward_appointment \
               FROM scope_grants WHERE id = $1",
            &[&grant_id],
        )
        .await
        .expect("the grant");
    let organisation: String = row.get(0);
    let scope: Option<String> = row.get(1);
    let subject: String = row.get(2);
    let subject_fpr: Vec<u8> = row.get(3);
    let capability: String = row.get(4);
    let granted_by: Option<String> = row.get(5);
    let granter_fpr: Vec<u8> = row.get(6);

    let root_pubkey: Vec<u8> = tx
        .query_one(
            "SELECT root_pubkey FROM organisation_roots WHERE organisation_id = $1",
            &[&organisation],
        )
        .await
        .expect("the root")
        .get(0);

    authority::grant_bytes(&GrantFacts {
        organisation: &organisation,
        root_pubkey_fpr: &authority::key_fingerprint(&root_pubkey),
        scope: scope.as_deref().unwrap_or(""),
        subject: &subject,
        subject_key_fpr: &subject_fpr.try_into().expect("32 bytes"),
        capability: Capability::parse(&capability).expect("a capability"),
        granter: granted_by.as_deref(),
        granter_key_fpr: &granter_fpr.try_into().expect("32 bytes"),
        effective_from_unix: row.get(8),
        expires_at_unix: row.get(9),
        sole_steward_appointment: row.get(10),
        auth_epoch: row.get(7),
    })
}

async fn revoke(pool: &Pool, ring: &KeyRing, estate: &Estate, grant_id: &str) {
    revoke_as(pool, ring, estate, &estate.steward, grant_id).await;
}

/// [`revoke`], signed by `by`: a steward revoking their own steward grant takes effect at once
/// (another's waits a day, §3.5 as amended).
async fn revoke_as(pool: &Pool, ring: &KeyRing, estate: &Estate, by: &Person, grant_id: &str) {
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, by.account)
        .await
        .expect("ctx");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let at = now_unix();
    let grant_bytes = grant_bytes_for(&tx, grant_id).await;
    let signature = by.key.sign(&authority::revoke_bytes(
        &estate.organisation.to_string(),
        grant_id,
        &grant_bytes,
        at,
    ));
    grants::revoke_grant(&tx, &auth, grant_id, &signature, at)
        .await
        .expect("revoke");
    tx.commit().await.expect("commit");
}

#[tokio::test]
async fn a_grant_revoked_between_the_check_and_the_act_stops_the_write() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (drawer, grant_id) =
        a_member_with_revocable_grant(&pool, &ring, &estate, "drawer", Capability::Draw).await;

    // Open the transaction the act will run in, and prove the grant
    // authorises a draw right now -- exactly what `save_design_handler`'s
    // own capability check would find.
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, drawer.account)
        .await
        .expect("ctx");
    let tenant_key = keys::tenant_key(&tx, &ring, &ctx)
        .await
        .expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring: &ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    grants::authorise_account(&tx, &auth, None, Capability::Draw)
        .await
        .expect("authorised, before the revoke");

    // Revoke it now, from a completely separate connection, committed. The
    // transaction above is still open and has read nothing about this grant
    // since the line above.
    revoke(&pool, &ring, &estate, &grant_id).await;

    // The act, in the SAME still-open transaction: `write_version_in_tx`
    // re-checks the grant itself, immediately before touching
    // `design_payload`, and READ COMMITTED means that re-check sees the
    // revocation just committed.
    let result = designs::write_version_in_tx(
        &tx,
        &auth,
        design,
        None,
        &a_plain_face_payload(20),
        CURRENT_SCHEMA_WIRE_VERSION as i32,
        None,
        0,
        &audit::SpoolBounds::from_env(),
    )
    .await;
    assert!(
        matches!(
            result,
            Err(designs::DesignError::Authority(
                AuthorityError::NotAuthorised
            ))
        ),
        "a grant revoked between the check and the act must stop the write: {result:?}"
    );
    let _ = tx.rollback().await;

    // Positive control: nothing was written.
    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await;
    assert!(
        matches!(latest, Err(designs::DesignError::NoSuchVersion)),
        "{latest:?}"
    );
}

// ---------------------------------------------------------------------------
// Design names (ADR-0060 step 3b)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_drawer_names_a_design_and_a_reader_cannot_and_the_name_is_never_stored_in_the_clear() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let list = format!("/organisations/{}/designs", estate.organisation);
    let name_path = format!(
        "/organisations/{}/designs/{}/name",
        estate.organisation, design
    );

    let (_, body) = call(addr, &estate.steward, "GET", &list, b"").await;
    assert!(String::from_utf8_lossy(&body).contains("\"name\":null"));

    let (status, body) = call(addr, &reader, "POST", &name_path, b"Nope").await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));

    let secret = "Core switches, 4th floor";
    let (status, body) = call(addr, &estate.steward, "POST", &name_path, secret.as_bytes()).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let (_, body) = call(addr, &reader, "GET", &list, b"").await;
    assert!(String::from_utf8_lossy(&body).contains(&format!("\"name\":\"{secret}\"")));

    // Sealed at rest: the stored bytes do not contain the name.
    let client = support::superuser_client_on_test_database().await;
    let rows = client
        .query(
            "SELECT name_ciphertext FROM designs WHERE id = $1",
            &[&design.to_string()],
        )
        .await
        .unwrap();
    let stored: Vec<u8> = rows[0].get(0);
    assert!(!stored.windows(secret.len()).any(|w| w == secret.as_bytes()));

    // Too long and control characters are refused; empty clears.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &name_path,
        "x".repeat(101).as_bytes(),
    )
    .await;
    assert_eq!(status, "400");
    let (status, _) = call(addr, &estate.steward, "POST", &name_path, b"a\x07b").await;
    assert_eq!(status, "400");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &name_path,
        "a\u{202E}b".as_bytes(),
    )
    .await;
    assert_eq!(status, "400");
    // What the design name's own, older list let through until it took the one list every
    // other name uses (code structure review, M4): a Hangul filler that draws as a blank, a
    // variation selector and a tag character.
    for sneaky in ["a\u{3164}b", "a\u{FE0F}b", "a\u{E0041}b"] {
        let (status, _) = call(addr, &estate.steward, "POST", &name_path, sneaky.as_bytes()).await;
        assert_eq!(status, "400", "{sneaky:?}");
    }
    let (status, _) = call(addr, &estate.steward, "POST", &name_path, b"  ").await;
    assert_eq!(status, "200");
    let (_, body) = call(addr, &estate.steward, "GET", &list, b"").await;
    assert!(String::from_utf8_lossy(&body).contains("\"name\":null"));
}

#[tokio::test]
async fn naming_a_design_in_another_organisation_or_one_that_does_not_exist_is_refused_the_same_way(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let other = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    // `other`'s steward names `design` through its own organisation, and through ours.
    let own = format!(
        "/organisations/{}/designs/{}/name",
        other.organisation, design
    );
    let (status, _) = call(addr, &other.steward, "POST", &own, b"Mine now").await;
    assert_eq!(status, "404");
    let across = format!(
        "/organisations/{}/designs/{}/name",
        estate.organisation, design
    );
    let (status, _) = call(addr, &other.steward, "POST", &across, b"Mine now").await;
    assert_eq!(status, "403");

    let ghost = a_design_id_nothing_was_ever_created_under();
    let path = format!(
        "/organisations/{}/designs/{}/name",
        estate.organisation, ghost
    );
    let (status, _) = call(addr, &estate.steward, "POST", &path, b"x").await;
    assert_eq!(status, "404");
}

// ---------------------------------------------------------------------------
// Live co-editing (ADR-0063)
// ---------------------------------------------------------------------------

mod live {
    use super::*;
    use fathom_graph::{EdgeId, NodeId, Op};
    use fathom_ir::generated::ir_types::{
        DnsServerField, DnsServerRole, DnsServerSoftware, DnsZoneField, EdgeKind, ForwardsField,
        HostnameField, WifiNetworkField,
    };
    use std::time::Duration;
    use tokio::io::AsyncReadExt;

    const AT: u64 = 1_700_000_000_000;
    const PREMISES: u128 = 1;
    const RACK: u128 = 3;
    const HAS_RACK: u128 = 5;
    const DEVICE: u128 = 10;
    const CHASSIS: u128 = 12;
    const HAS_CHASSIS: u128 = 14;

    fn u(n: u128) -> Ulid {
        Ulid::from_parts(AT, n).expect("48-bit timestamp")
    }

    fn node(kind: NodeKind, n: u128) -> NodeId {
        NodeId { kind, ulid: u(n) }
    }

    fn prov_of(n: u128, by: AccountId) -> ProvenanceRecord {
        ProvenanceRecord {
            id: ProvenanceId(u(1_000_000 + n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(AT + n as u64),
            asserted_by: Actor::User(UserId(by.0)),
            confidence: Confidence::Asserted,
            supersedes: None,
        }
    }

    /// A premises with a rack, and a device with one chassis.
    fn a_base(by: AccountId) -> Graph {
        let mut g = Graph::new();
        g.begin_batch(BatchId(u(2_000_000)), "base").unwrap();
        let premises = g
            .insert_node(NodeKind::Premises, u(PREMISES), prov_of(1, by))
            .unwrap();
        let rack = g
            .insert_node(NodeKind::Rack, u(RACK), prov_of(2, by))
            .unwrap();
        g.insert_edge(
            EdgeKind::HasRack,
            u(HAS_RACK),
            premises,
            rack,
            prov_of(3, by),
        )
        .unwrap();
        let device = g
            .insert_node(NodeKind::Device, u(DEVICE), prov_of(4, by))
            .unwrap();
        let chassis = g
            .insert_node(NodeKind::Chassis, u(CHASSIS), prov_of(5, by))
            .unwrap();
        g.insert_edge(
            EdgeKind::HasChassis,
            u(HAS_CHASSIS),
            device,
            chassis,
            prov_of(6, by),
        )
        .unwrap();
        g.end_batch().unwrap();
        g
    }

    /// The wire body of the batch `after` last recorded: the schema prefix,
    /// then the change document (batch, its provenance, no values).
    fn body_of(after: &Graph) -> Vec<u8> {
        let batch = after.log().last().expect("a batch").clone();
        let mut ids: Vec<ProvenanceId> = Vec::new();
        for op in &batch.ops {
            match op {
                Op::AddNode { prov, .. } | Op::AddEdge { prov, .. } => ids.push(*prov),
                other => panic!("this helper writes no {other:?}"),
            }
        }
        ids.sort();
        ids.dedup();
        let provenance = ids
            .iter()
            .map(|id| after.provenance(*id).expect("recorded").clone())
            .collect();
        let change = fathom_workspace::Change {
            batch,
            provenance,
            values: Vec::new(),
        };
        save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &fathom_workspace::write_change(&change),
        )
    }

    /// Like [`body_of`], for a batch that sets fields: the values are read back
    /// from the graph in op order.
    fn body_with_values(after: &Graph) -> Vec<u8> {
        let batch = after.log().last().expect("a batch").clone();
        let snap = after.to_snapshot().expect("snapshot");
        let mut ids: Vec<ProvenanceId> = Vec::new();
        let mut values = Vec::new();
        let mut seen: std::collections::BTreeMap<
            (fathom_graph::ElementId, fathom_ir::bag::FieldKey),
            usize,
        > = std::collections::BTreeMap::new();
        for op in &batch.ops {
            match op {
                Op::AddNode { prov, .. } | Op::AddEdge { prov, .. } => ids.push(*prov),
                Op::SetField {
                    element, key, prov, ..
                } => {
                    ids.push(*prov);
                    // Only the final value is in the snapshot; the earlier ones
                    // are in the field's history, oldest first.
                    let n = seen.entry((*element, *key)).or_default();
                    let total = op_count(&batch, *element, *key);
                    let value = if *n + 1 == total {
                        let fields = match element {
                            fathom_graph::ElementId::Node(id) => {
                                &snap.nodes.iter().find(|x| x.id == *id).unwrap().fields
                            }
                            fathom_graph::ElementId::Edge(id) => {
                                &snap.edges.iter().find(|x| x.id == *id).unwrap().fields
                            }
                        };
                        fields
                            .iter()
                            .find(|f| f.key == *key)
                            .and_then(|f| f.value.clone())
                            .unwrap()
                    } else {
                        let h = snap
                            .history
                            .iter()
                            .find(|h| h.element == *element && h.key == *key)
                            .unwrap();
                        h.entries[*n].value.clone().unwrap()
                    };
                    values.push(value);
                    *n += 1;
                }
                other => panic!("this helper writes no {other:?}"),
            }
        }
        ids.sort();
        ids.dedup();
        let provenance = ids
            .iter()
            .map(|id| {
                let mut r = after.provenance(*id).expect("recorded").clone();
                r.supersedes = None;
                r
            })
            .collect();
        let change = fathom_workspace::Change {
            batch,
            provenance,
            values,
        };
        save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &fathom_workspace::write_change(&change),
        )
    }

    fn op_count(
        batch: &fathom_graph::Batch,
        element: fathom_graph::ElementId,
        key: fathom_ir::bag::FieldKey,
    ) -> usize {
        batch
            .ops
            .iter()
            .filter(|o| matches!(o, Op::SetField { element: e, key: k, .. } if *e == element && *k == key))
            .count()
    }

    /// Add a rack under the premises: batch `n`.
    fn add_rack(local: &mut Graph, by: AccountId, n: u128) -> Vec<u8> {
        local
            .begin_batch(BatchId(u(3_000_000 + n)), "add a rack")
            .unwrap();
        let rack = local
            .insert_node(NodeKind::Rack, u(100 + n), prov_of(10 * n, by))
            .unwrap();
        local
            .insert_edge(
                EdgeKind::HasRack,
                u(200 + n),
                node(NodeKind::Premises, PREMISES),
                rack,
                prov_of(10 * n + 1, by),
            )
            .unwrap();
        local.end_batch().unwrap();
        body_of(local)
    }

    /// Mount the chassis in the rack: batch `n`, edge `edge`.
    fn mount(local: &mut Graph, by: AccountId, n: u128, edge: u128) -> Vec<u8> {
        local
            .begin_batch(BatchId(u(4_000_000 + n)), "mount")
            .unwrap();
        local
            .insert_edge(
                EdgeKind::MountedIn,
                u(edge),
                node(NodeKind::Chassis, CHASSIS),
                node(NodeKind::Rack, RACK),
                prov_of(10 * n, by),
            )
            .unwrap();
        local.end_batch().unwrap();
        body_of(local)
    }

    struct World {
        pool: Pool,
        ring: Arc<KeyRing>,
        estate: Estate,
        scope: ScopeId,
        design: DesignId,
        addr: SocketAddr,
        base: Graph,
    }

    /// An estate with a design saved at version 1 from `a_base`, served.
    async fn world() -> World {
        world_with(support::migrated_pool().await, None).await
    }

    /// [`world`] on `pool`, served with `engines` loaded.
    async fn world_with(
        pool: Pool,
        engines: Option<Arc<fathom_server::engines::EngineContext>>,
    ) -> World {
        let ring = ring();
        let estate = bootstrap(&pool, &ring).await;
        let (scope, design) = a_scope_and_design(&pool, &estate).await;
        let base = a_base(estate.steward.account);
        let version = designs::write_version(
            &pool,
            &ring,
            estate.organisation,
            estate.steward.account,
            design,
            &fathom_workspace::write_plain(&base).expect("writes"),
            CURRENT_SCHEMA_WIRE_VERSION as i32,
        )
        .await
        .expect("version 1");
        assert_eq!(version, 1);
        let addr =
            serve(app_with_engines(&pool, Arc::clone(&ring), Vec::new(), engines).await).await;
        World {
            pool,
            ring,
            estate,
            scope,
            design,
            addr,
            base,
        }
    }

    impl World {
        fn path(&self, tail: &str) -> String {
            format!(
                "/organisations/{}/designs/{}/{tail}",
                self.estate.organisation, self.design
            )
        }

        fn root(&self) -> String {
            format!(
                "/organisations/{}/designs/{}",
                self.estate.organisation, self.design
            )
        }

        async fn post_change(&self, who: &Person, body: &[u8], after: i64) -> (String, Vec<u8>) {
            call(
                self.addr,
                who,
                "POST",
                &self.path(&format!("changes?after={after}")),
                body,
            )
            .await
        }

        async fn latest(&self) -> i64 {
            designs::read_version(
                &self.pool,
                &self.ring,
                self.estate.organisation,
                self.estate.steward.account,
                self.design,
                None,
            )
            .await
            .expect("the head")
            .version
        }
    }

    enum Next {
        Frame(u8, u64, Vec<u8>),
        Quiet,
        Closed,
    }

    /// An open `GET …/live`, read frame by frame.
    struct Feed {
        stream: tokio::net::TcpStream,
        raw: Vec<u8>,
        body: Vec<u8>,
        closed: bool,
        /// Presence and author frames passed over while waiting for a change.
        passed: Vec<(u8, Vec<u8>)>,
    }

    async fn open_feed(w: &World, who: &Person, since: i64) -> Feed {
        let path = w.path(&format!("live?since={since}"));
        let headers = sign_request(w.addr, who, "GET", &path, b"").await;
        connect_feed(w, &path, &headers).await
    }

    async fn connect_feed(w: &World, path: &str, headers: &[(&'static str, String)]) -> Feed {
        use tokio::io::AsyncWriteExt;
        let mut stream = tokio::net::TcpStream::connect(w.addr)
            .await
            .expect("connect");
        let mut head = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n");
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).await.expect("write");
        let mut raw = Vec::new();
        let split = loop {
            let mut buf = [0u8; 4096];
            let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf))
                .await
                .expect("headers in time")
                .expect("read");
            assert!(n > 0, "the stream closed before its headers");
            raw.extend_from_slice(&buf[..n]);
            if let Some(i) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                break i;
            }
        };
        let head = String::from_utf8_lossy(&raw[..split]).to_lowercase();
        assert!(head.starts_with("http/1.1 200"), "{head}");
        assert!(head.contains("x-accel-buffering: no"), "{head}");
        assert!(head.contains("cache-control: no-store"), "{head}");
        let rest = raw[split + 4..].to_vec();
        let mut feed = Feed {
            stream,
            raw: rest,
            body: Vec::new(),
            closed: false,
            passed: Vec::new(),
        };
        feed.dechunk();
        feed
    }

    impl Feed {
        fn dechunk(&mut self) {
            loop {
                let Some(eol) = self.raw.windows(2).position(|x| x == b"\r\n") else {
                    return;
                };
                let size = usize::from_str_radix(
                    std::str::from_utf8(&self.raw[..eol]).expect("ascii").trim(),
                    16,
                )
                .expect("a chunk size");
                if size == 0 {
                    self.closed = true;
                    return;
                }
                let end = eol + 2 + size + 2;
                if self.raw.len() < end {
                    return;
                }
                self.body
                    .extend_from_slice(&self.raw[eol + 2..eol + 2 + size]);
                self.raw.drain(..end);
            }
        }

        fn take_frame(&mut self) -> Option<(u8, u64, Vec<u8>)> {
            if self.body.len() < 13 {
                return None;
            }
            let len = u32::from_le_bytes(self.body[9..13].try_into().unwrap()) as usize;
            if self.body.len() < 13 + len {
                return None;
            }
            let kind = self.body[0];
            let version = u64::from_le_bytes(self.body[1..9].try_into().unwrap());
            let bytes = self.body[13..13 + len].to_vec();
            self.body.drain(..13 + len);
            Some((kind, version, bytes))
        }

        async fn next(&mut self, within: Duration) -> Next {
            let deadline = tokio::time::Instant::now() + within;
            loop {
                if let Some((k, v, b)) = self.take_frame() {
                    return Next::Frame(k, v, b);
                }
                if self.closed {
                    return Next::Closed;
                }
                let mut buf = [0u8; 8192];
                match tokio::time::timeout_at(deadline, self.stream.read(&mut buf)).await {
                    Err(_) => return Next::Quiet,
                    Ok(Ok(0)) | Ok(Err(_)) => {
                        self.closed = true;
                        return Next::Closed;
                    }
                    Ok(Ok(n)) => {
                        self.raw.extend_from_slice(&buf[..n]);
                        self.dechunk();
                    }
                }
            }
        }

        /// The next change frame must be at `version`; presence and author
        /// frames before it are kept in `passed`.
        async fn change_at(&mut self, version: u64) {
            loop {
                match self.next(Duration::from_secs(10)).await {
                    Next::Frame(1, v, doc) => {
                        assert_eq!(v, version);
                        assert!(doc.starts_with(b"fathom-change 1\n"));
                        return;
                    }
                    Next::Frame(k @ (3 | 6), _, json) => self.passed.push((k, json)),
                    Next::Frame(k, v, _) => {
                        panic!("expected a change at {version}, got type {k} at {v}")
                    }
                    Next::Quiet => panic!("expected a change at {version}, got silence"),
                    Next::Closed => panic!("expected a change at {version}, the stream closed"),
                }
            }
        }
    }

    #[tokio::test]
    async fn a_read_holder_cannot_send_a_change() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let reader = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "reader",
            Some(Capability::Read),
        )
        .await;

        let mut local = w.base.clone();
        let body = add_rack(&mut local, reader.account, 1);
        let (status, answer) = w.post_change(&reader, &body, 1).await;
        assert_eq!(status, "403", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 1, "nothing was stored");

        // The same body from someone who may draw is accepted, so the refusal
        // above was the capability and not the body.
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let mut local = w.base.clone();
        let body = add_rack(&mut local, drawer.account, 1);
        let (status, answer) = w.post_change(&drawer, &body, 1).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(answer, b"2\n");
    }

    #[tokio::test]
    async fn a_viewer_shared_through_the_share_panel_cannot_send_a_change_and_nothing_is_saved() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let viewer = a_member_with(&w.pool, &w.ring, &w.estate, "viewer", None).await;
        super::share(w.addr, &w.estate, w.scope, &viewer, "read").await;

        // View opens the design.
        let (status, _) = call(w.addr, &viewer, "GET", &w.root(), b"").await;
        assert_eq!(status, "200");

        let mut local = w.base.clone();
        let body = add_rack(&mut local, viewer.account, 1);
        let (status, answer) = w.post_change(&viewer, &body, 1).await;
        assert_eq!(status, "403", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 1, "no version was added");
        assert!(
            sealed_rows(&w, "design_change").await.is_empty(),
            "no change row was stored"
        );
    }

    #[tokio::test]
    async fn revoking_a_grant_closes_an_open_stream_before_the_next_delivery() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let (reader, grant) =
            a_member_with_revocable_grant(&w.pool, &w.ring, &w.estate, "reader", Capability::Read)
                .await;

        let mut revoked = open_feed(&w, &reader, 1).await;
        let mut steady = open_feed(&w, &w.estate.steward, 1).await;

        let mut local = w.base.clone();
        let first = add_rack(&mut local, drawer.account, 1);
        let (status, _) = w.post_change(&drawer, &first, 1).await;
        assert_eq!(status, "200");
        revoked.change_at(2).await;
        steady.change_at(2).await;

        revoke(&w.pool, &w.ring, &w.estate, &grant).await;

        let second = add_rack(&mut local, drawer.account, 2);
        let (status, _) = w.post_change(&drawer, &second, 2).await;
        assert_eq!(status, "200");

        // The control still hears it; the revoked reader's stream ends
        // without a frame for version 3.
        steady.change_at(3).await;
        loop {
            match revoked.next(Duration::from_secs(10)).await {
                Next::Closed => break,
                Next::Frame(1, v, _) => panic!("a change at {v} reached a revoked reader"),
                Next::Frame(..) => {}
                Next::Quiet => panic!("the revoked reader's stream stayed open"),
            }
        }
    }

    #[tokio::test]
    async fn a_second_mounted_in_for_a_chassis_is_refused_and_stores_nothing() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;

        let first = mount(&mut w.base.clone(), drawer.account, 1, 910);
        let second = mount(&mut w.base.clone(), drawer.account, 2, 911);
        let (status, answer) = w.post_change(&drawer, &first, 1).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        let (status, answer) = w.post_change(&drawer, &second, 2).await;
        assert_eq!(status, "422", "{}", String::from_utf8_lossy(&answer));
        assert!(
            String::from_utf8_lossy(&answer).contains("refused"),
            "{}",
            String::from_utf8_lossy(&answer)
        );
        assert_eq!(w.latest().await, 2, "the refused change took no version");
    }

    #[tokio::test]
    async fn a_retried_batch_returns_the_same_version_and_applies_once() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;

        let mut local = w.base.clone();
        let body = add_rack(&mut local, drawer.account, 1);
        let (status, first) = w.post_change(&drawer, &body, 1).await;
        assert_eq!((status.as_str(), first.as_slice()), ("200", &b"2\n"[..]));
        let (status, again) = w.post_change(&drawer, &body, 1).await;
        assert_eq!((status.as_str(), again.as_slice()), ("200", &b"2\n"[..]));
        assert_eq!(w.latest().await, 2, "the retry took no version of its own");

        // The same batch id with different content is refused, not merged.
        let mut other = w.base.clone();
        other
            .begin_batch(BatchId(u(3_000_000 + 1)), "a different change")
            .unwrap();
        let rack = other
            .insert_node(NodeKind::Rack, u(777), prov_of(7770, drawer.account))
            .unwrap();
        other
            .insert_edge(
                EdgeKind::HasRack,
                u(778),
                node(NodeKind::Premises, PREMISES),
                rack,
                prov_of(7771, drawer.account),
            )
            .unwrap();
        other.end_batch().unwrap();
        let (status, answer) = w.post_change(&drawer, &body_of(&other), 1).await;
        assert_eq!(status, "409", "{}", String::from_utf8_lossy(&answer));

        // One change entry on the chain, and the head holds the rack once.
        let (status, history) =
            call(w.addr, &w.estate.steward, "GET", &w.path("history"), b"").await;
        assert_eq!(status, "200");
        let history = String::from_utf8_lossy(&history);
        assert_eq!(
            history.matches("\"entry_type\":\"change\"").count(),
            1,
            "{history}"
        );
        let head = designs::read_version(
            &w.pool,
            &w.ring,
            w.estate.organisation,
            w.estate.steward.account,
            w.design,
            None,
        )
        .await
        .expect("the head");
        let graph = fathom_workspace::read_plain(&head.payload).expect("reads");
        assert_eq!(
            graph
                .log()
                .iter()
                .filter(|b| b.id == BatchId(u(3_000_001)))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_whole_save_after_live_changes_takes_the_right_version() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;

        let mut local = w.base.clone();
        for n in 1..=2u128 {
            let body = add_rack(&mut local, drawer.account, n);
            let (status, answer) = w.post_change(&drawer, &body, n as i64).await;
            assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
            assert_eq!(answer, format!("{}\n", n + 1).into_bytes());
        }
        assert_eq!(w.latest().await, 3);

        // A save based on the version before the changes is stale.
        let payload = a_plain_face_payload(2);
        let versions = w.path("versions");
        let (status, _, _) = call_full(
            w.addr,
            &drawer,
            "POST",
            &format!("{versions}?base=1"),
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
        )
        .await;
        assert_eq!(status, "409");

        let (status, answer) = call(
            w.addr,
            &drawer,
            "POST",
            &format!("{versions}?base=3"),
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
        )
        .await;
        assert_eq!(status, "200");
        assert_eq!(answer, b"4\n", "the changes took versions 2 and 3");
        assert_eq!(w.latest().await, 4);

        let (status, opened) = call(w.addr, &w.estate.steward, "GET", &w.root(), b"").await;
        assert_eq!(status, "200");
        assert_eq!(opened, payload);

        // The chain still verifies end to end, changes and all.
        let (status, report) = call(
            w.addr,
            &w.estate.steward,
            "GET",
            &w.path("verify?deep=true"),
            b"",
        )
        .await;
        assert_eq!(status, "200");
        let report = String::from_utf8_lossy(&report);
        assert!(report.contains("\"outcome\":\"verified\""), "{report}");
    }

    fn presence_body(view: &str, selected: Option<&str>) -> Vec<u8> {
        match selected {
            Some(id) => format!("{{\"view\":\"{view}\",\"selected\":\"{id}\"}}"),
            None => format!("{{\"view\":\"{view}\",\"selected\":null}}"),
        }
        .into_bytes()
    }

    #[tokio::test]
    async fn presence_and_author_frames_follow_the_wire() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let reader = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "reader",
            Some(Capability::Read),
        )
        .await;

        let mut steward_feed = open_feed(&w, &w.estate.steward, 1).await;
        let mut drawer_feed = open_feed(&w, &drawer, 1).await;
        let mut reader_feed = open_feed(&w, &reader, 1).await;
        let rack = format!("rack:{}", u(RACK).encode());
        for (who, body) in [
            (&w.estate.steward, presence_body("canvas", None)),
            (&drawer, presence_body("canvas", Some(&rack))),
            (&reader, presence_body("inventory", None)),
        ] {
            let (status, answer) = call(w.addr, who, "POST", &w.path("presence"), &body).await;
            assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        }

        // The steward is told of itself and of the drawer, in its own view, with
        // what the drawer has selected; never of the reader, in another view.
        let mut told = String::new();
        for _ in 0..8 {
            if let Next::Frame(3, _, json) = steward_feed.next(Duration::from_secs(10)).await {
                told = String::from_utf8_lossy(&json).into_owned();
                if told.contains("\"others\":[{") {
                    break;
                }
            }
        }
        assert!(
            told.contains("\"self\":{\"account\":")
                && told.contains("\"initials\":\"ST\",\"name\":\"steward\"}"),
            "{told}"
        );
        assert!(
            told.contains(&format!(
                "\"initials\":\"DR\",\"name\":\"drawer\",\"selected\":\"{rack}\""
            )),
            "{told}"
        );
        assert!(!told.contains("reader"), "{told}");

        // A change: the author is named once, before the change, and not again.
        let mut local = w.base.clone();
        let (status, _) = w
            .post_change(&drawer, &add_rack(&mut local, drawer.account, 1), 1)
            .await;
        assert_eq!(status, "200");
        let (status, _) = w
            .post_change(&drawer, &add_rack(&mut local, drawer.account, 2), 2)
            .await;
        assert_eq!(status, "200");
        for feed in [&mut steward_feed, &mut reader_feed, &mut drawer_feed] {
            feed.change_at(2).await;
            feed.change_at(3).await;
            let authors: Vec<String> = feed
                .passed
                .iter()
                .filter(|(k, _)| *k == 6)
                .map(|(_, j)| String::from_utf8_lossy(j).into_owned())
                .collect();
            assert_eq!(authors.len(), 1, "{authors:?}");
            assert!(
                authors[0].contains(&format!("\"account\":\"{}\"", drawer.account))
                    && authors[0].contains("\"initials\":\"DR\",\"name\":\"drawer\"}"),
                "{authors:?}"
            );
        }

        // A stream that opens behind is told the author of what it replays.
        let mut late = open_feed(&w, &w.estate.steward, 1).await;
        late.change_at(2).await;
        assert_eq!(late.passed.iter().filter(|(k, _)| *k == 6).count(), 1);
    }

    #[tokio::test]
    async fn a_presence_body_that_is_not_the_shape_is_refused() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let reader = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "reader",
            Some(Capability::Read),
        )
        .await;
        let long = format!(
            "{{\"view\":\"canvas\",\"selected\":null,\"pad\":\"{}\"}}",
            "x".repeat(300)
        );
        let bad: [&[u8]; 8] = [
            b"canvas",
            b"{}",
            br#"{"view":"elevation","selected":null}"#,
            br#"{"view":"canvas","selected":"nope"}"#,
            br#"{"view":"canvas","selected":"01HF7YAT00000000000000000C"}"#,
            br#"{"view":"canvas","selected":null,"x":1}"#,
            b"",
            long.as_bytes(),
        ];
        for body in bad {
            let (status, _) = call(w.addr, &reader, "POST", &w.path("presence"), body).await;
            assert_eq!(status, "400", "{}", String::from_utf8_lossy(body));
        }
        let (status, _) = call(
            w.addr,
            &reader,
            "POST",
            &w.path("presence"),
            &presence_body("inventory", None),
        )
        .await;
        assert_eq!(status, "200");
    }

    /// The next presence frame on `feed` that satisfies `want`, within a few frames.
    async fn presence_where(feed: &mut Feed, want: impl Fn(&str) -> bool) -> Option<String> {
        for _ in 0..12 {
            match feed.next(Duration::from_secs(3)).await {
                Next::Frame(3, _, json) => {
                    let json = String::from_utf8_lossy(&json).into_owned();
                    if want(&json) {
                        return Some(json);
                    }
                }
                Next::Frame(..) => {}
                Next::Quiet | Next::Closed => return None,
            }
        }
        None
    }

    #[tokio::test]
    async fn a_pointer_is_relayed_to_others_on_the_canvas_and_to_nobody_else() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let reader = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "reader",
            Some(Capability::Read),
        )
        .await;

        let mut steward_feed = open_feed(&w, &w.estate.steward, 1).await;
        let mut drawer_feed = open_feed(&w, &drawer, 1).await;
        let mut reader_feed = open_feed(&w, &reader, 1).await;
        for (who, view) in [
            (&w.estate.steward, "canvas"),
            (&drawer, "canvas"),
            (&reader, "inventory"),
        ] {
            let body = presence_body(view, None);
            let (status, _) = call(w.addr, who, "POST", &w.path("presence"), &body).await;
            assert_eq!(status, "200");
        }
        let point = br#"{"pointer":{"x":120.5,"y":-40}}"#;
        let (status, answer) = call(w.addr, &drawer, "POST", &w.path("pointer"), point).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));

        let told = presence_where(&mut steward_feed, |j| j.contains("\"pointer\"")).await;
        let told = told.expect("the steward is told of the drawer's pointer");
        assert!(
            told.contains(
                "\"name\":\"drawer\",\"selected\":null,\"pointer\":{\"x\":120.5,\"y\":-40.0}}"
            ),
            "{told}"
        );
        // Not the person's own, and not another view.
        assert!(
            presence_where(&mut drawer_feed, |j| j.contains("\"pointer\""))
                .await
                .is_none()
        );
        assert!(
            presence_where(&mut reader_feed, |j| j.contains("\"pointer\""))
                .await
                .is_none()
        );

        // It leaves when the person says so.
        let gone = br#"{"pointer":null}"#;
        let (status, _) = call(w.addr, &drawer, "POST", &w.path("pointer"), gone).await;
        assert_eq!(status, "200");
        let told = presence_where(&mut steward_feed, |j| {
            j.contains("\"name\":\"drawer\"") && !j.contains("\"pointer\"")
        })
        .await;
        assert!(told.is_some(), "the pointer was cleared for the steward");
    }

    #[tokio::test]
    async fn a_pointer_that_is_not_the_shape_or_not_allowed_is_refused() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let reader = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "reader",
            Some(Capability::Read),
        )
        .await;
        let outsider = a_member_with(&w.pool, &w.ring, &w.estate, "outsider", None).await;
        let long = format!(
            "{{\"pointer\":{{\"x\":1,\"y\":2}},\"pad\":\"{}\"}}",
            "x".repeat(200)
        );
        let bad: [&[u8]; 9] = [
            b"",
            b"{}",
            br#"{"pointer":{"x":1}}"#,
            br#"{"pointer":{"x":1,"y":2,"z":3}}"#,
            br#"{"pointer":{"x":1e9,"y":2}}"#,
            br#"{"pointer":{"x":99999999,"y":2}}"#,
            br#"{"pointer":{"x":"1","y":2}}"#,
            br#"{"view":"canvas","pointer":{"x":1,"y":2}}"#,
            long.as_bytes(),
        ];
        for body in bad {
            let (status, _) = call(w.addr, &reader, "POST", &w.path("pointer"), body).await;
            assert_eq!(status, "400", "{}", String::from_utf8_lossy(body));
        }
        let good = br#"{"pointer":{"x":1,"y":2}}"#;
        let (status, _) = call(w.addr, &reader, "POST", &w.path("pointer"), good).await;
        assert_eq!(status, "200", "a reader may point");
        // Someone with no access to the design is refused like any other call.
        let (status, _) = call(w.addr, &outsider, "POST", &w.path("pointer"), good).await;
        assert_eq!(status, "403");
    }

    /// Rows of `table` for the design, as `(version, key_epoch)`, read in a
    /// tenant context.
    async fn sealed_rows(w: &World, table: &str) -> Vec<(i64, i32)> {
        let mut client = w.pool.get().await.expect("connection");
        let tx = client.transaction().await.expect("begin");
        repo::open_tenant_context(&tx, w.estate.organisation, w.estate.steward.account)
            .await
            .expect("tenant context");
        let rows = tx
            .query(
                &format!(
                    "SELECT design_version, key_epoch FROM {table} \
                      WHERE design_id = $1 ORDER BY design_version"
                ),
                &[&w.design.to_string()],
            )
            .await
            .expect("rows");
        rows.iter().map(|r| (r.get(0), r.get(1))).collect()
    }

    #[tokio::test]
    async fn a_checkpoint_is_written_when_the_last_stream_closes_and_rotation_covers_it() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;

        let mut local = w.base.clone();
        for n in 1..=2u128 {
            let body = add_rack(&mut local, drawer.account, n);
            let (status, _) = w.post_change(&drawer, &body, n as i64).await;
            assert_eq!(status, "200");
        }
        assert!(sealed_rows(&w, "design_checkpoint").await.is_empty());

        // Open a stream and drop it: the last one closing writes a checkpoint.
        let feed = open_feed(&w, &drawer, 3).await;
        drop(feed);
        let mut found = Vec::new();
        for _ in 0..50 {
            found = sealed_rows(&w, "design_checkpoint").await;
            if !found.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(
            found,
            vec![(3, 1)],
            "a checkpoint at the head, under the first key"
        );

        // Open reads the checkpoint (and any changes after it); the bytes are
        // what replaying every change from version 1 gives.
        let (status, before) = call(w.addr, &w.estate.steward, "GET", &w.root(), b"").await;
        assert_eq!(status, "200");
        assert_eq!(
            before,
            fathom_workspace::write_plain(&local).expect("writes")
        );

        // Rotation re-encrypts whole saves, changes and checkpoints.
        let report = designs::rotate_design(
            &w.pool,
            &w.ring,
            w.estate.organisation,
            w.estate.steward.account,
            w.design,
            "test rotation",
        )
        .await
        .expect("rotates");
        assert_eq!(report.versions_reencrypted, 3);
        assert_eq!(report.checkpoints_reencrypted, 1);
        assert_eq!(sealed_rows(&w, "design_change").await, vec![(2, 2), (3, 2)]);
        assert_eq!(sealed_rows(&w, "design_checkpoint").await, vec![(3, 2)]);

        let (status, after) = call(w.addr, &w.estate.steward, "GET", &w.root(), b"").await;
        assert_eq!(status, "200");
        assert_eq!(after, before, "the same design after the key changed");
        let (status, report) = call(
            w.addr,
            &w.estate.steward,
            "GET",
            &w.path("verify?deep=true"),
            b"",
        )
        .await;
        assert_eq!(status, "200");
        let report = String::from_utf8_lossy(&report);
        assert!(report.contains("\"outcome\":\"verified\""), "{report}");

        // A past version replays to what it was.
        let (status, v2) = call(
            w.addr,
            &w.estate.steward,
            "GET",
            &format!("{}?version=2", w.root()),
            b"",
        )
        .await;
        assert_eq!(status, "200");
        let graph = fathom_workspace::read_plain(&v2).expect("reads");
        assert_eq!(graph.log().len(), 2, "the base and the first change");
    }

    /// Like [`add_rack`], with ids far enough apart for hundreds of racks.
    fn add_one_of_many(local: &mut Graph, by: AccountId, n: u128) -> Vec<u8> {
        local
            .begin_batch(BatchId(u(30_000_000 + n)), "add a rack")
            .unwrap();
        let rack = local
            .insert_node(
                NodeKind::Rack,
                u(10_000_000 + n),
                prov_of(100_000 + 10 * n, by),
            )
            .unwrap();
        local
            .insert_edge(
                EdgeKind::HasRack,
                u(20_000_000 + n),
                node(NodeKind::Premises, PREMISES),
                rack,
                prov_of(100_001 + 10 * n, by),
            )
            .unwrap();
        local.end_batch().unwrap();
        body_of(local)
    }

    /// Undo of [`add_one_of_many`]'s batch `target`, made by `by`: its rack and edge tombstoned.
    fn undo_rack(local: &mut Graph, by: AccountId, n: u128, target: u128) -> Vec<u8> {
        local
            .begin_batch(BatchId(u(5_000_000 + n)), "undo add a rack")
            .unwrap();
        local
            .set_batch_reverses(BatchId(u(30_000_000 + target)))
            .unwrap();
        let actor = Actor::User(UserId(by.0));
        let at = Timestamp(AT + 9_000_000 + n as u64);
        let edge = EdgeId {
            kind: EdgeKind::HasRack,
            ulid: u(20_000_000 + target),
        };
        local.tombstone(edge.into(), at, actor).unwrap();
        local
            .tombstone(node(NodeKind::Rack, 10_000_000 + target).into(), at, actor)
            .unwrap();
        local.end_batch().unwrap();
        let change = fathom_workspace::Change {
            batch: local.log().last().unwrap().clone(),
            provenance: Vec::new(),
            values: Vec::new(),
        };
        save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &fathom_workspace::write_change(&change),
        )
    }

    /// Slimmer saves (r53): past `KEEP_BATCHES` changes a checkpoint holds only the newest
    /// ones, verify still checks it against the whole chain, and Undo reaches only what is held.
    #[tokio::test]
    async fn a_checkpoint_keeps_the_newest_changes_and_still_verifies() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let mut drawers = Vec::new();
        for name in ["d0", "d1", "d2", "d3", "d4", "d5"] {
            drawers.push(
                a_member_with(&w.pool, &w.ring, &w.estate, name, Some(Capability::Draw)).await,
            );
        }
        let total = fathom_workspace::KEEP_BATCHES as u128 + 120;
        let mut local = w.base.clone();
        for n in 1..=total {
            let who = &drawers[(n % 6) as usize];
            let body = add_one_of_many(&mut local, who.account, n);
            // Six accounts, each under the per-account change rate.
            tokio::time::sleep(Duration::from_millis(9)).await;
            let (status, answer) = w.post_change(who, &body, n as i64).await;
            assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        }

        let (status, face) = call(w.addr, &w.estate.steward, "GET", &w.root(), b"").await;
        assert_eq!(status, "200");
        let open = fathom_workspace::read_plain(&face).expect("reads");
        let held = open.log().len();
        assert!(
            held < total as usize + 1 && held <= fathom_workspace::KEEP_BATCHES + 100,
            "the design opens holding {held} changes"
        );
        assert_eq!(
            open.log().last(),
            local.log().last(),
            "the newest change is there"
        );
        // What the design says is what every change gave.
        assert_eq!(
            open.to_snapshot().unwrap().nodes,
            local.to_snapshot().unwrap().nodes
        );
        assert!(face.len() < fathom_workspace::write_plain(&local).unwrap().len());

        let (status, report) = call(
            w.addr,
            &w.estate.steward,
            "GET",
            &w.path("verify?deep=true"),
            b"",
        )
        .await;
        assert_eq!(status, "200");
        let report = String::from_utf8_lossy(&report);
        assert!(report.contains("\"outcome\":\"verified\""), "{report}");

        // Undo of the first change is refused: no save holds it any more.
        let first = &drawers[1];
        let body = undo_rack(&mut local.clone(), first.account, 1, 1);
        let (status, answer) = w.post_change(first, &body, total as i64 + 1).await;
        assert_ne!(status, "200");
        assert!(
            String::from_utf8_lossy(&answer).contains("does not hold"),
            "{}",
            String::from_utf8_lossy(&answer)
        );
        // Undo of the newest goes through.
        let newest = &drawers[(total % 6) as usize];
        let body = undo_rack(&mut local, newest.account, 2, total);
        let (status, answer) = w.post_change(newest, &body, total as i64 + 1).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
    }

    /// Sign-off d49: a Steward puts back a colleague's change as a new change naming whose it
    /// reverses; a drawer cannot, and the design still replays and verifies afterwards.
    #[tokio::test]
    async fn a_steward_puts_back_a_colleagues_change_and_a_drawer_cannot() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let alice =
            a_member_with(&w.pool, &w.ring, &w.estate, "alice", Some(Capability::Draw)).await;
        let bob = a_member_with(&w.pool, &w.ring, &w.estate, "bob", Some(Capability::Draw)).await;
        let mut local = w.base.clone();
        let body = add_one_of_many(&mut local, alice.account, 1);
        let (status, answer) = w.post_change(&alice, &body, 1).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));

        // Bob holds Draw but is no Steward: putting back Alice's change is refused by name.
        let body = undo_rack(&mut local.clone(), bob.account, 1, 1);
        let (status, answer) = w.post_change(&bob, &body, 2).await;
        assert_ne!(status, "200");
        assert!(
            String::from_utf8_lossy(&answer).contains("another person made"),
            "{}",
            String::from_utf8_lossy(&answer)
        );

        // The Steward can, and the change names the batch it reverses.
        let steward = &w.estate.steward;
        let body = undo_rack(&mut local, steward.account, 2, 1);
        let (status, answer) = w.post_change(steward, &body, 2).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        let (status, face) = call(w.addr, steward, "GET", &w.root(), b"").await;
        assert_eq!(status, "200");
        let open = fathom_workspace::read_plain(&face).expect("reads");
        assert_eq!(
            open.log().last().and_then(|b| b.reverses),
            Some(BatchId(u(30_000_001)))
        );
        assert_eq!(
            open.nodes_of_kind(NodeKind::Rack)
                .filter(|r| r.absent_since.is_none())
                .count(),
            local
                .nodes_of_kind(NodeKind::Rack)
                .filter(|r| r.absent_since.is_none())
                .count(),
            "the rack is gone again"
        );
        let (status, report) = call(w.addr, steward, "GET", &w.path("verify?deep=true"), b"").await;
        assert_eq!(status, "200");
        let report = String::from_utf8_lossy(&report);
        assert!(report.contains("\"outcome\":\"verified\""), "{report}");
    }

    /// Sign-off d49: a folder's Steward hides the trail from view-only readers; a drawer still
    /// sees it, and only a Steward may set the rule.
    #[tokio::test]
    async fn a_folder_can_hide_the_trail_from_view_only_readers() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let viewer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "viewer",
            Some(Capability::Read),
        )
        .await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let rule = format!(
            "/organisations/{}/scopes/{}/trail-reading",
            w.estate.organisation, w.scope
        );
        let hidden = |headers: &str| {
            headers
                .to_ascii_lowercase()
                .contains("fathom-trail: hidden")
        };

        let (_, headers, _) = call_full(w.addr, &viewer, "GET", &w.root(), b"").await;
        assert!(!hidden(&headers), "shown by default");

        let (status, _) = call(w.addr, &drawer, "POST", &rule, b"{\"drawAndUp\":true}\n").await;
        assert_eq!(status, "403");
        let (status, body) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &rule,
            b"{\"drawAndUp\":true}\n",
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        assert!(String::from_utf8_lossy(&body).contains("\"changed\":true"));

        let (status, headers, _) = call_full(w.addr, &viewer, "GET", &w.root(), b"").await;
        assert_eq!(status, "200");
        assert!(hidden(&headers), "{headers}");
        let (_, headers, _) = call_full(w.addr, &drawer, "GET", &w.root(), b"").await;
        assert!(!hidden(&headers));

        let (status, body) = call(w.addr, &w.estate.steward, "GET", &rule, b"").await;
        assert_eq!(status, "200");
        assert!(String::from_utf8_lossy(&body).contains("\"drawAndUp\":true"));
        let all = format!("/organisations/{}/trail-reading", w.estate.organisation);
        let (status, body) = call(w.addr, &viewer, "GET", &all, b"").await;
        assert_eq!(status, "200");
        assert!(String::from_utf8_lossy(&body).contains(&w.scope.to_string()));
        let (status, _) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &rule,
            b"{\"drawAndUp\":false}\n",
        )
        .await;
        assert_eq!(status, "200");
        let (_, headers, _) = call_full(w.addr, &viewer, "GET", &w.root(), b"").await;
        assert!(!hidden(&headers));
    }

    /// Open a stream on a session the test keeps hold of.
    async fn open_feed_on(w: &World, who: &Person, session: &LiveSession) -> Feed {
        let path = w.path("live?since=1");
        let headers = sign_with(w.addr, session, "GET", &path, b"", 1).await;
        let _ = who;
        connect_feed(w, &path, &headers).await
    }

    /// After `ended`, a drawer's change must not reach the reader's stream, which
    /// must close; a control stream still hears it.
    async fn assert_closed_before_delivery(w: &World, mut ended: Feed) {
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let mut control = open_feed(w, &w.estate.steward, 1).await;
        let mut local = w.base.clone();
        let body = add_rack(&mut local, drawer.account, 1);
        let (status, _) = w.post_change(&drawer, &body, 1).await;
        assert_eq!(status, "200");
        control.change_at(2).await;
        loop {
            match ended.next(Duration::from_secs(10)).await {
                Next::Closed => return,
                Next::Frame(1, v, _) => panic!("a change at {v} reached an ended session"),
                Next::Frame(..) => {}
                Next::Quiet => panic!("the stream stayed open"),
            }
        }
    }

    #[tokio::test]
    async fn signing_out_closes_the_stream_before_the_next_delivery() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let reader = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "reader",
            Some(Capability::Read),
        )
        .await;
        let session = sign_in_session(w.addr, &reader).await;
        let feed = open_feed_on(&w, &reader, &session).await;

        let headers = sign_with(w.addr, &session, "DELETE", "/session", b"", 2).await;
        let (status, head, _) = raw_request_full(w.addr, "DELETE", "/session", &headers, b"").await;
        assert_eq!(status, "200", "sign-out");
        // Owner, 2026-10-12: sign-out also clears the browser's cache.
        assert!(
            head.to_ascii_lowercase()
                .contains("clear-site-data: \"cache\""),
            "sign-out must answer Clear-Site-Data: \"cache\":\n{head}"
        );

        assert_closed_before_delivery(&w, feed).await;
    }

    #[tokio::test]
    async fn disabling_the_account_closes_the_stream_before_the_next_delivery() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let reader = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "reader",
            Some(Capability::Read),
        )
        .await;
        let session = sign_in_session(w.addr, &reader).await;
        let feed = open_feed_on(&w, &reader, &session).await;

        store(&w.pool, Arc::clone(&w.ring))
            .await
            .set_account_disabled(&reader.account.to_string(), true)
            .await
            .expect("disable the account");

        assert_closed_before_delivery(&w, feed).await;
    }

    /// ADR-0044 Rule 2 at the server: a capture read as a platform whose engine, as this design
    /// is served it, names no secret is refused at the write, by the change route and by a whole
    /// save, as the browser refuses the paste. An image whose Arista engine lost its
    /// `secrets.yaml` stands in for an operator's engine that names none; a capture read as any
    /// other platform is stored as before.
    #[tokio::test]
    async fn a_capture_read_as_a_platform_that_names_no_secret_is_refused_at_the_write() {
        let pool = support::isolated_deployment("unproven_capture").await;
        let ctx = {
            let at = support::corpus_copy("unproven_capture");
            std::fs::remove_file(at.join("corpus/dict/eos/secrets.yaml"))
                .expect("the EOS secrets file moved; update this test");
            let tree =
                fathom_schema::SchemaTree::load(&repo_root().join("schema")).expect("schema");
            let (ctx, _) = fathom_server::engines::EngineContext::load(&at, &tree)
                .expect("the altered image builds");
            let _ = std::fs::remove_dir_all(&at);
            Arc::new(ctx)
        };
        {
            let client = pool.get().await.unwrap();
            let deployment = chains::register_deployment(&**client).await.unwrap();
            drop(client);
            fathom_server::engines::seed_on_start(&pool, &ring(), &deployment, &ctx)
                .await
                .expect("the altered image's engines are installed");
        }
        let w = world_with(pool, Some(ctx)).await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let capture_read_as = |platform: &str, n: u128| {
            let mut local = w.base.clone();
            let capture = node(NodeKind::Capture, 700 + n);
            local
                .begin_batch(BatchId(u(7_000_000 + n)), "paste")
                .unwrap();
            local
                .insert_node(
                    NodeKind::Capture,
                    capture.ulid,
                    prov_of(10 * n, drawer.account),
                )
                .unwrap();
            local
                .set_field(
                    capture.into(),
                    CaptureField::Text.key(),
                    fathom_ir::scalar::Text("hostname sw1\n".into()),
                    prov_of(10 * n + 1, drawer.account),
                )
                .unwrap();
            local
                .set_field(
                    capture.into(),
                    CaptureField::Platform.key(),
                    fathom_ir::scalar::PlatformId(platform.into()),
                    prov_of(10 * n + 2, drawer.account),
                )
                .unwrap();
            local.end_batch().unwrap();
            local
        };

        let (status, answer) = w
            .post_change(&drawer, &body_with_values(&capture_read_as("eos", 1)), 1)
            .await;
        let answer = String::from_utf8_lossy(&answer);
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("declares no secrets"), "{answer}");
        assert_eq!(w.latest().await, 1, "nothing was stored");

        let save = save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &fathom_workspace::write_plain(&capture_read_as("eos", 2)).expect("writes"),
        );
        let (status, answer) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &w.path("versions?base=1"),
            &save,
        )
        .await;
        let answer = String::from_utf8_lossy(&answer);
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("declares no secrets"), "{answer}");
        assert_eq!(w.latest().await, 1, "nothing was stored");

        let (status, answer) = w
            .post_change(
                &drawer,
                &body_with_values(&capture_read_as("junos-srx", 3)),
                1,
            )
            .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 2);
    }

    #[tokio::test]
    async fn the_change_route_refuses_a_real_length_secret_even_if_it_is_overwritten() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;

        // Real-length device secrets, on the lines a device prints them
        // (CLAUDE.md rule 2): a type-5 hash and a Junos SHA-512 crypt.
        let secrets = [
            "enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0",
            "set system root-authentication encrypted-password \"$6$9aZ0Cq3o$Qo1fJ0mH1jXy2x6E3C8kP5W7vNnR4tY1uB0sD2gHfL9aKjM3pQwErTyUiOp5AsDfGhJkLzXcVbNm1QwErTyUiOpAsDfGh.\"",
        ];
        for (i, secret) in secrets.into_iter().enumerate() {
            for overwrite in [false, true] {
                let n = 100 + 2 * i as u128 + u128::from(overwrite);
                let mut local = w.base.clone();
                let capture = node(NodeKind::Capture, 500 + n);
                local
                    .begin_batch(BatchId(u(6_000_000 + n)), "paste")
                    .unwrap();
                local
                    .insert_node(
                        NodeKind::Capture,
                        capture.ulid,
                        prov_of(10 * n, drawer.account),
                    )
                    .unwrap();
                local
                    .set_field(
                        capture.into(),
                        CaptureField::Text.key(),
                        fathom_ir::scalar::Text(secret.into()),
                        prov_of(10 * n + 1, drawer.account),
                    )
                    .unwrap();
                if overwrite {
                    local
                        .set_field(
                            capture.into(),
                            CaptureField::Text.key(),
                            fathom_ir::scalar::Text("interfaces { }".into()),
                            prov_of(10 * n + 2, drawer.account),
                        )
                        .unwrap();
                }
                local.end_batch().unwrap();
                let body = body_with_values(&local);
                let (status, answer) = w.post_change(&drawer, &body, 1).await;
                let answer = String::from_utf8_lossy(&answer);
                assert_eq!(status, "422", "{secret}: {answer}");
                assert!(answer.contains("credential"), "{answer}");
            }
        }
        assert_eq!(w.latest().await, 1, "nothing was stored");

        // A whole save may not carry the secret in a field's history either.
        let mut g = w.base.clone();
        let capture = node(NodeKind::Capture, 900);
        g.begin_batch(BatchId(u(6_100_000)), "paste").unwrap();
        g.insert_node(
            NodeKind::Capture,
            capture.ulid,
            prov_of(9000, drawer.account),
        )
        .unwrap();
        for (n, text) in [(9001, secrets[0]), (9002, "interfaces { }")] {
            g.set_field(
                capture.into(),
                CaptureField::Text.key(),
                fathom_ir::scalar::Text(text.into()),
                prov_of(n, drawer.account),
            )
            .unwrap();
        }
        g.end_batch().unwrap();
        let save = save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &fathom_workspace::write_plain(&g).expect("writes"),
        );
        let (status, answer) =
            call(w.addr, &drawer, "POST", &w.path("versions?base=1"), &save).await;
        assert_eq!(status, "422", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 1);
    }

    /// ADR-0101 §3: a drawn face's marks are bounded and plain however the design is written. A
    /// change and a whole save each meet the one check: bidi-override text, 65 corners out past
    /// 5000 mm, a place past 5000 mm, and 257 marks on one box are all refused, and nothing is kept.
    #[tokio::test]
    async fn a_face_mark_out_of_bounds_is_refused_by_a_change_and_by_a_whole_save() {
        use fathom_ir::generated::ir_types::FaceMarkField;
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let drawer = a_member_with(
            &w.pool,
            &w.ring,
            &w.estate,
            "drawer",
            Some(Capability::Draw),
        )
        .await;
        let far = vec!["9999,9999"; 65].join(" ");
        // (why, how many marks, the words, the corners, x_mm)
        type Bad<'a> = (&'a str, usize, Option<&'a str>, Option<&'a str>, u32);
        let bad: [Bad; 4] = [
            ("text", 1, Some("PSU\u{202e}1"), None, 0),
            ("points", 1, None, Some(far.as_str()), 0),
            ("place", 1, None, None, 9999),
            ("count", 257, None, None, 0),
        ];
        for (k, (why, marks, text, points, x_mm)) in bad.into_iter().enumerate() {
            let n = 7_000 + 1_000 * k as u128;
            let mut g = w.base.clone();
            g.begin_batch(BatchId(u(6_200_000 + n)), "draw").unwrap();
            let chassis = node(NodeKind::Chassis, n);
            g.insert_node(NodeKind::Chassis, chassis.ulid, prov_of(n, drawer.account))
                .unwrap();
            for i in 0..marks as u128 {
                let mark = node(NodeKind::FaceMark, n + 1 + i);
                g.insert_node(
                    NodeKind::FaceMark,
                    mark.ulid,
                    prov_of(10 * (n + 1 + i), drawer.account),
                )
                .unwrap();
                g.insert_edge(
                    EdgeKind::HasMark,
                    u(20 * (n + 1 + i)),
                    chassis,
                    mark,
                    prov_of(10 * (n + 1 + i) + 1, drawer.account),
                )
                .unwrap();
                g.set_field(
                    mark.into(),
                    FaceMarkField::XMm.key(),
                    x_mm,
                    prov_of(10 * (n + 1 + i) + 2, drawer.account),
                )
                .unwrap();
                if i == 0 {
                    if let Some(t) = text {
                        g.set_field(
                            mark.into(),
                            FaceMarkField::Text.key(),
                            fathom_ir::scalar::Text(t.into()),
                            prov_of(10 * (n + 1) + 3, drawer.account),
                        )
                        .unwrap();
                    }
                    if let Some(p) = points {
                        g.set_field(
                            mark.into(),
                            FaceMarkField::Points.key(),
                            fathom_ir::scalar::Text(p.into()),
                            prov_of(10 * (n + 1) + 4, drawer.account),
                        )
                        .unwrap();
                    }
                }
            }
            g.end_batch().unwrap();

            let (status, answer) = w.post_change(&drawer, &body_with_values(&g), 1).await;
            assert_eq!(
                status,
                "422",
                "change, {why}: {}",
                String::from_utf8_lossy(&answer)
            );
            let save = save_body(
                CURRENT_SCHEMA_WIRE_VERSION,
                &fathom_workspace::write_plain(&g).expect("writes"),
            );
            let (status, answer) =
                call(w.addr, &drawer, "POST", &w.path("versions?base=1"), &save).await;
            assert_eq!(
                status,
                "422",
                "whole save, {why}: {}",
                String::from_utf8_lossy(&answer)
            );
        }
        assert_eq!(w.latest().await, 1, "nothing was stored");
    }

    /// A change that adds a WifiNetwork named `ssid` (plus whatever `more` adds), as a browser
    /// sends it: batch `n`, ids and provenance drawn from `n`.
    fn wifi_change(w: &World, n: u128, ssid: &str, more: impl FnOnce(&mut Graph, u128)) -> Vec<u8> {
        let by = w.estate.steward.account;
        let mut local = w.base.clone();
        local
            .begin_batch(BatchId(u(7_000_000 + n)), "wifi")
            .unwrap();
        let net = local
            .insert_node(NodeKind::WifiNetwork, u(700 + n), prov_of(100 * n, by))
            .unwrap();
        local
            .set_field(
                net.into(),
                WifiNetworkField::Ssid.key(),
                scalar::Text(ssid.into()),
                prov_of(100 * n + 1, by),
            )
            .unwrap();
        more(&mut local, n);
        local.end_batch().unwrap();
        body_with_values(&local)
    }

    #[tokio::test]
    async fn the_change_route_refuses_an_ssid_over_32_octets_and_keeps_one_of_exactly_32() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let steward = &w.estate.steward;

        // 33 octets of ASCII.
        let (status, answer) = w
            .post_change(steward, &wifi_change(&w, 1, &"a".repeat(33), |_, _| {}), 1)
            .await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(
            answer.contains("at most 32 octets") && answer.contains("this one is 33"),
            "{answer}"
        );
        // 11 characters, 33 octets: short to the eye, still refused.
        let (status, answer) = w
            .post_change(steward, &wifi_change(&w, 2, &"€".repeat(11), |_, _| {}), 1)
            .await;
        assert_eq!(status, "422", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 1, "nothing was stored");

        // 16 x "é" is 32 octets.
        let (status, answer) = w
            .post_change(steward, &wifi_change(&w, 3, &"é".repeat(16), |_, _| {}), 1)
            .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 2);
    }

    #[tokio::test]
    async fn the_change_route_lists_every_refusal_of_a_change() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let by = w.estate.steward.account;
        let body = wifi_change(&w, 4, "  ", |local, n| {
            let host = local
                .insert_node(NodeKind::Hostname, u(800 + n), prov_of(100 * n + 2, by))
                .unwrap();
            local
                .set_field(
                    host.into(),
                    HostnameField::Name.key(),
                    scalar::Fqdn("localhost".into()),
                    prov_of(100 * n + 3, by),
                )
                .unwrap();
            let dns = local
                .insert_node(NodeKind::DnsServer, u(810 + n), prov_of(100 * n + 4, by))
                .unwrap();
            local
                .insert_edge(
                    EdgeKind::Forwards,
                    u(820 + n),
                    dns,
                    dns,
                    prov_of(100 * n + 5, by),
                )
                .unwrap();
        });
        let (status, answer) = w.post_change(&w.estate.steward, &body, 1).await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("must not be blank"), "{answer}");
        assert!(answer.contains("a single label"), "{answer}");
        assert!(answer.contains("cannot forward to itself"), "{answer}");
        assert_eq!(w.latest().await, 1);
    }

    /// The rules over the design after a change (a hostname needs an anchor, a Site holds one
    /// hostname of a name) are the server's too, on the change route and on a whole save.
    #[tokio::test]
    async fn the_change_route_holds_a_hostname_to_an_anchor_and_a_name_to_one_per_site() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let by = w.estate.steward.account;
        let device = node(NodeKind::Device, DEVICE);
        // A change on top of `base` that adds a hostname `name` to `site` (a new Site when `None`),
        // answered by the device when `anchored`; batch `n`.
        let add = |base: &Graph, n: u128, site: Option<NodeId>, name: &str, anchored: bool| {
            let mut g = base.clone();
            g.begin_batch(BatchId(u(7_300_000 + n)), "hostname")
                .unwrap();
            let site = site.unwrap_or_else(|| {
                g.insert_node(NodeKind::Site, u(1_300 + n), prov_of(130 * n, by))
                    .unwrap()
            });
            let host = g
                .insert_node(NodeKind::Hostname, u(1_400 + n), prov_of(130 * n + 1, by))
                .unwrap();
            g.set_field(
                host.into(),
                HostnameField::Name.key(),
                scalar::Fqdn(name.into()),
                prov_of(130 * n + 2, by),
            )
            .unwrap();
            g.insert_edge(
                EdgeKind::HasHostname,
                u(1_500 + n),
                site,
                host,
                prov_of(130 * n + 3, by),
            )
            .unwrap();
            if anchored {
                g.insert_edge(
                    EdgeKind::ServedBy,
                    u(1_600 + n),
                    host,
                    device,
                    prov_of(130 * n + 4, by),
                )
                .unwrap();
            }
            g.end_batch().unwrap();
            (g, site)
        };

        // Nothing answers it: refused in the guard's words, and nothing stored.
        let (bare, _) = add(&w.base, 1, None, "photos.example.net", false);
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&bare), 1)
            .await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("Say what answers this name"), "{answer}");
        assert_eq!(w.latest().await, 1);

        // Answered by the device: kept.
        let (first, site) = add(&w.base, 2, None, "photos.example.net", true);
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&first), 1)
            .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 2);

        // The same name on the same Site is refused, and another name there is kept.
        let (twin, _) = add(&first, 3, Some(site), "photos.example.net", true);
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&twin), 2)
            .await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("already has a hostname"), "{answer}");
        assert_eq!(w.latest().await, 2);

        // The same two, saved whole over the head: refused the same way.
        let (status, answer) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &w.path("versions?base=2"),
            &save_body(
                CURRENT_SCHEMA_WIRE_VERSION,
                &fathom_workspace::write_plain(&twin).expect("writes"),
            ),
        )
        .await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("already has a hostname"), "{answer}");
        assert_eq!(w.latest().await, 2);

        let (other, _) = add(&first, 4, Some(site), "nas.example.net", true);
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&other), 2)
            .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 3);
    }

    /// MOD-12: the rules over a DNS design are the server's too, on the change route: a box runs one
    /// server of each software, a Site holds one zone of a name, a server forwards to another once
    /// for each domain, and a server cannot forward to itself.
    #[tokio::test]
    async fn the_change_route_holds_dns_to_one_server_per_software_and_one_zone_per_name() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let by = w.estate.steward.account;
        let device = node(NodeKind::Device, DEVICE);
        // A change on top of `base`, batch `n`, that adds a DNS server of `software` on the device
        // (the id `1_700 + n`), then whatever `more` adds.
        let add_server =
            |base: &Graph, n: u128, software: &str, more: &dyn Fn(&mut Graph, NodeId)| {
                let mut g = base.clone();
                g.begin_batch(BatchId(u(7_400_000 + n)), "dns").unwrap();
                let server = g
                    .insert_node(NodeKind::DnsServer, u(1_700 + n), prov_of(140 * n, by))
                    .unwrap();
                g.set_field(
                    server.into(),
                    DnsServerField::Software.key(),
                    DnsServerSoftware::from_token(software),
                    prov_of(140 * n + 1, by),
                )
                .unwrap();
                g.set_field(
                    server.into(),
                    DnsServerField::Role.key(),
                    DnsServerRole::from_token("resolver"),
                    prov_of(140 * n + 2, by),
                )
                .unwrap();
                g.insert_edge(
                    EdgeKind::HasDnsServer,
                    u(1_800 + n),
                    device,
                    server,
                    prov_of(140 * n + 3, by),
                )
                .unwrap();
                more(&mut g, server);
                g.end_batch().unwrap();
                (g, server)
            };

        // One Unbound on the device: kept. A second: refused in the guard's words, nothing stored.
        let (first, unbound) = add_server(&w.base, 1, "unbound", &|_, _| {});
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&first), 1)
            .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 2);
        let (twin, _) = add_server(&first, 2, "unbound", &|_, _| {});
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&twin), 2)
            .await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("already runs Unbound"), "{answer}");
        assert_eq!(w.latest().await, 2);

        // The same two saved whole over the head: refused the same way.
        let (status, answer) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &w.path("versions?base=2"),
            &save_body(
                CURRENT_SCHEMA_WIRE_VERSION,
                &fathom_workspace::write_plain(&twin).expect("writes"),
            ),
        )
        .await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("already runs Unbound"), "{answer}");

        // A Pi-hole beside it, forwarding everything to it and one domain, and serving a zone on a
        // new Site: kept.
        let (second, pihole) = add_server(&first, 3, "pihole", &|g, pihole| {
            g.insert_edge(
                EdgeKind::Forwards,
                u(1_900),
                unbound,
                pihole,
                prov_of(1_900, by),
            )
            .unwrap();
            let per_domain = g
                .insert_edge(
                    EdgeKind::Forwards,
                    u(1_901),
                    unbound,
                    pihole,
                    prov_of(1_901, by),
                )
                .unwrap();
            g.set_field(
                per_domain.into(),
                ForwardsField::Domain.key(),
                scalar::Fqdn("lab.internal".into()),
                prov_of(1_902, by),
            )
            .unwrap();
            let site = g
                .insert_node(NodeKind::Site, u(1_903), prov_of(1_903, by))
                .unwrap();
            let zone = g
                .insert_node(NodeKind::DnsZone, u(1_904), prov_of(1_904, by))
                .unwrap();
            g.set_field(
                zone.into(),
                DnsZoneField::Name.key(),
                scalar::Fqdn("lab.internal".into()),
                prov_of(1_905, by),
            )
            .unwrap();
            g.insert_edge(
                EdgeKind::HasDnsZone,
                u(1_906),
                site,
                zone,
                prov_of(1_906, by),
            )
            .unwrap();
            g.insert_edge(EdgeKind::Serves, u(1_907), pihole, zone, prov_of(1_907, by))
                .unwrap();
        });
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&second), 2)
            .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 3);

        // Forwarding to itself, and the same forward again, are refused in words.
        for (n, from, to, domain, says) in [
            (4, unbound, unbound, None, "cannot forward to itself"),
            (5, unbound, pihole, Some("lab.internal"), "already forwards"),
        ] {
            let mut g = second.clone();
            g.begin_batch(BatchId(u(7_400_000 + n)), "forward").unwrap();
            let e = g
                .insert_edge(
                    EdgeKind::Forwards,
                    u(2_000 + n),
                    from,
                    to,
                    prov_of(150 * n, by),
                )
                .unwrap();
            if let Some(d) = domain {
                g.set_field(
                    e.into(),
                    ForwardsField::Domain.key(),
                    scalar::Fqdn(d.into()),
                    prov_of(150 * n + 1, by),
                )
                .unwrap();
            }
            g.end_batch().unwrap();
            let (status, answer) = w
                .post_change(&w.estate.steward, &body_with_values(&g), 3)
                .await;
            let answer = String::from_utf8_lossy(&answer).into_owned();
            assert_eq!(status, "422", "{answer}");
            assert!(answer.contains(says), "{answer}");
            assert_eq!(w.latest().await, 3);
        }
    }

    #[tokio::test]
    async fn a_design_stored_with_a_40_octet_ssid_still_opens_and_takes_an_unrelated_change() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let by = w.estate.steward.account;
        let long = "w".repeat(40);

        // Stored whole below the routes, as a build without the guard stored it.
        let mut old = w.base.clone();
        old.begin_batch(BatchId(u(7_100_000)), "old wifi").unwrap();
        let net = old
            .insert_node(NodeKind::WifiNetwork, u(900), prov_of(9000, by))
            .unwrap();
        old.set_field(
            net.into(),
            WifiNetworkField::Ssid.key(),
            scalar::Text(long.clone()),
            prov_of(9001, by),
        )
        .unwrap();
        old.end_batch().unwrap();
        let stored = designs::write_version(
            &w.pool,
            &w.ring,
            w.estate.organisation,
            by,
            w.design,
            &fathom_workspace::write_plain(&old).expect("writes"),
            CURRENT_SCHEMA_WIRE_VERSION as i32,
        )
        .await
        .expect("version 2");
        assert_eq!(stored, 2);

        // An unrelated change to that very node: its note.
        let mut local = old.clone();
        local.begin_batch(BatchId(u(7_100_001)), "note").unwrap();
        local
            .set_field(
                net.into(),
                WifiNetworkField::Note.key(),
                scalar::Text("guest side".into()),
                prov_of(9002, by),
            )
            .unwrap();
        local.end_batch().unwrap();
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&local), 2)
            .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 3);

        // Setting the ssid again is a new write, and is held to the guard.
        let mut again = local.clone();
        again.begin_batch(BatchId(u(7_100_002)), "ssid").unwrap();
        again
            .set_field(
                net.into(),
                WifiNetworkField::Ssid.key(),
                scalar::Text(long),
                prov_of(9003, by),
            )
            .unwrap();
        again.end_batch().unwrap();
        let (status, answer) = w
            .post_change(&w.estate.steward, &body_with_values(&again), 3)
            .await;
        assert_eq!(status, "422", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 3);
    }

    /// A whole save (`POST …/versions`, which the floor plan and the live fallback use) is held
    /// to the guards on what it writes that the head does not hold: a new 40-octet ssid is
    /// refused; the same old 40-octet ssid saved again, with another field edited, is not.
    #[tokio::test]
    async fn a_whole_save_is_held_to_the_guards_on_new_values_only() {
        let _site = support::lock_the_site_chain().await;
        let w = world().await;
        let by = w.estate.steward.account;
        let long = "w".repeat(40);
        let with_ssid = |base: &Graph, n: u128, ssid: &str| {
            let mut g = base.clone();
            g.begin_batch(BatchId(u(7_200_000 + n)), "wifi").unwrap();
            let net = g
                .insert_node(NodeKind::WifiNetwork, u(950 + n), prov_of(9500 + 2 * n, by))
                .unwrap();
            g.set_field(
                net.into(),
                WifiNetworkField::Ssid.key(),
                scalar::Text(ssid.into()),
                prov_of(9501 + 2 * n, by),
            )
            .unwrap();
            g.end_batch().unwrap();
            (g, net)
        };
        let save = |g: &Graph| {
            save_body(
                CURRENT_SCHEMA_WIRE_VERSION,
                &fathom_workspace::write_plain(g).expect("writes"),
            )
        };

        // New, over the head: refused, in the guard's words, and nothing stored.
        let (bad, _) = with_ssid(&w.base, 1, &long);
        let (status, answer) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &w.path("versions?base=1"),
            &save(&bad),
        )
        .await;
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert_eq!(status, "422", "{answer}");
        assert!(answer.contains("at most 32 octets"), "{answer}");
        assert_eq!(w.latest().await, 1);

        // Thirty-two octets: kept.
        let (good, _) = with_ssid(&w.base, 2, &"w".repeat(32));
        let (status, answer) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &w.path("versions?base=1"),
            &save(&good),
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));

        // An old design holding a 40-octet ssid, stored below the routes as an old build did.
        let (old, net) = with_ssid(&good, 3, &long);
        let stored = designs::write_version(
            &w.pool,
            &w.ring,
            w.estate.organisation,
            by,
            w.design,
            &fathom_workspace::write_plain(&old).expect("writes"),
            CURRENT_SCHEMA_WIRE_VERSION as i32,
        )
        .await
        .expect("version 3");
        assert_eq!(stored, 3);

        // Saved whole again with its note edited: the old value is not this save's.
        let mut noted = old.clone();
        noted.begin_batch(BatchId(u(7_200_010)), "note").unwrap();
        noted
            .set_field(
                net.into(),
                WifiNetworkField::Note.key(),
                scalar::Text("guest side".into()),
                prov_of(9600, by),
            )
            .unwrap();
        noted.end_batch().unwrap();
        let (status, answer) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &w.path("versions?base=3"),
            &save(&noted),
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 4);

        // Renamed to another long name: a new value, refused.
        let mut renamed = noted.clone();
        renamed
            .begin_batch(BatchId(u(7_200_011)), "rename")
            .unwrap();
        renamed
            .set_field(
                net.into(),
                WifiNetworkField::Ssid.key(),
                scalar::Text("v".repeat(33)),
                prov_of(9601, by),
            )
            .unwrap();
        renamed.end_batch().unwrap();
        let (status, answer) = call(
            w.addr,
            &w.estate.steward,
            "POST",
            &w.path("versions?base=4"),
            &save(&renamed),
        )
        .await;
        assert_eq!(status, "422", "{}", String::from_utf8_lossy(&answer));
        assert_eq!(w.latest().await, 4);
    }

    /// Timing only, not a claim: how the History panel's three reads scale with
    /// the number of saved changes. `cargo test -p fathom-server --test design_api
    /// -- --ignored history_load_timing --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn history_load_timing() {
        let _site = support::lock_the_site_chain().await;
        let pool = support::migrated_pool().await;
        let ring = ring();
        let estate = bootstrap(&pool, &ring).await;
        let (_scope, design) = a_scope_and_design(&pool, &estate).await;
        let by = estate.steward.account;
        // A base with a few hundred devices, so a face is not trivially small.
        let mut base = a_base(by);
        base.begin_batch(BatchId(u(2_000_001)), "devices").unwrap();
        for i in 0..400u128 {
            let d = base
                .insert_node(
                    NodeKind::Device,
                    u(5_000_000 + 4 * i),
                    prov_of(500_000 + 4 * i, by),
                )
                .unwrap();
            let c = base
                .insert_node(
                    NodeKind::Chassis,
                    u(5_000_001 + 4 * i),
                    prov_of(500_001 + 4 * i, by),
                )
                .unwrap();
            base.insert_edge(
                EdgeKind::HasChassis,
                u(5_000_002 + 4 * i),
                d,
                c,
                prov_of(500_002 + 4 * i, by),
            )
            .unwrap();
        }
        base.end_batch().unwrap();
        designs::write_version(
            &pool,
            &ring,
            estate.organisation,
            by,
            design,
            &fathom_workspace::write_plain(&base).expect("writes"),
            CURRENT_SCHEMA_WIRE_VERSION as i32,
        )
        .await
        .expect("version 1");
        let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
        let w = World {
            pool,
            ring,
            estate,
            scope: _scope,
            design,
            addr,
            base,
        };
        let total: u128 = std::env::var("HISTORY_CHANGES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(2000);
        let mut local = w.base.clone();
        let t = std::time::Instant::now();
        let mut marks = vec![200u128, 1000, 2000, 5000];
        marks.retain(|m| *m <= total);
        for n in 1..=total {
            local
                .begin_batch(BatchId(u(30_000_000 + n)), "add a rack")
                .unwrap();
            let rack = local
                .insert_node(
                    NodeKind::Rack,
                    u(10_000_000 + n),
                    prov_of(100_000 + 10 * n, by),
                )
                .unwrap();
            local
                .insert_edge(
                    EdgeKind::HasRack,
                    u(20_000_000 + n),
                    node(NodeKind::Premises, PREMISES),
                    rack,
                    prov_of(100_001 + 10 * n, by),
                )
                .unwrap();
            local.end_batch().unwrap();
            let body = body_of(&local);
            // Under the per-account change rate.
            tokio::time::sleep(Duration::from_millis(52)).await;
            let (status, answer) = w.post_change(&w.estate.steward, &body, n as i64).await;
            assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
            if marks.first() == Some(&n) {
                marks.remove(0);
                let latest = n as i64 + 1;
                let t0 = std::time::Instant::now();
                let (s, hist) =
                    call(w.addr, &w.estate.steward, "GET", &w.path("history"), b"").await;
                let th = t0.elapsed();
                assert_eq!(s, "200");
                let t1 = std::time::Instant::now();
                let (s, _) = call(w.addr, &w.estate.steward, "GET", &w.path("verify"), b"").await;
                let tv = t1.elapsed();
                assert_eq!(s, "200");
                let t2 = std::time::Instant::now();
                let mut face = 0;
                for v in (latest - 15)..=latest {
                    let (s, b) = call(
                        w.addr,
                        &w.estate.steward,
                        "GET",
                        &format!("{}?version={v}", w.root()),
                        b"",
                    )
                    .await;
                    assert_eq!(s, "200");
                    face = b.len();
                }
                let tf = t2.elapsed();
                // One version that is a checkpoint (no replay) against the one
                // just before the next checkpoint (replays 99 changes).
                let base_v = (latest / 100) * 100;
                let t3 = std::time::Instant::now();
                let (_, _) = call(
                    w.addr,
                    &w.estate.steward,
                    "GET",
                    &format!("{}?version={base_v}", w.root()),
                    b"",
                )
                .await;
                let tb = t3.elapsed();
                let t4 = std::time::Instant::now();
                let (_, last) = call(
                    w.addr,
                    &w.estate.steward,
                    "GET",
                    &format!("{}?version={}", w.root(), base_v - 1),
                    b"",
                )
                .await;
                let tr = t4.elapsed();
                eprintln!(
                    "TIMING checkpoint v{base_v}={tb:?} replay-99 v{}={tr:?}",
                    base_v - 1
                );
                if let Ok(dir) = std::env::var("HISTORY_FACE_OUT") {
                    std::fs::write(format!("{dir}/face-{n}.bin"), &last).unwrap();
                }
                eprintln!(
                    "TIMING changes={n} history={th:?} ({} bytes) verify={tv:?} sixteen_versions={tf:?} (face {face} bytes) [posting so far {:?}]",
                    hist.len(),
                    t.elapsed()
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Sharing a scope: View is the `read` capability (round 9, bundle 2)
// ---------------------------------------------------------------------------

/// The text of `"key":"value"` or `"key":number` in canonical JSON.
fn json_field(body: &[u8], key: &str) -> String {
    let text = String::from_utf8_lossy(body).to_string();
    let at = text
        .find(&format!("\"{key}\":"))
        .unwrap_or_else(|| panic!("no {key} in {text}"))
        + key.len()
        + 3;
    let rest = text[at..].trim_start_matches('"');
    rest.split(['"', ',', '}']).next().unwrap().to_string()
}

fn share_path(estate: &Estate, scope: ScopeId, tail: &str) -> String {
    format!(
        "/organisations/{}/scopes/{}/{tail}",
        estate.organisation, scope
    )
}

/// A propose request from `by`, naming `by`'s own key as the one that will sign.
fn propose_body(by: &Person, person: &Person, capability: &str) -> Vec<u8> {
    let mut body = Vec::new();
    lp(&mut body, hex(by.key.fingerprint()).as_bytes());
    lp(&mut body, person.account.to_string().as_bytes());
    lp(&mut body, capability.as_bytes());
    body
}

/// The sign request for a proposal answer, signed by `signer`.
fn sign_body(proposal: &[u8], signer: &Person) -> Vec<u8> {
    let bytes = (0..json_field(proposal, "bytes").len() / 2)
        .map(|i| u8::from_str_radix(&json_field(proposal, "bytes")[2 * i..2 * i + 2], 16).unwrap())
        .collect::<Vec<u8>>();
    let signature = signer.key.sign(&bytes);
    let mut body = Vec::new();
    for key in ["subject", "capability", "effective_from_unix", "auth_epoch"] {
        lp(&mut body, json_field(proposal, key).as_bytes());
    }
    for key in ["granter_key_fpr", "subject_key_fpr", "root_pubkey_fpr"] {
        lp(&mut body, json_field(proposal, key).as_bytes());
    }
    lp(&mut body, hex(signature).as_bytes());
    body
}

/// Share `scope` with `person` at `capability`, as the estate's steward.
async fn share(
    addr: SocketAddr,
    estate: &Estate,
    scope: ScopeId,
    person: &Person,
    cap: &str,
) -> String {
    let (status, proposal) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(estate, scope, "grants/propose"),
        &propose_body(&estate.steward, person, cap),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&proposal));
    let (status, signed) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(estate, scope, "grants/sign"),
        &sign_body(&proposal, &estate.steward),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&signed));
    json_field(&signed, "grant")
}

#[tokio::test]
async fn a_steward_shares_view_and_the_viewer_reads_but_every_write_route_refuses_them() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    designs::write_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        b"on file",
        1,
    )
    .await
    .expect("seed");
    let viewer = a_member_with(&pool, &ring, &estate, "viewer", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let open = format!("/organisations/{}/designs/{}", estate.organisation, design);

    // Before: a member with no grant opens nothing.
    let (status, _) = call(addr, &viewer, "GET", &open, b"").await;
    assert_eq!(status, "403");

    let grant = share(addr, &estate, scope, &viewer, "read").await;

    // The access list shows them as a viewer, with the grant to revoke.
    let (status, list) = call(
        addr,
        &estate.steward,
        "GET",
        &share_path(&estate, scope, "access"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&list).to_string();
    assert!(
        text.contains(&grant) && text.contains("\"capability\":\"read\""),
        "{text}"
    );

    // After: they open and verify.
    let (status, _) = call(addr, &viewer, "GET", &open, b"").await;
    assert_eq!(status, "200");

    // Every write route and every sharing route refuses a reader, 403, and
    // leaves nothing behind.
    let versions = format!("{open}/versions?base=1");
    let save = save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_plain_face_payload(3));
    let mut scope_body = Vec::new();
    lp(&mut scope_body, b"");
    lp(&mut scope_body, b"Sneaky");
    let mut well_formed_revoke = Vec::new();
    lp(&mut well_formed_revoke, now_unix().to_string().as_bytes());
    lp(&mut well_formed_revoke, "ab".repeat(64).as_bytes());
    let mut well_formed_sign = Vec::new();
    for field in [
        viewer.account.to_string(),
        "read".to_string(),
        now_unix().to_string(),
        "1".to_string(),
        "ab".repeat(32),
        "ab".repeat(32),
        "ab".repeat(32),
        "ab".repeat(64),
    ] {
        lp(&mut well_formed_sign, field.as_bytes());
    }
    let refused: Vec<(&str, String, Vec<u8>)> = vec![
        ("POST", versions, save.clone()),
        ("POST", format!("{open}/name"), b"renamed".to_vec()),
        ("POST", share_path(&estate, scope, "designs"), save),
        (
            "POST",
            format!("/organisations/{}/scopes", estate.organisation),
            scope_body,
        ),
        (
            "POST",
            share_path(&estate, scope, "grants/sign"),
            well_formed_sign,
        ),
        ("GET", share_path(&estate, scope, "access"), Vec::new()),
        (
            "POST",
            share_path(&estate, scope, "grants/propose"),
            propose_body(&viewer, &viewer, "draw"),
        ),
        (
            "POST",
            share_path(&estate, scope, &format!("grants/{grant}/revoke")),
            well_formed_revoke,
        ),
        (
            "GET",
            share_path(&estate, scope, &format!("grants/{grant}/revoke")),
            Vec::new(),
        ),
    ];
    for (method, path, body) in refused {
        let (status, answer) = call(addr, &viewer, method, &path, &body).await;
        assert_eq!(
            status,
            "403",
            "{method} {path}: {}",
            String::from_utf8_lossy(&answer)
        );
    }
    let latest = designs::read_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        None,
    )
    .await
    .expect("read");
    assert_eq!(latest.version, 1, "no write landed");

    // A revocation dated in the future is refused outright.
    let mut future = Vec::new();
    lp(&mut future, (now_unix() + 200).to_string().as_bytes());
    lp(&mut future, "ab".repeat(64).as_bytes());
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, scope, &format!("grants/{grant}/revoke")),
        &future,
    )
    .await;
    assert_eq!(status, "400", "a future-dated revoke must not be accepted");

    // Revoked: the next request is refused.
    let (status, prep) = call(
        addr,
        &estate.steward,
        "GET",
        &share_path(&estate, scope, &format!("grants/{grant}/revoke")),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&prep));
    let to_sign = json_field(&prep, "bytes");
    let bytes: Vec<u8> = (0..to_sign.len() / 2)
        .map(|i| u8::from_str_radix(&to_sign[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let mut body = Vec::new();
    lp(&mut body, json_field(&prep, "at").as_bytes());
    lp(&mut body, hex(estate.steward.key.sign(&bytes)).as_bytes());
    let (status, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, scope, &format!("grants/{grant}/revoke")),
        &body,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
    let (status, _) = call(addr, &viewer, "GET", &open, b"").await;
    assert_eq!(status, "403", "a revoked View stops at the next request");
}

#[tokio::test]
async fn a_signed_share_cannot_be_replayed_onto_another_person_scope_or_capability() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (network, building_a, _b, _rack) = a_scope_tree(&pool, &estate).await;
    let viewer = a_member_with(&pool, &ring, &estate, "viewer", None).await;
    let other = a_member_with(&pool, &ring, &estate, "other", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let (status, proposal) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, network, "grants/propose"),
        &propose_body(&estate.steward, &viewer, "read"),
    )
    .await;
    assert_eq!(status, "200");
    let good = sign_body(&proposal, &estate.steward);

    // Same signature, a different capability: refused, no grant.
    let mut as_draw = good.clone();
    let swapped = {
        let mut b = Vec::new();
        lp(&mut b, json_field(&proposal, "subject").as_bytes());
        lp(&mut b, b"draw");
        b
    };
    as_draw.splice(0..swapped.len(), swapped);
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, network, "grants/sign"),
        &as_draw,
    )
    .await;
    assert_ne!(status, "200", "a read signature must not mint draw");

    // Same signature, a different person.
    let mut other_body = good.clone();
    let swapped = {
        let mut b = Vec::new();
        lp(&mut b, other.account.to_string().as_bytes());
        b
    };
    other_body.splice(0..swapped.len(), swapped);
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, network, "grants/sign"),
        &other_body,
    )
    .await;
    assert_ne!(
        status, "200",
        "a signature for one person must not grant another"
    );

    // Same signature, a different scope.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, building_a, "grants/sign"),
        &good,
    )
    .await;
    assert_ne!(
        status, "200",
        "a signature for one scope must not grant another"
    );

    // None of it landed; the honest one still does.
    let (_, list) = call(
        addr,
        &estate.steward,
        "GET",
        &share_path(&estate, network, "access"),
        b"",
    )
    .await;
    assert!(
        !String::from_utf8_lossy(&list).contains("\"grant\""),
        "nothing was granted"
    );
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, network, "grants/sign"),
        &good,
    )
    .await;
    assert_eq!(status, "200", "the untouched signature is accepted");
}

#[tokio::test]
async fn only_a_steward_shares_and_only_with_a_member_who_is_not_themselves() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, _design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let outsider = an_account(&pool, "outsider").await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &share_path(&estate, scope, "grants/propose"),
        &propose_body(&drawer, &drawer, "read"),
    )
    .await;
    assert_eq!(status, "403", "a drawer cannot share");

    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, scope, "grants/propose"),
        &propose_body(&estate.steward, &outsider, "read"),
    )
    .await;
    assert_ne!(
        status, "200",
        "someone outside the organisation is not offered an invite here"
    );

    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, scope, "grants/propose"),
        &propose_body(&estate.steward, &estate.steward, "read"),
    )
    .await;
    assert_ne!(status, "200", "nobody shares with themselves");

    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &share_path(&estate, scope, "grants/propose"),
        &propose_body(&estate.steward, &drawer, "steward"),
    )
    .await;
    assert_ne!(
        status, "200",
        "steward is not a thing the Share panel hands out"
    );
}

// ---------------------------------------------------------------------------
// Cable corrections from the floor
// ---------------------------------------------------------------------------

const A_CABLE: &str = "cable:01JABCDEFGHJKMNPQRSTVWXYZ0";

fn correction_body(cable: &str, kind: &str, text: &str) -> Vec<u8> {
    canon(vec![
        ("cable", jstr(cable)),
        ("kind", jstr(kind)),
        ("text", jstr(text)),
    ])
}

fn corrections_path(estate: &Estate, design: impl std::fmt::Display) -> String {
    format!(
        "/organisations/{}/designs/{}/corrections",
        estate.organisation, design
    )
}

fn decision_body(version: i64) -> Vec<u8> {
    canon(vec![if_version(version)])
}

/// Sends one `label` correction and returns its id.
async fn send_correction(
    addr: SocketAddr,
    who: &Person,
    path: &str,
    cable: &str,
    text: &str,
) -> String {
    let (status, body) = call(
        addr,
        who,
        "POST",
        path,
        &correction_body(cable, "label", text),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    text_of(&parsed(&body), "id")
}

#[tokio::test]
async fn a_sender_without_read_is_refused_the_same_for_a_real_design_and_an_invented_one() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (other_scope, _other) = a_scope_and_design(&pool, &estate).await;
    let ungranted = a_member_as(&pool, &ring, &estate, "ungranted", repo::Role::Member).await;
    // Read, but on a different place: not this design's.
    let elsewhere = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "elsewhere",
        other_scope,
        Capability::Read,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let real = corrections_path(&estate, design);
    let fake = corrections_path(&estate, a_design_id_nothing_was_ever_created_under());
    for who in [&ungranted, &elsewhere] {
        let body = correction_body(A_CABLE, "label", "PP1-04");
        let (rs, rb) = call(addr, who, "POST", &real, &body).await;
        let (fs, fb) = call(addr, who, "POST", &fake, &body).await;
        assert_eq!(rs, "403", "{}", String::from_utf8_lossy(&rb));
        assert_eq!(
            (rs, rb),
            (fs, fb),
            "a real and an invented design must read the same"
        );
        // Listing and deciding are refused the same way.
        let (rs, rb) = call(addr, who, "GET", &real, b"").await;
        let (fs, fb) = call(addr, who, "GET", &fake, b"").await;
        assert_eq!(rs, "403");
        assert_eq!((rs, rb), (fs, fb));
        let id = fathom_server::ids::new_ulid().to_string();
        let (rs, rb) = call(
            addr,
            who,
            "POST",
            &format!("{real}/{id}/accept"),
            &decision_body(1),
        )
        .await;
        let (fs, fb) = call(
            addr,
            who,
            "POST",
            &format!("{fake}/{id}/accept"),
            &decision_body(1),
        )
        .await;
        assert_eq!(rs, "403");
        assert_eq!((rs, rb), (fs, fb));
    }
    let client = support::superuser_client_on_test_database().await;
    let n: i64 = client
        .query_one(
            "SELECT count(*) FROM cable_corrections WHERE organisation_id = $1",
            &[&estate.organisation.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 0, "the refused sends stored nothing");
}

#[tokio::test]
async fn a_read_only_member_sends_and_sees_only_their_own_and_cannot_decide() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);

    let anns = send_correction(addr, &ann, &path, A_CABLE, "  PP1-04  ").await;
    let _bobs = send_correction(addr, &bob, &path, A_CABLE, "PP2-09").await;
    let (status, body) = call(
        addr,
        &ann,
        "POST",
        &path,
        &correction_body(A_CABLE, "traced", ""),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    // Each reader sees their own and no one else's.
    let (status, body) = call(addr, &ann, "GET", &path, b"").await;
    assert_eq!(status, "200");
    let mine = list_of(&body);
    assert_eq!(mine.len(), 2);
    assert!(mine
        .iter()
        .all(|c| text_of(c, "sender") == ann.account.to_string()));
    let label = mine.iter().find(|c| text_of(c, "kind") == "label").unwrap();
    assert_eq!(text_of(label, "text"), "PP1-04", "whitespace collapsed");
    assert_eq!(text_of(label, "state"), "open");
    let (_, body) = call(addr, &bob, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 1);

    // Draw includes Read: a drawer can send one too.
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &path,
        &correction_body(A_CABLE, "traced", ""),
    )
    .await;
    assert_eq!(status, "200");
    let (_, body) = call(addr, &ann, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 2, "ann still sees only her own");

    // A Draw member sees every open one.
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 4);

    // A Read member can decide none, theirs or anyone's.
    for id in [&anns] {
        for verb in ["accept", "dismiss"] {
            let (status, _) = call(
                addr,
                &ann,
                "POST",
                &format!("{path}/{id}/{verb}"),
                &decision_body(1),
            )
            .await;
            assert_eq!(status, "403", "{verb}");
        }
    }
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 4, "still all open");
}

#[tokio::test]
async fn a_drawer_accepts_or_dismisses_once_and_a_second_decision_is_a_conflict() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);

    let one = send_correction(addr, &ann, &path, A_CABLE, "PP1-04").await;
    let two = send_correction(addr, &ann, &path, A_CABLE, "PP1-05").await;
    // #126: each send is on the organisation's history.
    assert_eq!(
        org_entries_of(estate.organisation, "correction_sent").await,
        2
    );

    // A stale version is a conflict and changes nothing.
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{one}/accept"),
        &decision_body(9),
    )
    .await;
    assert_eq!(status, "409");
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{one}/accept"),
        &decision_body(1),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let done = parsed(&body);
    assert_eq!(text_of(&done, "state"), "accepted");
    assert_eq!(text_of(&done, "decidedBy"), drawer.account.to_string());
    assert_eq!(int_of(&done, "version"), 2);

    // Deciding it again, either way, by anyone with Draw: refused, and nothing moves.
    for (verb, version) in [("accept", 1), ("dismiss", 1), ("dismiss", 2)] {
        let (status, _) = call(
            addr,
            &drawer,
            "POST",
            &format!("{path}/{one}/{verb}"),
            &decision_body(version),
        )
        .await;
        assert_eq!(status, "409", "{verb} at {version}");
    }
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{two}/dismiss"),
        &decision_body(1),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(text_of(&parsed(&body), "state"), "dismissed");
    // An accept is a design edit, not an entry here; the dismissal is, once.
    assert_eq!(
        org_entries_of(estate.organisation, "correction_dismissed").await,
        1
    );

    // The Draw list keeps the recently decided ones, marked; the sender sees how each ended.
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    let all = list_of(&body);
    assert!(all.iter().all(|c| text_of(c, "state") != "open"));
    assert_eq!(all.len(), 2);
    assert_eq!(text_of(&all[0], "senderName"), "ann");
    let (_, body) = call(addr, &ann, "GET", &path, b"").await;
    let mine = list_of(&body);
    let states: Vec<String> = mine.iter().map(|c| text_of(c, "state")).collect();
    assert_eq!(
        states,
        vec!["accepted".to_string(), "dismissed".to_string()]
    );

    // No such correction is a plain 404 to someone who may decide.
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{}/accept", fathom_server::ids::new_ulid()),
        &decision_body(1),
    )
    .await;
    assert_eq!(status, "404");
}

/// #126: decided corrections go a year after their decision; open ones and younger ones stay,
/// and nothing but the sweep may delete one.
#[tokio::test]
async fn old_decided_corrections_are_cleared_and_nothing_else() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);
    let old = send_correction(addr, &ann, &path, A_CABLE, "PP1-04").await;
    let young = send_correction(addr, &ann, &path, A_CABLE, "PP1-05").await;
    let open = send_correction(addr, &ann, &path, A_CABLE, "PP1-06").await;
    for id in [&old, &young] {
        let (status, _) = call(
            addr,
            &drawer,
            "POST",
            &format!("{path}/{id}/dismiss"),
            &decision_body(1),
        )
        .await;
        assert_eq!(status, "200");
    }
    let su = support::superuser_client_on_test_database().await;
    let org = estate.organisation.to_string();
    // Backdated past the year: the decided one and the open one (by its send).
    for (id, sql) in [
        (&old, "UPDATE cable_corrections SET decided_at = now() - interval '400 days' WHERE organisation_id = $1 AND id = $2"),
        (&open, "UPDATE cable_corrections SET created_at = now() - interval '400 days' WHERE organisation_id = $1 AND id = $2"),
    ] {
        su.execute(sql, &[&org, id]).await.expect("backdate");
    }
    let gone = fathom_server::corrections::sweep(&pool)
        .await
        .expect("sweep");
    assert!(gone >= 1);
    let left: Vec<String> = su
        .query(
            "SELECT id FROM cable_corrections WHERE organisation_id = $1 ORDER BY id",
            &[&org],
        )
        .await
        .expect("rows")
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert!(!left.contains(&old), "the old decided one goes");
    assert!(left.contains(&young) && left.contains(&open), "{left:?}");

    // Without the sweep's setting, the app role deletes nothing, however old.
    su.execute(
        "UPDATE cable_corrections SET decided_at = now() - interval '400 days' WHERE organisation_id = $1 AND id = $2",
        &[&org, &young],
    )
    .await
    .expect("backdate");
    let client = pool.get().await.expect("client");
    let deleted = client
        .execute("DELETE FROM cable_corrections WHERE id = $1", &[&young])
        .await
        .unwrap_or(0);
    assert_eq!(deleted, 0);
}

#[tokio::test]
async fn corrections_are_capped_per_cable_per_sender_and_per_design() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);

    // 5 on one cable, then the 6th is refused.
    for n in 0..5 {
        send_correction(addr, &ann, &path, A_CABLE, &format!("L{n}")).await;
    }
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &path,
        &correction_body(A_CABLE, "label", "L5"),
    )
    .await;
    assert_eq!(status, "429");
    // Another cable still takes some, up to 20 on the design.
    for n in 0..15 {
        let cable = format!("cable:01JABCDEFGHJKMNPQRSTVW{n:04}");
        send_correction(addr, &ann, &path, &cable, "x").await;
    }
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &path,
        &correction_body("cable:01JABCDEFGHJKMNPQRSTVWZZZZ", "label", "x"),
    )
    .await;
    assert_eq!(status, "429");
    // Another sender is not held back by ann's count.
    send_correction(addr, &bob, &path, A_CABLE, "bob").await;

    // The design-wide cap: fill it to 200 open, directly, then one more is refused.
    let client = support::superuser_client_on_test_database().await;
    client
        .execute(
            "INSERT INTO cable_corrections \
             (organisation_id, id, design_id, cable, kind, sender, ciphertext, nonce, key_epoch) \
             SELECT $1, lpad(g::text, 26, '0'), $2, 'cable:filler', 'label', $3, \
                    '\\x00'::bytea, decode('000000000000000000000000', 'hex'), 1 \
             FROM generate_series(1, 200 - 21) g",
            &[
                &estate.organisation.to_string(),
                &design.to_string(),
                &bob.account.to_string(),
            ],
        )
        .await
        .unwrap();
    let carol = a_member_with(&pool, &ring, &estate, "carol", Some(Capability::Read)).await;
    let (status, body) = call(
        addr,
        &carol,
        "POST",
        &path,
        &correction_body(A_CABLE, "label", "c"),
    )
    .await;
    assert_eq!(status, "429", "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn a_correction_body_is_checked_and_a_password_in_it_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);

    for (what, cable, kind, text, want) in [
        ("unknown kind", A_CABLE, "delete", "x", "400"),
        ("traced with text", A_CABLE, "traced", "x", "400"),
        ("label with none", A_CABLE, "label", "   ", "400"),
        ("label too long", A_CABLE, "label", &"x".repeat(201), "400"),
        (
            "not here too long",
            A_CABLE,
            "not_here",
            &"x".repeat(501),
            "400",
        ),
        ("control character", A_CABLE, "label", "a\u{7}b", "400"),
        ("bidi override", A_CABLE, "not_here", "a\u{202e}b", "400"),
        ("cable with a space", "cable x", "label", "x", "400"),
        ("empty cable", "", "label", "x", "400"),
        ("not a ulid", "cable:abc", "label", "x", "400"),
        (
            "no cable prefix",
            "01JABCDEFGHJKMNPQRSTVWXYZ0",
            "label",
            "x",
            "400",
        ),
        (
            "a port, not a cable",
            "port:01JABCDEFGHJKMNPQRSTVWXYZ0",
            "label",
            "x",
            "400",
        ),
        (
            "lowercase ulid",
            "cable:01jabcdefghjkmnpqrstvwxyz0",
            "label",
            "x",
            "400",
        ),
        (
            "with an extra space",
            "cable:01JABCDEFGHJKMNPQRSTVWXYZ0 ",
            "label",
            "x",
            "400",
        ),
        (
            "the delimiter form",
            A_CABLE,
            "not_here",
            "behind it, switch password: hunter2",
            "422",
        ),
        (
            "enable secret",
            A_CABLE,
            "label",
            "enable secret cisco123",
            "422",
        ),
        (
            "username password",
            A_CABLE,
            "label",
            "username admin password 0 Cisco123!",
            "422",
        ),
        (
            "snmp community",
            A_CABLE,
            "not_here",
            "snmp-server community s3cr3tR0 RO",
            "422",
        ),
        (
            "tacacs key",
            A_CABLE,
            "not_here",
            "tacacs-server key 7 0822455D0A16",
            "422",
        ),
        (
            "isakmp key",
            A_CABLE,
            "not_here",
            "crypto isakmp key Sh4redS3cret address 10.0.0.1",
            "422",
        ),
        ("wpa psk", A_CABLE, "label", "wpa-psk Tr0ub4dor&3", "422"),
        (
            "prose with the word key",
            A_CABLE,
            "not_here",
            "replaced the key switch in rack 4",
            "422",
        ),
    ] {
        let (status, body) = call(
            addr,
            &ann,
            "POST",
            &path,
            &correction_body(cable, kind, text),
        )
        .await;
        assert_eq!(status, want, "{what}: {}", String::from_utf8_lossy(&body));
    }
    // The refusal says why, in words a person can act on.
    let (status, body) = call(
        addr,
        &ann,
        "POST",
        &path,
        &correction_body(A_CABLE, "not_here", "enable secret cisco123"),
    )
    .await;
    assert_eq!(status, "422");
    assert!(String::from_utf8_lossy(&body).contains("even in an ordinary sentence"));
    // Ordinary places and labels pass.
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &path,
        &correction_body(A_CABLE, "not_here", "Behind the blanking plate in B3"),
    )
    .await;
    assert_eq!(status, "200");
    // An unknown body key is malformed, not ignored.
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &path,
        &canon(vec![
            ("cable", jstr(A_CABLE)),
            ("kind", jstr("traced")),
            ("who", jstr("me")),
        ]),
    )
    .await;
    assert_eq!(status, "400");
    // A real design that does not exist is a 404 only to someone who may read it.
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &corrections_path(&estate, a_design_id_nothing_was_ever_created_under()),
        &correction_body(A_CABLE, "traced", ""),
    )
    .await;
    assert_eq!(status, "404");
}

#[tokio::test]
async fn a_correction_is_sealed_at_rest_and_bound_to_its_row() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);

    let words = "Behind the Hartwell blanking plate in B3";
    let (status, body) = call(
        addr,
        &ann,
        "POST",
        &path,
        &correction_body(A_CABLE, "not_here", words),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let id = text_of(&parsed(&body), "id");
    let other = send_correction(addr, &ann, &path, A_CABLE, "PP9").await;

    let client = support::superuser_client_on_test_database().await;
    let rows = client
        .query(
            "SELECT t::text, ciphertext, nonce FROM cable_corrections t WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    let rendered: String = rows[0].get(0);
    let ciphertext: Vec<u8> = rows[0].get(1);
    let nonce: Vec<u8> = rows[0].get(2);
    for needle in ["Hartwell", "blanking", words] {
        assert!(!rendered.contains(needle), "{needle} in {rendered}");
        assert!(
            !ciphertext
                .windows(needle.len())
                .any(|w| w == needle.as_bytes()),
            "{needle} in the ciphertext"
        );
    }
    assert!(rendered.contains("not_here"), "the kind is a plain column");

    // Sealed bytes moved onto another row (same sender, same cable, other id) do not open.
    client
        .execute(
            "UPDATE cable_corrections SET ciphertext = $1, nonce = $2 WHERE id = $3",
            &[&ciphertext, &nonce, &other],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(status, "500");
    // The same bytes moved to another KIND (a plain column) do not open either.
    client
        .execute(
            "UPDATE cable_corrections SET ciphertext = $1, nonce = $2 WHERE id = $3",
            &[&rows[0].get::<_, Vec<u8>>(1), &nonce, &id],
        )
        .await
        .unwrap();
    client
        .execute("DELETE FROM cable_corrections WHERE id = $1", &[&other])
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(status, "200", "restored row opens again");
    client
        .execute(
            "UPDATE cable_corrections SET kind = 'label' WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(status, "500", "the kind is bound into the sealed bytes");
    client
        .execute(
            "UPDATE cable_corrections SET kind = 'not_here', sender = $2 WHERE id = $1",
            &[&id, &drawer.account.to_string()],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(status, "500", "the sender is bound into the sealed bytes");
}

#[tokio::test]
async fn the_app_role_cannot_delete_or_rewrite_a_correction() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);
    let id = send_correction(addr, &ann, &path, A_CABLE, "PP1").await;

    // Each statement in its own tenant-scoped transaction: a refused one aborts its own.
    let attempt = |sql: String| {
        let pool = pool.clone();
        let tenant = estate.organisation.to_string();
        let id = id.clone();
        async move {
            let mut conn = pool.get().await.unwrap();
            let tx = conn.transaction().await.unwrap();
            tx.execute("SELECT set_config('app.tenant_id', $1, true)", &[&tenant])
                .await
                .unwrap();
            tx.execute(sql.as_str(), &[&id]).await
        }
    };
    // DELETE is granted for the year-old clear-out alone (0145): under a tenant it removes nothing.
    assert_eq!(
        attempt("DELETE FROM cable_corrections WHERE id = $1".into())
            .await
            .unwrap_or(0),
        0
    );
    for column in ["sender", "cable", "kind", "design_id", "created_at"] {
        let sql = format!("UPDATE cable_corrections SET {column} = {column} WHERE id = $1");
        assert!(
            attempt(sql).await.is_err(),
            "the app role must not write {column}"
        );
    }
    for column in [
        "state",
        "decided_by",
        "decided_at",
        "version",
        "ciphertext",
        "nonce",
        "key_epoch",
    ] {
        let sql = format!("UPDATE cable_corrections SET {column} = {column} WHERE id = $1");
        assert!(attempt(sql).await.is_ok(), "the app role writes {column}");
    }
}

#[tokio::test]
async fn dismissing_a_correction_scrubs_what_was_typed_but_keeps_the_row_bound() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);

    let (status, body) = call(
        addr,
        &ann,
        "POST",
        &path,
        &correction_body(A_CABLE, "not_here", "Behind the Hartwell blanking plate"),
    )
    .await;
    assert_eq!(status, "200");
    let id = text_of(&parsed(&body), "id");
    let kept = send_correction(addr, &ann, &path, A_CABLE, "PP7").await;

    let client = support::superuser_client_on_test_database().await;
    let before: Vec<u8> = client
        .query_one(
            "SELECT ciphertext FROM cable_corrections WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap()
        .get(0);

    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{id}/dismiss"),
        &decision_body(1),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        text_of(&parsed(&body), "text"),
        "",
        "the answer carries no text"
    );

    // The stored bytes changed, still open (so the body is sealed under the same binding), and are empty.
    let after: Vec<u8> = client
        .query_one(
            "SELECT ciphertext FROM cable_corrections WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap()
        .get(0);
    assert_ne!(before, after, "the sealed body was replaced");
    for who in [&drawer, &ann] {
        let (status, body) = call(addr, who, "GET", &path, b"").await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        let list = list_of(&body);
        let gone = list.iter().find(|c| text_of(c, "id") == id).unwrap();
        assert_eq!(text_of(gone, "state"), "dismissed");
        assert_eq!(text_of(gone, "text"), "", "it opens, and to nothing");
        let live = list.iter().find(|c| text_of(c, "id") == kept).unwrap();
        assert_eq!(
            text_of(live, "text"),
            "PP7",
            "other corrections are untouched"
        );
    }
    // An old copy of the sealed text put back is not a way to read it again: the row is still
    // bound by its AAD, but the plaintext it holds is what the thief already had. What the
    // dismissal guarantees is that the server's current row no longer holds it.
    let rendered: String = client
        .query_one(
            "SELECT t::text FROM cable_corrections t WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(!rendered.contains("Hartwell"));
}

#[tokio::test]
async fn reopening_takes_an_accepted_correction_back_and_nothing_else() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = corrections_path(&estate, design);
    let fake = corrections_path(&estate, a_design_id_nothing_was_ever_created_under());

    let accepted = send_correction(addr, &ann, &path, A_CABLE, "PP1").await;
    let dismissed = send_correction(addr, &ann, &path, A_CABLE, "PP2").await;
    let open = send_correction(addr, &ann, &path, A_CABLE, "PP3").await;
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{accepted}/accept"),
        &decision_body(1),
    )
    .await;
    assert_eq!(status, "200");
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{dismissed}/dismiss"),
        &decision_body(1),
    )
    .await;
    assert_eq!(status, "200");

    // A reader is refused, identically for a real design and an invented one.
    let (rs, rb) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{accepted}/reopen"),
        &decision_body(2),
    )
    .await;
    let (fs, fb) = call(
        addr,
        &ann,
        "POST",
        &format!("{fake}/{accepted}/reopen"),
        &decision_body(2),
    )
    .await;
    assert_eq!(rs, "403");
    assert_eq!((rs, rb), (fs, fb));

    // Only an accepted one reopens: not a dismissed one (its text is gone), not an open one.
    for (id, version) in [(&dismissed, 2), (&open, 1)] {
        let (status, _) = call(
            addr,
            &drawer,
            "POST",
            &format!("{path}/{id}/reopen"),
            &decision_body(version),
        )
        .await;
        assert_eq!(status, "409");
    }
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{accepted}/reopen"),
        &decision_body(9),
    )
    .await;
    assert_eq!(status, "409", "a stale version");

    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{accepted}/reopen"),
        &decision_body(2),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let back = parsed(&body);
    assert_eq!(text_of(&back, "state"), "open");
    assert_eq!(int_of(&back, "version"), 3);
    assert_eq!(back["decidedBy"], fathom_canon::Json::Null);
    assert_eq!(
        text_of(&back, "text"),
        "PP1",
        "the text was kept for an accepted one"
    );
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{accepted}/reopen"),
        &decision_body(3),
    )
    .await;
    assert_eq!(status, "409", "it is open now");

    // It can be accepted again.
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/{accepted}/accept"),
        &decision_body(3),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn the_database_binds_the_sender_and_the_decider_to_the_session_account() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Draw)).await;

    // As the app role, tenant and account set the way `open_tenant_context` sets them; the
    // statements run in order in one transaction, which commits only if all of them pass.
    type Params<'a> = &'a [&'a (dyn tokio_postgres::types::ToSql + Sync)];
    async fn run_as(
        pool: &Pool,
        org: &str,
        account: &str,
        statements: &[(&str, Params<'_>)],
    ) -> Result<(), tokio_postgres::Error> {
        let mut conn = pool.get().await.unwrap();
        let tx = conn.transaction().await.unwrap();
        tx.execute(
            "SELECT set_config('app.tenant_id', $1, true), set_config('app.account_id', $2, true)",
            &[&org, &account],
        )
        .await
        .unwrap();
        for (sql, params) in statements {
            tx.execute(*sql, params).await?;
        }
        tx.commit().await
    }
    let insert = "INSERT INTO cable_corrections \
        (organisation_id, id, design_id, cable, kind, sender, ciphertext, nonce, key_epoch) \
        VALUES ($1, $2, $3, 'cable:x', 'traced', $4, '\\x00'::bytea, \
                decode('000000000000000000000000', 'hex'), 1)";
    let decide = "UPDATE cable_corrections SET state = 'accepted', decided_by = $2, \
                  decided_at = now() WHERE id = $1";
    let org = estate.organisation.to_string();
    let (ann_id, bob_id) = (ann.account.to_string(), bob.account.to_string());
    let dsn = design.to_string();
    let id1 = fathom_server::ids::new_ulid().to_string();

    // Someone else's name as the sender: refused. Their own: accepted.
    assert!(
        run_as(
            &pool,
            &org,
            &ann_id,
            &[(insert, &[&org, &id1, &dsn, &bob_id])]
        )
        .await
        .is_err(),
        "a sender other than the session account"
    );
    run_as(
        &pool,
        &org,
        &ann_id,
        &[(insert, &[&org, &id1, &dsn, &ann_id])],
    )
    .await
    .expect("own sender");
    // Deciding it in anyone else's name: refused. In the session account's own: accepted.
    assert!(
        run_as(&pool, &org, &ann_id, &[(decide, &[&id1, &bob_id])])
            .await
            .is_err(),
        "a decider other than the session account"
    );
    run_as(&pool, &org, &ann_id, &[(decide, &[&id1, &ann_id])])
        .await
        .expect("own decision");
}

// ---------------------------------------------------------------------------
// Verify counts (ADR-0094, migration 0082)
// ---------------------------------------------------------------------------

const A_RACK: &str = "rack:01JABCDEFGHJKMNPQRSTVWXYZ0";

/// A node id of a made-up chassis, distinct for each `n` in 0 to 9.
fn a_node(n: u8) -> String {
    format!("chassis:01JABCDEFGHJKMNPQRSTVWXYZ{n}")
}

fn counts_path(estate: &Estate, design: impl std::fmt::Display) -> String {
    format!(
        "/organisations/{}/designs/{}/counts",
        estate.organisation, design
    )
}

fn verified_path(estate: &Estate, design: impl std::fmt::Display) -> String {
    format!(
        "/organisations/{}/designs/{}/verified",
        estate.organisation, design
    )
}

fn count_body(scope_kind: &str, scope: &str, note: Option<&str>) -> Vec<u8> {
    let mut fields = vec![("scopeKind", jstr(scope_kind)), ("scope", jstr(scope))];
    if let Some(n) = note {
        fields.push(("note", jstr(n)));
    }
    canon(fields)
}

fn scan_body(read: &str, bucket: &str, node: Option<&str>) -> Vec<u8> {
    let mut fields = vec![("read", jstr(read)), ("bucket", jstr(bucket))];
    if let Some(n) = node {
        fields.push(("node", jstr(n)));
    }
    canon(fields)
}

/// Starts a count of `A_RACK` and returns its id.
async fn start_count(addr: SocketAddr, who: &Person, path: &str, note: Option<&str>) -> String {
    let (status, body) = call(addr, who, "POST", path, &count_body("rack", A_RACK, note)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    text_of(&parsed(&body), "id")
}

/// Adds a `found` scan of node `n`.
async fn scan_found(addr: SocketAddr, who: &Person, path: &str, count: &str, read: &str, n: u8) {
    let (status, body) = call(
        addr,
        who,
        "POST",
        &format!("{path}/{count}/scans"),
        &scan_body(read, "found", Some(&a_node(n))),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
}

/// `verb` is `finish`, `accept` or `dismiss`.
async fn count_verb(
    addr: SocketAddr,
    who: &Person,
    path: &str,
    count: &str,
    verb: &str,
    version: i64,
) -> (String, Vec<u8>) {
    call(
        addr,
        who,
        "POST",
        &format!("{path}/{count}/{verb}"),
        &decision_body(version),
    )
    .await
}

async fn expect_ok(r: (String, Vec<u8>)) -> Obj {
    assert_eq!(r.0, "200", "{}", String::from_utf8_lossy(&r.1));
    parsed(&r.1)
}

/// One statement or more as the app role, with the tenant and the account set as
/// `open_tenant_context` sets them; commits only if every statement passes.
type VcParams<'a> = &'a [&'a (dyn tokio_postgres::types::ToSql + Sync)];
async fn run_as_app(
    pool: &Pool,
    org: &str,
    account: &str,
    statements: &[(&str, VcParams<'_>)],
) -> Result<(), tokio_postgres::Error> {
    let mut conn = pool.get().await.unwrap();
    let tx = conn.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('app.tenant_id', $1, true), set_config('app.account_id', $2, true)",
        &[&org, &account],
    )
    .await
    .unwrap();
    for (sql, params) in statements {
        tx.execute(*sql, params).await?;
    }
    tx.commit().await
}

#[tokio::test]
async fn verify_refuses_a_caller_without_read_the_same_for_a_real_design_and_an_invented_one() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (other_scope, _other) = a_scope_and_design(&pool, &estate).await;
    let ungranted = a_member_as(&pool, &ring, &estate, "ungranted", repo::Role::Member).await;
    let elsewhere = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "elsewhere",
        other_scope,
        Capability::Read,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let real = counts_path(&estate, design);
    let fake = counts_path(&estate, a_design_id_nothing_was_ever_created_under());
    let real_verified = verified_path(&estate, design);
    let fake_verified = verified_path(&estate, a_design_id_nothing_was_ever_created_under());
    let id = fathom_server::ids::new_ulid().to_string();
    for who in [&ungranted, &elsewhere] {
        // (method, real path, fake path, body)
        let calls: Vec<(&str, String, String, Vec<u8>)> = vec![
            (
                "POST",
                real.clone(),
                fake.clone(),
                count_body("rack", A_RACK, None),
            ),
            ("GET", real.clone(), fake.clone(), Vec::new()),
            (
                "GET",
                format!("{real}/{id}"),
                format!("{fake}/{id}"),
                Vec::new(),
            ),
            (
                "POST",
                format!("{real}/{id}/scans"),
                format!("{fake}/{id}/scans"),
                scan_body("FOC2145X0AB", "unknown", None),
            ),
            (
                "POST",
                format!("{real}/{id}/finish"),
                format!("{fake}/{id}/finish"),
                decision_body(1),
            ),
            (
                "POST",
                format!("{real}/{id}/accept"),
                format!("{fake}/{id}/accept"),
                decision_body(1),
            ),
            (
                "POST",
                format!("{real}/{id}/dismiss"),
                format!("{fake}/{id}/dismiss"),
                decision_body(1),
            ),
            (
                "GET",
                real_verified.clone(),
                fake_verified.clone(),
                Vec::new(),
            ),
        ];
        for (method, real_path, fake_path, body) in calls {
            let (rs, rb) = call(addr, who, method, &real_path, &body).await;
            let (fs, fb) = call(addr, who, method, &fake_path, &body).await;
            assert_eq!(
                rs,
                "403",
                "{method} {real_path}: {}",
                String::from_utf8_lossy(&rb)
            );
            assert_eq!(
                (rs, rb),
                (fs, fb),
                "{method}: a real and an invented design must read the same"
            );
        }
    }
    let client = support::superuser_client_on_test_database().await;
    let n: i64 = client
        .query_one(
            "SELECT count(*) FROM verify_counts WHERE organisation_id = $1",
            &[&estate.organisation.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 0, "the refused starts stored nothing");
}

#[tokio::test]
async fn verify_a_reader_counts_and_a_drawer_reviews_and_one_reader_cannot_see_anothers_count() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);

    // Ann starts a count with a note and scans; Bob, who may read, splits the room with her.
    let anns = start_count(addr, &ann, &path, Some("  IDF-2,\n second shelf ")).await;
    let _bobs = start_count(addr, &bob, &path, None).await;
    scan_found(addr, &ann, &path, &anns, "FOC2145X0AB", 1).await;
    let r = expect_ok(
        call(
            addr,
            &bob,
            "POST",
            &format!("{path}/{anns}/scans"),
            &scan_body("7XK9Q53", "elsewhere", Some(&a_node(2))),
        )
        .await,
    )
    .await;
    assert_eq!(text_of(&r, "scannedBy"), bob.account.to_string());
    assert_eq!(text_of(&r, "scannedByName"), "bob");
    assert_eq!(text_of(&r, "bucket"), "elsewhere");
    assert_eq!(text_of(&r, "node"), a_node(2));
    assert_eq!(text_of(&r, "read"), "7XK9Q53");
    expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{anns}/scans"),
            &scan_body("00:1A:2B:3C:4D:5E", "unknown", None),
        )
        .await,
    )
    .await;

    // Each reader lists only the counts they started.
    let (status, body) = call(addr, &ann, "GET", &path, b"").await;
    assert_eq!(status, "200");
    let mine = list_of(&body);
    assert_eq!(mine.len(), 1);
    assert_eq!(text_of(&mine[0], "id"), anns);
    assert_eq!(text_of(&mine[0], "note"), "IDF-2, second shelf");
    assert_eq!(text_of(&mine[0], "scopeKind"), "rack");
    assert_eq!(text_of(&mine[0], "scope"), A_RACK);
    assert_eq!(text_of(&mine[0], "startedByName"), "ann");
    assert_eq!(int_of(&mine[0], "scanCount"), 3);
    assert!(!mine[0].contains_key("scans"), "a list carries no scans");
    let (_, body) = call(addr, &bob, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 1);

    // Bob cannot open Ann's count, and it reads as if it were not there.
    let (status, body) = call(addr, &bob, "GET", &format!("{path}/{anns}"), b"").await;
    assert_eq!(status, "404", "{}", String::from_utf8_lossy(&body));
    // Nor finish it.
    let (status, _) = count_verb(addr, &bob, &path, &anns, "finish", 1).await;
    assert_eq!(status, "404");

    // Ann opens her own, with its scans, oldest first.
    let one = expect_ok(call(addr, &ann, "GET", &format!("{path}/{anns}"), b"").await).await;
    let scans = match &one["scans"] {
        fathom_canon::Json::Arr(items) => items.clone(),
        other => panic!("scans: {other:?}"),
    };
    assert_eq!(scans.len(), 3);
    let reads: Vec<String> = scans
        .iter()
        .map(|s| match s {
            fathom_canon::Json::Obj(m) => text_of(m, "read"),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(reads, ["FOC2145X0AB", "7XK9Q53", "00:1A:2B:3C:4D:5E"]);

    // A Draw member sees both, and opens either.
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 2);
    let seen = expect_ok(call(addr, &drawer, "GET", &format!("{path}/{anns}"), b"").await).await;
    assert_eq!(text_of(&seen, "state"), "open");

    // A reader decides nothing: not their own count, not another's, finished or not.
    let fin = expect_ok(count_verb(addr, &ann, &path, &anns, "finish", 1).await).await;
    assert_eq!(text_of(&fin, "state"), "finished");
    for who in [&ann, &bob] {
        for verb in ["accept", "dismiss"] {
            let (status, _) = count_verb(addr, who, &path, &anns, verb, 2).await;
            assert_eq!(status, "403", "{verb}");
        }
    }
    let seen = expect_ok(call(addr, &drawer, "GET", &format!("{path}/{anns}"), b"").await).await;
    assert_eq!(
        text_of(&seen, "state"),
        "finished",
        "still waiting for a drawer"
    );
}

#[tokio::test]
async fn verify_counts_do_not_cross_organisations() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let other = bootstrap(&pool, &ring).await;
    let (_s, other_design) = a_scope_and_design(&pool, &other).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);
    let other_path = counts_path(&other, other_design);

    let mine = start_count(addr, &ann, &path, None).await;
    scan_found(addr, &ann, &path, &mine, "FOC2145X0AB", 1).await;
    let theirs = start_count(addr, &other.steward, &other_path, None).await;

    // The other organisation's steward lists their own design: only their own count.
    let (status, body) = call(addr, &other.steward, "GET", &other_path, b"").await;
    assert_eq!(status, "200");
    let list = list_of(&body);
    assert_eq!(list.len(), 1);
    assert_eq!(text_of(&list[0], "id"), theirs);
    // They cannot reach this organisation's design or count by any path.
    for p in [
        counts_path(&estate, design),
        format!("{}/{mine}", counts_path(&estate, design)),
        format!("{}/{mine}", counts_path(&other, design)),
        counts_path(&other, design),
        verified_path(&other, design),
    ] {
        let (status, _) = call(addr, &other.steward, "GET", &p, b"").await;
        assert_ne!(status, "200", "{p}");
    }

    // Under the app role, the policies themselves: the tenant sees its own rows and no others.
    let org = estate.organisation.to_string();
    let other_org = other.organisation.to_string();
    let visible = |tenant: Option<String>, table: &'static str| {
        let pool = pool.clone();
        async move {
            let mut conn = pool.get().await.unwrap();
            let tx = conn.transaction().await.unwrap();
            if let Some(t) = tenant {
                tx.execute("SELECT set_config('app.tenant_id', $1, true)", &[&t])
                    .await
                    .unwrap();
            }
            let n: i64 = tx
                .query_one(&format!("SELECT count(*) FROM {table}"), &[])
                .await
                .unwrap()
                .get(0);
            n
        }
    };
    assert_eq!(visible(Some(org.clone()), "verify_counts").await, 1);
    assert_eq!(visible(Some(org.clone()), "verify_scans").await, 1);
    assert_eq!(visible(Some(other_org.clone()), "verify_counts").await, 1);
    assert_eq!(visible(Some(other_org.clone()), "verify_scans").await, 0);
    assert_eq!(
        visible(None, "verify_counts").await,
        0,
        "no tenant, no rows"
    );
    assert_eq!(visible(None, "verify_scans").await, 0, "no tenant, no rows");
    // And a row cannot be written into another tenant.
    let id = fathom_server::ids::new_ulid().to_string();
    let insert = "INSERT INTO verify_counts \
        (organisation_id, id, design_id, scope_kind, scope, started_by, ciphertext, nonce, \
         key_epoch) \
        VALUES ($1, $2, $3, 'rack', 'rack:01JABCDEFGHJKMNPQRSTVWXYZ0', $4, '\\x00'::bytea, \
                decode('000000000000000000000000', 'hex'), 1)";
    let (dsn, ann_id) = (design.to_string(), ann.account.to_string());
    let attempt = run_as_app(
        &pool,
        &other_org,
        &ann_id,
        &[(insert, &[&org, &id, &dsn, &ann_id])],
    )
    .await;
    assert!(attempt.is_err(), "another tenant's organisation id");
}

#[tokio::test]
async fn verify_counts_are_capped_per_starter_per_design_and_while_waiting() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let carol = a_member_with(&pool, &ring, &estate, "carol", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);
    let body = count_body("rack", A_RACK, None);

    // Five open counts each, then the sixth is refused; someone else is not held back.
    let mut first = String::new();
    for n in 0..5 {
        let id = start_count(addr, &ann, &path, None).await;
        if n == 0 {
            first = id;
        }
    }
    let (status, text) = call(addr, &ann, "POST", &path, &body).await;
    assert_eq!(status, "429", "{}", String::from_utf8_lossy(&text));
    assert!(String::from_utf8_lossy(&text).contains("5 counts open"));
    start_count(addr, &bob, &path, None).await;
    // Finishing one frees a place.
    expect_ok(count_verb(addr, &ann, &path, &first, "finish", 1).await).await;
    start_count(addr, &ann, &path, None).await;

    // The design-wide cap on open counts: fill it to 50 directly, then one more is refused.
    let client = support::superuser_client_on_test_database().await;
    let org = estate.organisation.to_string();
    let fill = |state: &'static str, n: i64| {
        let client = &client;
        let (org, dsn, bob) = (org.clone(), design.to_string(), bob.account.to_string());
        async move {
            client
                .execute(
                    "INSERT INTO verify_counts \
                     (organisation_id, id, design_id, scope_kind, scope, started_by, state, \
                      finished_at, ciphertext, nonce, key_epoch) \
                     SELECT $1, substr(md5(random()::text || g::text), 1, 26), $2, 'rack', \
                            'rack:' || lpad(g::text, 26, '0'), $3, $4, \
                            CASE WHEN $4 = 'open' THEN NULL ELSE now() END, '\\x00'::bytea, \
                            decode('000000000000000000000000', 'hex'), 1 \
                     FROM generate_series(1, $5::bigint) g",
                    &[&org, &dsn, &bob, &state, &n],
                )
                .await
                .unwrap();
        }
    };
    let open_now: i64 = client
        .query_one(
            "SELECT count(*) FROM verify_counts WHERE organisation_id = $1 AND state = 'open'",
            &[&org],
        )
        .await
        .unwrap()
        .get(0);
    fill("open", 50 - open_now).await;
    let (status, text) = call(addr, &carol, "POST", &path, &body).await;
    assert_eq!(status, "429", "{}", String::from_utf8_lossy(&text));
    assert!(String::from_utf8_lossy(&text).contains("as many counts open"));

    // The ceiling on counts waiting, open or finished: finish the fillers, top up to 200.
    client
        .execute(
            "UPDATE verify_counts SET state = 'finished', finished_at = now() \
             WHERE organisation_id = $1 AND started_by = $2 AND state = 'open'",
            &[&org, &bob.account.to_string()],
        )
        .await
        .unwrap();
    let waiting: i64 = client
        .query_one(
            "SELECT count(*) FROM verify_counts WHERE organisation_id = $1 \
             AND state IN ('open', 'finished')",
            &[&org],
        )
        .await
        .unwrap()
        .get(0);
    fill("finished", 200 - waiting).await;
    let (status, text) = call(addr, &carol, "POST", &path, &body).await;
    assert_eq!(status, "429", "{}", String::from_utf8_lossy(&text));
    assert!(String::from_utf8_lossy(&text).contains("counts waiting"));
}

#[tokio::test]
async fn verify_scans_are_capped_per_count() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);
    let full = start_count(addr, &ann, &path, None).await;
    let other = start_count(addr, &ann, &path, None).await;

    // 2000 in one count, put there directly, then the next is refused.
    let client = support::superuser_client_on_test_database().await;
    client
        .execute(
            "INSERT INTO verify_scans \
             (organisation_id, id, count_id, scanned_by, bucket, node, ciphertext, nonce, \
              key_epoch) \
             SELECT $1, lpad(g::text, 26, '0'), $2, $3, 'found', \
                    'chassis:' || lpad(g::text, 26, '0'), '\\x00'::bytea, \
                    decode('000000000000000000000000', 'hex'), 1 \
             FROM generate_series(1, 2000) g",
            &[
                &estate.organisation.to_string(),
                &full,
                &ann.account.to_string(),
            ],
        )
        .await
        .unwrap();
    let (status, text) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{full}/scans"),
        &scan_body("FOC2145X0AB", "unknown", None),
    )
    .await;
    assert_eq!(status, "429", "{}", String::from_utf8_lossy(&text));
    assert!(String::from_utf8_lossy(&text).contains("2000 scans"));
    // Another count is not held back by it.
    scan_found(addr, &ann, &path, &other, "FOC2145X0AB", 1).await;
}

#[tokio::test]
async fn verify_bodies_are_checked_real_labels_pass_and_a_wifi_code_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);
    let id = start_count(addr, &ann, &path, None).await;
    let scans = format!("{path}/{id}/scans");
    let u = "01JABCDEFGHJKMNPQRSTVWXYZ0";

    // Starting: the scope is a node of the kind its scope kind names.
    for (what, kind, scope, note, want) in [
        ("a room", "room", format!("room:{u}"), None, "200"),
        ("a store", "store", format!("store:{u}"), None, "200"),
        (
            "a site is its premises",
            "site",
            format!("premises:{u}"),
            None,
            "200",
        ),
        (
            "a site named as a site",
            "site",
            format!("site:{u}"),
            None,
            "400",
        ),
        (
            "a rack for a room",
            "room",
            format!("rack:{u}"),
            None,
            "400",
        ),
        (
            "an unknown scope kind",
            "floor",
            format!("room:{u}"),
            None,
            "400",
        ),
        (
            "lowercase ulid",
            "rack",
            format!("rack:{}", u.to_lowercase()),
            None,
            "400",
        ),
        ("no ulid", "rack", "rack:".to_string(), None, "400"),
        ("an empty scope", "rack", String::new(), None, "400"),
        (
            "a secret in the note",
            "rack",
            A_RACK.to_string(),
            Some("enable secret cisco123"),
            "422",
        ),
        (
            "a bidi note",
            "rack",
            A_RACK.to_string(),
            Some("a\u{202e}b"),
            "400",
        ),
        (
            "a long note",
            "rack",
            A_RACK.to_string(),
            Some(&format!("{}abc", "ab ".repeat(166))),
            "400",
        ),
    ] {
        // Each starts one (or is refused); an open count per starter is capped at 5, so finish
        // what was made to keep the cap out of the way.
        let (status, body) = call(addr, &ann, "POST", &path, &count_body(kind, &scope, note)).await;
        assert_eq!(status, want, "{what}: {}", String::from_utf8_lossy(&body));
        if status == "200" {
            let made = text_of(&parsed(&body), "id");
            let (s, _) = count_verb(addr, &ann, &path, &made, "finish", 1).await;
            assert_eq!(s, "200");
        }
    }
    // An unknown body key is malformed, not ignored; so is a missing scope.
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &path,
        &canon(vec![
            ("scopeKind", jstr("rack")),
            ("scope", jstr(A_RACK)),
            ("who", jstr("me")),
        ]),
    )
    .await;
    assert_eq!(status, "400");
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &path,
        &canon(vec![("scopeKind", jstr("rack"))]),
    )
    .await;
    assert_eq!(status, "400");

    // What real labels carry is accepted as read.
    let label = "https://fathom.example.org/scan#01JQZ0000000000000000000D1/rack:01JQZ0000000000000000000R1";
    for read in [
        "FOC2145X0AB",
        "FDO21470LKQ",
        "CW0216AF0123",
        "7XK9Q53",
        "00:1A:2B:3C:4D:5E",
        "001A2B3C4D5E",
        "012345678905",
        "SFP-10G-LR",
        "WS-C3850-48P",
        label,
    ] {
        let (status, body) = call(
            addr,
            &ann,
            "POST",
            &scans,
            &scan_body(read, "found", Some(&a_node(1))),
        )
        .await;
        assert_eq!(status, "200", "{read}: {}", String::from_utf8_lossy(&body));
        assert_eq!(text_of(&parsed(&body), "read"), read);
    }
    // A Wi-Fi join code is refused, and the words say so; so is a credential in device syntax.
    let (status, body) = call(
        addr,
        &ann,
        "POST",
        &scans,
        &scan_body("WIFI:T:WPA;S:closet;P:hunter2-pass;;", "unknown", None),
    )
    .await;
    assert_eq!(status, "422");
    assert!(String::from_utf8_lossy(&body).contains("Wi-Fi"));
    for read in [
        "wifi:T:WPA;S:closet;P:hunter2-pass;;",
        "enable secret cisco123",
        "snmp-server community public RO",
    ] {
        let (status, body) = call(
            addr,
            &ann,
            "POST",
            &scans,
            &scan_body(read, "unknown", None),
        )
        .await;
        assert_eq!(status, "422", "{read}: {}", String::from_utf8_lossy(&body));
    }
    // Shape: bucket and node agree; nothing blank, too long or invisible.
    for (what, read, bucket, node) in [
        ("an unknown bucket", "x1", "missing", Some(a_node(1))),
        ("found with no node", "x1", "found", None),
        ("unknown with a node", "x1", "unknown", Some(a_node(1))),
        (
            "a node that is no id",
            "x1",
            "found",
            Some("chassis:x".to_string()),
        ),
        (
            "an edge id",
            "x1",
            "found",
            Some(format!("has-chassis:{u}")),
        ),
        (
            "a made-up kind",
            "x1",
            "found",
            Some(format!("nonsense:{u}")),
        ),
        ("nothing read", "  ", "unknown", None),
        ("too long", &"1".repeat(201), "unknown", None),
        ("a control character", "a\u{7}b", "unknown", None),
        ("a bidi override", "a\u{202e}b", "unknown", None),
    ] {
        let (status, body) = call(
            addr,
            &ann,
            "POST",
            &scans,
            &scan_body(read, bucket, node.as_deref()),
        )
        .await;
        assert_eq!(status, "400", "{what}: {}", String::from_utf8_lossy(&body));
    }
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &scans,
        &canon(vec![("read", jstr("x1"))]),
    )
    .await;
    assert_eq!(status, "400", "no bucket");
    // A count id that is no ULID, and one that is not there.
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/not-a-ulid/scans"),
        &scan_body("x1", "unknown", None),
    )
    .await;
    assert_eq!(status, "400");
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{}/scans", fathom_server::ids::new_ulid()),
        &scan_body("x1", "unknown", None),
    )
    .await;
    assert_eq!(status, "404");
}

#[tokio::test]
async fn verify_a_scan_is_sealed_at_rest_and_bound_to_its_row() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);

    let note = "Behind the Hartwell blanking plate";
    let id = start_count(addr, &ann, &path, Some(note)).await;
    let read = "ZQX-7741-UNIQUE-READ";
    scan_found(addr, &ann, &path, &id, read, 3).await;
    scan_found(addr, &ann, &path, &id, "ZQX-7742-OTHER-READ", 4).await;

    let client = support::superuser_client_on_test_database().await;
    let scans = client
        .query(
            "SELECT t::text, ciphertext, nonce, id FROM verify_scans t \
             WHERE count_id = $1 ORDER BY created_at, id",
            &[&id],
        )
        .await
        .unwrap();
    assert_eq!(scans.len(), 2);
    let (rendered, ciphertext, nonce, first): (String, Vec<u8>, Vec<u8>, String) = (
        scans[0].get(0),
        scans[0].get(1),
        scans[0].get(2),
        scans[0].get(3),
    );
    let second: String = scans[1].get(3);
    for needle in [read, "UNIQUE", "7741"] {
        assert!(!rendered.contains(needle), "{needle} in {rendered}");
        assert!(
            !ciphertext
                .windows(needle.len())
                .any(|w| w == needle.as_bytes()),
            "{needle} in the ciphertext"
        );
    }
    assert!(rendered.contains("found"), "the bucket is a plain column");
    assert!(rendered.contains(&a_node(3)), "the node is a plain column");
    let counts = client
        .query_one(
            "SELECT t::text, ciphertext FROM verify_counts t WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    let rendered: String = counts.get(0);
    let count_ciphertext: Vec<u8> = counts.get(1);
    for needle in ["Hartwell", "blanking", note] {
        assert!(!rendered.contains(needle), "{needle} in {rendered}");
        assert!(
            !count_ciphertext
                .windows(needle.len())
                .any(|w| w == needle.as_bytes()),
            "{needle} in the count's ciphertext"
        );
    }

    // It opens, for those who may see it.
    let one = expect_ok(call(addr, &drawer, "GET", &format!("{path}/{id}"), b"").await).await;
    assert_eq!(text_of(&one, "note"), note);

    // Sealed bytes moved onto another scan of the same count do not open.
    client
        .execute(
            "UPDATE verify_scans SET ciphertext = $1, nonce = $2 WHERE id = $3",
            &[&ciphertext, &nonce, &second],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &format!("{path}/{id}"), b"").await;
    assert_eq!(status, "500");
    // Put the second back as it was by moving the first's bytes home and re-reading both.
    let other_bytes: Vec<u8> = scans[1].get(1);
    let other_nonce: Vec<u8> = scans[1].get(2);
    client
        .execute(
            "UPDATE verify_scans SET ciphertext = $1, nonce = $2 WHERE id = $3",
            &[&other_bytes, &other_nonce, &second],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &format!("{path}/{id}"), b"").await;
    assert_eq!(status, "200", "restored rows open again");
    // The same bytes under another bucket, another node or another scanner do not open either.
    for change in [
        "UPDATE verify_scans SET bucket = 'repeat' WHERE id = $1",
        "UPDATE verify_scans SET node = 'chassis:01JABCDEFGHJKMNPQRSTVWXYZ9' WHERE id = $1",
        "UPDATE verify_scans SET scanned_by = (SELECT id FROM accounts WHERE id <> verify_scans.scanned_by LIMIT 1) WHERE id = $1",
    ] {
        let was = client
            .query_one(
                "SELECT bucket, node, scanned_by FROM verify_scans WHERE id = $1",
                &[&first],
            )
            .await
            .unwrap();
        client.execute(change, &[&first]).await.unwrap();
        let (status, _) = call(addr, &drawer, "GET", &format!("{path}/{id}"), b"").await;
        assert_eq!(status, "500", "{change}");
        client
            .execute(
                "UPDATE verify_scans SET bucket = $2, node = $3, scanned_by = $4 WHERE id = $1",
                &[
                    &first,
                    &was.get::<_, String>(0),
                    &was.get::<_, Option<String>>(1),
                    &was.get::<_, String>(2),
                ],
            )
            .await
            .unwrap();
        let (status, _) = call(addr, &drawer, "GET", &format!("{path}/{id}"), b"").await;
        assert_eq!(status, "200", "restored after {change}");
    }
    // The count's note is bound to its scope.
    client
        .execute(
            "UPDATE verify_counts SET scope = 'rack:01JABCDEFGHJKMNPQRSTVWXYZ9' WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(status, "500", "the scope is bound into the sealed note");
}

#[tokio::test]
async fn verify_a_decision_needs_a_finished_count_at_its_version() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (_other_scope, other_design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);

    let one = start_count(addr, &ann, &path, None).await;
    scan_found(addr, &ann, &path, &one, "FOC2145X0AB", 1).await;
    // An open count cannot be decided, whoever asks.
    for verb in ["accept", "dismiss"] {
        let (status, _) = count_verb(addr, &drawer, &path, &one, verb, 1).await;
        assert_eq!(status, "409", "{verb} of an open count");
    }
    // Finishing: a stale version, then another reader (it is not theirs), then the starter.
    let (status, _) = count_verb(addr, &ann, &path, &one, "finish", 9).await;
    assert_eq!(status, "409");
    let (status, _) = count_verb(addr, &bob, &path, &one, "finish", 1).await;
    assert_eq!(status, "404");
    let fin = expect_ok(count_verb(addr, &ann, &path, &one, "finish", 1).await).await;
    assert_eq!(text_of(&fin, "state"), "finished");
    assert_eq!(int_of(&fin, "version"), 2);
    assert!(matches!(fin["finishedAt"], fathom_canon::Json::Int(_)));
    assert_eq!(fin["decidedBy"], fathom_canon::Json::Null);
    // It is finished: no more scans, no second finish.
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{one}/scans"),
        &scan_body("FDO21470LKQ", "unknown", None),
    )
    .await;
    assert_eq!(status, "409", "a scan into a finished count");
    let (status, _) = count_verb(addr, &ann, &path, &one, "finish", 2).await;
    assert_eq!(status, "409");

    // Deciding: a stale version changes nothing; a count of another design is not found.
    let (status, _) = count_verb(addr, &drawer, &path, &one, "accept", 1).await;
    assert_eq!(status, "409");
    let (status, _) = count_verb(
        addr,
        &drawer,
        &counts_path(&estate, other_design),
        &one,
        "accept",
        2,
    )
    .await;
    assert_eq!(status, "404");
    let done = expect_ok(count_verb(addr, &drawer, &path, &one, "accept", 2).await).await;
    assert_eq!(text_of(&done, "state"), "accepted");
    assert_eq!(text_of(&done, "decidedBy"), drawer.account.to_string());
    assert_eq!(int_of(&done, "version"), 3);
    // Once decided, nothing more: not again, not the other way, by anyone with Draw.
    for (verb, version) in [("accept", 2), ("accept", 3), ("dismiss", 3), ("finish", 3)] {
        let (status, _) = count_verb(addr, &drawer, &path, &one, verb, version).await;
        assert_eq!(status, "409", "{verb} at {version}");
    }
    // A scan into it is refused too.
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{one}/scans"),
        &scan_body("FDO21470LKQ", "unknown", None),
    )
    .await;
    assert_eq!(status, "409");

    // No such count is a plain 404 to someone who may decide.
    let (status, _) = count_verb(
        addr,
        &drawer,
        &path,
        &fathom_server::ids::new_ulid().to_string(),
        "accept",
        1,
    )
    .await;
    assert_eq!(status, "404");

    // Someone with Draw may finish another person's count, and accept their own (owner decision
    // r29 q2: they could make the same edits by hand).
    let two = start_count(addr, &ann, &path, None).await;
    let fin = expect_ok(count_verb(addr, &drawer, &path, &two, "finish", 1).await).await;
    assert_eq!(text_of(&fin, "state"), "finished");
    let mine = start_count(addr, &drawer, &path, None).await;
    expect_ok(count_verb(addr, &drawer, &path, &mine, "finish", 1).await).await;
    let own = expect_ok(count_verb(addr, &drawer, &path, &mine, "accept", 2).await).await;
    assert_eq!(text_of(&own, "state"), "accepted");
    assert_eq!(text_of(&own, "startedBy"), text_of(&own, "decidedBy"));

    // The Draw list: everything open or finished, and the decided ones, marked.
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    let states: Vec<String> = list_of(&body).iter().map(|c| text_of(c, "state")).collect();
    assert_eq!(states, ["accepted", "finished", "accepted"]);
}

#[tokio::test]
async fn verify_dismissing_a_count_empties_the_note_and_every_scan_but_keeps_the_rows_bound() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);

    let gone = start_count(
        addr,
        &ann,
        &path,
        Some("Behind the Hartwell blanking plate"),
    )
    .await;
    let kept = start_count(addr, &ann, &path, Some("Second shelf")).await;
    scan_found(addr, &ann, &path, &gone, "ZQX-7741-UNIQUE-READ", 1).await;
    scan_found(addr, &ann, &path, &gone, "ZQX-7742-OTHER-READ", 2).await;
    scan_found(addr, &ann, &path, &kept, "ZQX-7743-KEPT-READ", 3).await;
    for id in [&gone, &kept] {
        expect_ok(count_verb(addr, &ann, &path, id, "finish", 1).await).await;
    }

    let client = support::superuser_client_on_test_database().await;
    let bytes = |count: &'static str| {
        let (client, gone, kept) = (&client, gone.clone(), kept.clone());
        async move {
            let mut out: Vec<Vec<u8>> = Vec::new();
            for id in [&gone, &kept] {
                let row = client
                    .query_one("SELECT ciphertext FROM verify_counts WHERE id = $1", &[id])
                    .await
                    .unwrap();
                out.push(row.get(0));
                for s in client
                    .query(
                        "SELECT ciphertext FROM verify_scans WHERE count_id = $1 ORDER BY id",
                        &[id],
                    )
                    .await
                    .unwrap()
                {
                    out.push(s.get(0));
                }
            }
            let _ = count;
            out
        }
    };
    let before = bytes("before").await;
    assert_eq!(before.len(), 5);

    let done = expect_ok(count_verb(addr, &drawer, &path, &gone, "dismiss", 2).await).await;
    assert_eq!(text_of(&done, "state"), "dismissed");
    assert_eq!(text_of(&done, "note"), "", "the answer carries no note");
    assert_eq!(text_of(&done, "decidedBy"), drawer.account.to_string());

    // Every sealed body of the dismissed count was replaced; the other count's were not.
    let after = bytes("after").await;
    assert_ne!(before[0], after[0], "the note was re-sealed");
    assert_ne!(before[1], after[1], "a scan was re-sealed");
    assert_ne!(before[2], after[2], "a scan was re-sealed");
    assert_eq!(before[3], after[3], "the other count's note is untouched");
    assert_eq!(before[4], after[4], "the other count's scan is untouched");

    // It opens, and to nothing, for both the drawer and the reader who made it; its scans keep
    // their bucket and node and read as empty.
    for who in [&drawer, &ann] {
        let one = expect_ok(call(addr, who, "GET", &format!("{path}/{gone}"), b"").await).await;
        assert_eq!(text_of(&one, "state"), "dismissed");
        assert_eq!(text_of(&one, "note"), "");
        let scans = match &one["scans"] {
            fathom_canon::Json::Arr(items) => items.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(scans.len(), 2);
        for s in scans {
            let fathom_canon::Json::Obj(s) = s else {
                panic!()
            };
            assert_eq!(text_of(&s, "read"), "");
            assert_eq!(text_of(&s, "bucket"), "found");
            assert!(text_of(&s, "node").starts_with("chassis:"));
        }
        let live = expect_ok(call(addr, who, "GET", &format!("{path}/{kept}"), b"").await).await;
        assert_eq!(text_of(&live, "note"), "Second shelf");
    }
    // What the rows hold now has no trace of what was read.
    let rendered: String = client
        .query_one(
            "SELECT string_agg(t::text, ' ') FROM verify_scans t WHERE count_id = $1",
            &[&gone],
        )
        .await
        .unwrap()
        .get(0);
    assert!(!rendered.contains("UNIQUE") && !rendered.contains("OTHER"));
}

#[tokio::test]
async fn verify_last_verified_comes_only_from_accepted_counts_and_found_or_elsewhere_scans() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (_other_scope, other_design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);
    let verified = verified_path(&estate, design);
    let nodes = |body: &[u8]| -> Vec<(String, String)> {
        list_of(body)
            .iter()
            .map(|v| (text_of(v, "node"), text_of(v, "byName")))
            .collect()
    };

    // Nothing is verified until a count is accepted: not while open, not when finished.
    let a = start_count(addr, &ann, &path, None).await;
    scan_found(addr, &ann, &path, &a, "FOC2145X0AB", 1).await;
    for (read, bucket, node) in [
        ("7XK9Q53", "elsewhere", Some(a_node(2))),
        ("012345678905", "unknown", None),
        ("FDO21470LKQ", "repeat", Some(a_node(6))),
        ("FOC2145X0AB", "repeat", Some(a_node(1))),
    ] {
        expect_ok(
            call(
                addr,
                &ann,
                "POST",
                &format!("{path}/{a}/scans"),
                &scan_body(read, bucket, node.as_deref()),
            )
            .await,
        )
        .await;
    }
    scan_found(addr, &ann, &path, &a, "CW0216AF0123", 5).await;
    let (status, body) = call(addr, &drawer, "GET", &verified, b"").await;
    assert_eq!(status, "200");
    assert!(list_of(&body).is_empty(), "an open count verifies nothing");
    expect_ok(count_verb(addr, &ann, &path, &a, "finish", 1).await).await;
    let (_, body) = call(addr, &drawer, "GET", &verified, b"").await;
    assert!(
        list_of(&body).is_empty(),
        "a finished count verifies nothing"
    );

    // A dismissed count and an open one verify nothing either.
    let dismissed = start_count(addr, &bob, &path, None).await;
    scan_found(addr, &bob, &path, &dismissed, "WS-C3850-48P", 7).await;
    expect_ok(count_verb(addr, &bob, &path, &dismissed, "finish", 1).await).await;
    expect_ok(count_verb(addr, &drawer, &path, &dismissed, "dismiss", 2).await).await;
    let open = start_count(addr, &bob, &path, None).await;
    scan_found(addr, &bob, &path, &open, "SFP-10G-LR", 8).await;
    // And a count on another design is not this design's.
    let elsewhere = {
        let p = counts_path(&estate, other_design);
        let id = start_count(addr, &ann, &p, None).await;
        scan_found(addr, &ann, &p, &id, "FOC2145X0AB", 9).await;
        expect_ok(count_verb(addr, &ann, &p, &id, "finish", 1).await).await;
        expect_ok(count_verb(addr, &drawer, &p, &id, "accept", 2).await).await;
        p
    };
    let _ = elsewhere;
    let (_, body) = call(addr, &drawer, "GET", &verified, b"").await;
    assert!(list_of(&body).is_empty());

    // Accepted: only the found and elsewhere scans count, one row for each node.
    expect_ok(count_verb(addr, &drawer, &path, &a, "accept", 2).await).await;
    let (_, body) = call(addr, &drawer, "GET", &verified, b"").await;
    assert_eq!(
        nodes(&body),
        [
            (a_node(1), "ann".to_string()),
            (a_node(2), "ann".to_string()),
            (a_node(5), "ann".to_string()),
        ],
        "unknown and repeat scans, and node 6 seen only as a repeat, count for nothing"
    );
    let before = list_of(&body);
    let first_at = int_of(&before[0], "at");
    assert!(first_at > 0);
    assert_eq!(text_of(&before[0], "by"), ann.account.to_string());

    // A later accepted count that finds a node again is the newest, and by someone else.
    let b = start_count(addr, &bob, &path, None).await;
    scan_found(addr, &bob, &path, &b, "FOC2145X0AB", 1).await;
    expect_ok(count_verb(addr, &bob, &path, &b, "finish", 1).await).await;
    expect_ok(count_verb(addr, &drawer, &path, &b, "accept", 2).await).await;
    // Any reader may ask, and sees every node.
    let (status, body) = call(addr, &ann, "GET", &verified, b"").await;
    assert_eq!(status, "200");
    let after = list_of(&body);
    assert_eq!(after.len(), 3);
    assert_eq!(
        (text_of(&after[0], "node"), text_of(&after[0], "byName")),
        (a_node(1), "bob".to_string())
    );
    assert!(int_of(&after[0], "at") >= first_at);
    assert_eq!(text_of(&after[1], "byName"), "ann");
}

#[tokio::test]
async fn verify_the_app_role_cannot_delete_or_rewrite_a_count_or_a_scan() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = counts_path(&estate, design);
    let count = start_count(addr, &ann, &path, None).await;
    scan_found(addr, &ann, &path, &count, "FOC2145X0AB", 1).await;
    let client = support::superuser_client_on_test_database().await;
    let scan: String = client
        .query_one("SELECT id FROM verify_scans WHERE count_id = $1", &[&count])
        .await
        .unwrap()
        .get(0);

    // Each statement in its own tenant-scoped transaction: a refused one aborts its own.
    let attempt = |sql: String, id: String| {
        let pool = pool.clone();
        let tenant = estate.organisation.to_string();
        async move {
            let mut conn = pool.get().await.unwrap();
            let tx = conn.transaction().await.unwrap();
            tx.execute("SELECT set_config('app.tenant_id', $1, true)", &[&tenant])
                .await
                .unwrap();
            tx.execute(sql.as_str(), &[&id]).await
        }
    };
    assert!(attempt(
        "DELETE FROM verify_counts WHERE id = $1".into(),
        count.clone()
    )
    .await
    .is_err());
    assert!(attempt(
        "DELETE FROM verify_scans WHERE id = $1".into(),
        scan.clone()
    )
    .await
    .is_err());
    for column in [
        "started_by",
        "scope_kind",
        "scope",
        "design_id",
        "created_at",
        "organisation_id",
        "id",
    ] {
        let sql = format!("UPDATE verify_counts SET {column} = {column} WHERE id = $1");
        assert!(
            attempt(sql, count.clone()).await.is_err(),
            "the app role must not write verify_counts.{column}"
        );
    }
    for column in [
        "state",
        "finished_at",
        "decided_by",
        "decided_at",
        "version",
        "ciphertext",
        "nonce",
        "key_epoch",
    ] {
        let sql = format!("UPDATE verify_counts SET {column} = {column} WHERE id = $1");
        assert!(
            attempt(sql, count.clone()).await.is_ok(),
            "the app role writes verify_counts.{column}"
        );
    }
    for column in [
        "scanned_by",
        "count_id",
        "bucket",
        "node",
        "created_at",
        "organisation_id",
        "id",
    ] {
        let sql = format!("UPDATE verify_scans SET {column} = {column} WHERE id = $1");
        assert!(
            attempt(sql, scan.clone()).await.is_err(),
            "the app role must not write verify_scans.{column}"
        );
    }
    for column in ["ciphertext", "nonce", "key_epoch"] {
        let sql = format!("UPDATE verify_scans SET {column} = {column} WHERE id = $1");
        assert!(
            attempt(sql, scan.clone()).await.is_ok(),
            "the app role writes verify_scans.{column}"
        );
    }
}

#[tokio::test]
async fn verify_the_database_binds_the_starter_scanner_and_decider_to_the_session_account() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Draw)).await;

    let insert = "INSERT INTO verify_counts \
        (organisation_id, id, design_id, scope_kind, scope, started_by, ciphertext, nonce, \
         key_epoch) \
        VALUES ($1, $2, $3, 'rack', 'rack:01JABCDEFGHJKMNPQRSTVWXYZ0', $4, '\\x00'::bytea, \
                decode('000000000000000000000000', 'hex'), 1)";
    let scan = "INSERT INTO verify_scans \
        (organisation_id, id, count_id, scanned_by, bucket, node, ciphertext, nonce, key_epoch) \
        VALUES ($1, $2, $3, $4, 'found', 'chassis:01JABCDEFGHJKMNPQRSTVWXYZ1', '\\x00'::bytea, \
                decode('000000000000000000000000', 'hex'), 1)";
    let finish = "UPDATE verify_counts SET state = 'finished', finished_at = now() WHERE id = $1";
    let decide = "UPDATE verify_counts SET state = 'accepted', decided_by = $2, \
                  decided_at = now() WHERE id = $1";
    let org = estate.organisation.to_string();
    let (ann_id, bob_id) = (ann.account.to_string(), bob.account.to_string());
    let dsn = design.to_string();
    let id1 = fathom_server::ids::new_ulid().to_string();
    let scan1 = fathom_server::ids::new_ulid().to_string();

    // Someone else's name as the starter: refused. Their own: accepted.
    assert!(
        run_as_app(
            &pool,
            &org,
            &ann_id,
            &[(insert, &[&org, &id1, &dsn, &bob_id])]
        )
        .await
        .is_err(),
        "a starter other than the session account"
    );
    run_as_app(
        &pool,
        &org,
        &ann_id,
        &[(insert, &[&org, &id1, &dsn, &ann_id])],
    )
    .await
    .expect("own starter");
    // The same for a scan.
    assert!(
        run_as_app(
            &pool,
            &org,
            &ann_id,
            &[(scan, &[&org, &scan1, &id1, &bob_id])]
        )
        .await
        .is_err(),
        "a scanner other than the session account"
    );
    run_as_app(
        &pool,
        &org,
        &bob_id,
        &[(scan, &[&org, &scan1, &id1, &bob_id])],
    )
    .await
    .expect("own scanner, another person's count");
    // A count is born open: one inserted already decided is refused by the policy.
    let born_decided = "INSERT INTO verify_counts \
        (organisation_id, id, design_id, scope_kind, scope, started_by, state, finished_at, \
         decided_by, decided_at, ciphertext, nonce, key_epoch) \
        VALUES ($1, $2, $3, 'rack', 'rack:01JABCDEFGHJKMNPQRSTVWXYZ0', $4, 'accepted', now(), \
                $4, now(), '\\x00'::bytea, decode('000000000000000000000000', 'hex'), 1)";
    let id2 = fathom_server::ids::new_ulid().to_string();
    assert!(
        run_as_app(
            &pool,
            &org,
            &ann_id,
            &[(born_decided, &[&org, &id2, &dsn, &ann_id])]
        )
        .await
        .is_err(),
        "a count born decided"
    );
    // Deciding it in anyone else's name: refused. In the session account's own: accepted.
    run_as_app(&pool, &org, &ann_id, &[(finish, &[&id1])])
        .await
        .expect("finish");
    assert!(
        run_as_app(&pool, &org, &ann_id, &[(decide, &[&id1, &bob_id])])
            .await
            .is_err(),
        "a decider other than the session account"
    );
    run_as_app(&pool, &org, &bob_id, &[(decide, &[&id1, &bob_id])])
        .await
        .expect("own decision");

    // The database's own checks, whatever the policies say (as the superuser, which they do not bind).
    let client = support::superuser_client_on_test_database().await;
    let bad_count = |scope_kind: &'static str, scope: &'static str| {
        let (client, org, dsn, ann_id) = (&client, org.clone(), dsn.clone(), ann_id.clone());
        async move {
            client
                .execute(
                    "INSERT INTO verify_counts \
                     (organisation_id, id, design_id, scope_kind, scope, started_by, ciphertext, \
                      nonce, key_epoch) \
                     VALUES ($1, $2, $3, $4, $5, $6, '\\x00'::bytea, \
                             decode('000000000000000000000000', 'hex'), 1)",
                    &[
                        &org,
                        &fathom_server::ids::new_ulid().to_string(),
                        &dsn,
                        &scope_kind,
                        &scope,
                        &ann_id,
                    ],
                )
                .await
        }
    };
    assert!(
        bad_count("site", "rack:01JABCDEFGHJKMNPQRSTVWXYZ0")
            .await
            .is_err(),
        "a site is premises"
    );
    assert!(bad_count("room", "rack:01JABCDEFGHJKMNPQRSTVWXYZ0")
        .await
        .is_err());
    assert!(bad_count("rack", "rack:01jabcdefghjkmnpqrstvwxyz0")
        .await
        .is_err());
    assert!(bad_count("floor", "rack:01JABCDEFGHJKMNPQRSTVWXYZ0")
        .await
        .is_err());
    assert!(bad_count("site", "premises:01JABCDEFGHJKMNPQRSTVWXYZ0")
        .await
        .is_ok());
    let bad_scan = |bucket: &'static str, node: Option<&'static str>| {
        let (client, org, id1, ann_id) = (&client, org.clone(), id1.clone(), ann_id.clone());
        async move {
            client
                .execute(
                    "INSERT INTO verify_scans \
                     (organisation_id, id, count_id, scanned_by, bucket, node, ciphertext, nonce, \
                      key_epoch) \
                     VALUES ($1, $2, $3, $4, $5, $6, '\\x00'::bytea, \
                             decode('000000000000000000000000', 'hex'), 1)",
                    &[
                        &org,
                        &fathom_server::ids::new_ulid().to_string(),
                        &id1,
                        &ann_id,
                        &bucket,
                        &node,
                    ],
                )
                .await
        }
    };
    assert!(
        bad_scan("unknown", Some("chassis:01JABCDEFGHJKMNPQRSTVWXYZ1"))
            .await
            .is_err()
    );
    assert!(bad_scan("found", None).await.is_err());
    assert!(
        bad_scan("missing", Some("chassis:01JABCDEFGHJKMNPQRSTVWXYZ1"))
            .await
            .is_err()
    );
    assert!(bad_scan("found", Some("not a node")).await.is_err());
    assert!(bad_scan("unknown", None).await.is_ok());
    assert!(
        bad_scan("repeat", Some("chassis:01JABCDEFGHJKMNPQRSTVWXYZ1"))
            .await
            .is_ok()
    );
}

// ---------------------------------------------------------------------------
// The estate index (ADR-0079)
// ---------------------------------------------------------------------------

/// A design with one named device on a chassis with a serial.
/// A device with one port; also the port's id, for a link between sites to name.
fn a_payload_with_a_named_device(seed: u128, hostname: &str, serial: &str) -> (Vec<u8>, String) {
    use fathom_ir::generated::ir_types::{ChassisField, DeviceField, PhysicalPortField};
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "estate fixture")
        .expect("open batch");
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov.clone())
        .expect("device");
    g.set_field(
        device.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier(hostname.into()),
        prov.clone(),
    )
    .expect("hostname");
    let chassis = g
        .insert_node(NodeKind::Chassis, Ulid(seed * 10 + 4), prov.clone())
        .expect("chassis");
    g.set_field(
        chassis.into(),
        ChassisField::Serial.key(),
        scalar::Identifier(serial.into()),
        prov.clone(),
    )
    .expect("serial");
    g.insert_edge(
        EdgeKind::HasChassis,
        Ulid(seed * 10 + 5),
        device,
        chassis,
        prov.clone(),
    )
    .expect("has chassis");
    let port = g
        .insert_node(NodeKind::PhysicalPort, Ulid(seed * 10 + 6), prov.clone())
        .expect("port");
    g.set_field(
        port.into(),
        PhysicalPortField::Label.key(),
        scalar::Text("xe-0/0/1".into()),
        prov.clone(),
    )
    .expect("port label");
    g.insert_edge(EdgeKind::HasPort, Ulid(seed * 10 + 7), chassis, port, prov)
        .expect("has port");
    g.end_batch().expect("close batch");
    (
        fathom_workspace::write_plain(&g).expect("a graph this crate built must write"),
        port.to_string(),
    )
}

/// A design with one access point that broadcasts one Wi-Fi network on VLAN 30 (MOD-10).
fn a_payload_with_a_wifi_network(seed: u128, ssid: &str) -> Vec<u8> {
    use fathom_ir::generated::ir_types::{DeviceField, WifiNetworkField, WifiNetworkSecurity};
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "wifi fixture")
        .expect("open batch");
    let ap = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov.clone())
        .expect("device");
    g.set_field(
        ap.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier("ap-hall".into()),
        prov.clone(),
    )
    .expect("hostname");
    let net = g
        .insert_node(NodeKind::WifiNetwork, Ulid(seed * 10 + 4), prov.clone())
        .expect("network");
    g.set_field(
        net.into(),
        WifiNetworkField::Ssid.key(),
        scalar::Text(ssid.into()),
        prov.clone(),
    )
    .expect("ssid");
    g.set_field(
        net.into(),
        WifiNetworkField::VlanId.key(),
        scalar::VlanId(30),
        prov.clone(),
    )
    .expect("vlan");
    g.set_field(
        net.into(),
        WifiNetworkField::Security.key(),
        WifiNetworkSecurity::from_token("wpa3_personal"),
        prov.clone(),
    )
    .expect("security");
    g.insert_edge(EdgeKind::Broadcasts, Ulid(seed * 10 + 5), ap, net, prov)
        .expect("broadcasts");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// **A Wi-Fi network saved in a design is listed by the estate page for someone who may read
/// that design, with its VLAN, security and access points, and not for someone who may not
/// (MOD-10).** Visibility is the caller's readable designs, as for every other row; the SSID is
/// not stored in the clear.
#[tokio::test]
async fn a_wifi_network_is_listed_for_a_reader_and_not_for_someone_without_read() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    // An SSID is at most 32 octets (the guard on a whole save): a one-letter prefix keeps it under.
    let ssid = unique("W");
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &a_payload_with_a_wifi_network(43, &ssid),
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let page = format!("/organisations/{}/estate/page", estate.organisation);
    let wifi = canon(vec![("kind", jstr("wifi"))]);
    // The rebuild runs after the save goes quiet; poll for it.
    let mut seen = String::new();
    for _ in 0..40 {
        let (status, body) = call(addr, &reader, "POST", &page, &wifi).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        seen = String::from_utf8_lossy(&body).into_owned();
        if seen.contains(&ssid) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(seen.contains(&ssid), "a reader sees the network: {seen}");
    assert!(seen.contains("\"kind\":\"wifi\""), "{seen}");
    assert!(seen.contains("\"vlan\":\"30\""), "{seen}");
    assert!(seen.contains("\"security\":\"wpa3_personal\""), "{seen}");
    assert!(seen.contains("\"aps\":1"), "{seen}");
    assert!(seen.contains("ap-hall"), "{seen}");
    assert!(seen.contains(&design.to_string()), "{seen}");

    let (status, body) = call(addr, &outsider, "POST", &page, &wifi).await;
    assert_eq!(status, "200");
    assert!(
        !String::from_utf8_lossy(&body).contains(&ssid),
        "someone with no grant sees no network: {}",
        String::from_utf8_lossy(&body)
    );

    let search = format!("/organisations/{}/estate/search", estate.organisation);
    let (_, body) = call(
        addr,
        &reader,
        "POST",
        &search,
        &canon(vec![("q", jstr(&ssid)), ("kind", jstr("wifi"))]),
    )
    .await;
    assert!(
        String::from_utf8_lossy(&body).contains(&ssid),
        "found by SSID"
    );
    let (_, body) = call(
        addr,
        &outsider,
        "POST",
        &search,
        &canon(vec![("q", jstr(&ssid))]),
    )
    .await;
    assert!(!String::from_utf8_lossy(&body).contains(&ssid));

    let su = support::superuser_client_on_test_database().await;
    let leaked: i64 = su
        .query_one(
            "SELECT count(*) FROM estate_rows WHERE position($1::bytea IN sealed) > 0",
            &[&ssid.as_bytes()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(leaked, 0, "the SSID is not stored in the clear");
}

/// **A device saved in one design is found by name and by serial from the estate search,
/// and not by someone who cannot read that design.** The index stores neither in the clear.
#[tokio::test]
async fn a_saved_device_is_found_across_the_estate_and_only_by_those_who_may_read_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let hostname = unique("edge-rtr");
    let serial = "JN11F2A3BAFC";
    let (payload, port) = a_payload_with_a_named_device(41, &hostname, serial);
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let search = format!("/organisations/{}/estate/search", estate.organisation);
    let query = |q: &str| canon(vec![("q", jstr(q))]);
    // The rebuild runs after the save goes quiet; poll for it.
    let mut found = String::new();
    for _ in 0..40 {
        let (status, body) = call(
            addr,
            &estate.steward,
            "POST",
            &search,
            &query(&hostname[..12]),
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        found = String::from_utf8_lossy(&body).into_owned();
        if found.contains(&hostname) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(
        found.contains(&hostname),
        "the device is found by a prefix of its name: {found}"
    );
    assert!(found.contains(&design.to_string()), "{found}");
    assert!(found.contains("\"kind\":\"device\""), "{found}");

    let (_, body) = call(
        addr,
        &estate.steward,
        "POST",
        &search,
        &query(&serial.to_lowercase()),
    )
    .await;
    assert!(
        String::from_utf8_lossy(&body).contains(&hostname),
        "found by serial"
    );

    let (status, body) = call(addr, &outsider, "POST", &search, &query(&hostname)).await;
    assert_eq!(status, "200");
    assert!(
        !String::from_utf8_lossy(&body).contains(&hostname),
        "a member with no grant finds nothing: {}",
        String::from_utf8_lossy(&body)
    );

    let page = format!("/organisations/{}/estate/page", estate.organisation);
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &page,
        &canon(vec![("kind", jstr("device"))]),
    )
    .await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains(&hostname));

    let su = support::superuser_client_on_test_database().await;
    let leaked: i64 = su
        .query_one(
            "SELECT count(*) FROM estate_rows WHERE position($1::bytea IN sealed) > 0",
            &[&hostname.as_bytes()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(leaked, 0, "the name is not stored in the clear");

    // Links between sites (ADR-0079 decision 5): the far port is found, a port the design
    // doesn't have is gone, and a design the caller can't read is closed, whether it exists
    // or not.
    let far = format!("/organisations/{}/estate/far", estate.organisation);
    let pair = |d: &str, e: &str| fathom_canon::Json::Arr(vec![jstr(d), jstr(e)]);
    let ends = canon(vec![(
        "ends",
        fathom_canon::Json::Arr(vec![
            pair(&design.to_string(), &port),
            pair(
                &design.to_string(),
                "physical-port:01JNOSUCHPORT000000000000",
            ),
            pair("01JNOSUCHDESIGN00000000000", &port),
        ]),
    )]);
    let (status, body) = call(addr, &estate.steward, "POST", &far, &ends).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let answer = fathom_canon::Json::parse_canonical(&body).expect("canonical JSON");
    let fathom_canon::Json::Obj(answer) = answer else {
        panic!("an object")
    };
    let Some(fathom_canon::Json::Arr(got)) = answer.get("ends") else {
        panic!("ends")
    };
    let field = |i: usize, k: &str| match &got[i] {
        fathom_canon::Json::Obj(m) => match m.get(k) {
            Some(fathom_canon::Json::Str(v)) => v.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    assert_eq!(field(0, "state"), "here");
    assert_eq!(field(0, "device"), hostname);
    assert_eq!(field(0, "port"), "xe-0/0/1");
    assert_eq!(field(1, "state"), "gone");
    assert_eq!(field(2, "state"), "closed");
    let (status, body) = call(addr, &outsider, "POST", &far, &ends).await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(
        !text.contains("\"here\"") && !text.contains(&hostname),
        "a member with no grant learns nothing about the far end: {text}"
    );

    // Sign-off r61: the far port is found through its own term, so a lookup opens only the
    // devices it asks about. A design indexed before those terms (none here now) is read
    // whole, and the far port is still found.
    su.execute(
        "DELETE FROM estate_terms WHERE design_id = $1",
        &[&design.to_string()],
    )
    .await
    .unwrap();
    let (status, body) = call(addr, &estate.steward, "POST", &far, &ends).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("\"here\"") && text.contains(&hostname),
        "an index from before port terms still answers: {text}"
    );
}

// ---------------------------------------------------------------------------
// The Work tab (sign-off r74)
// ---------------------------------------------------------------------------

/// A design with one maintenance plan, assigned to `assignee`, and one closed issue.
fn a_payload_with_work(seed: u128, title: &str, assignee: &str) -> (Vec<u8>, String, String) {
    use fathom_ir::generated::ir_types::{
        IssueField, IssueStage, MaintenancePlanField, MaintenancePlanStage,
    };
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "work fixture")
        .expect("open batch");
    let plan = g
        .insert_node(NodeKind::MaintenancePlan, Ulid(seed * 10 + 1), prov.clone())
        .expect("plan");
    g.set_field(
        plan.into(),
        MaintenancePlanField::Title.key(),
        scalar::Text(title.into()),
        prov.clone(),
    )
    .expect("title");
    g.set_field(
        plan.into(),
        MaintenancePlanField::Stage.key(),
        MaintenancePlanStage::from_token("planned"),
        prov.clone(),
    )
    .expect("stage");
    g.set_field(
        plan.into(),
        MaintenancePlanField::AssignedTo.key(),
        scalar::Text(assignee.into()),
        prov.clone(),
    )
    .expect("assigned");
    g.set_field(
        plan.into(),
        MaintenancePlanField::Ticket.key(),
        scalar::Text("https://jira.example.com/browse/NET-42".into()),
        prov.clone(),
    )
    .expect("ticket");
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 5), prov.clone())
        .expect("device")
        .to_string();
    let issue = g
        .insert_node(NodeKind::Issue, Ulid(seed * 10 + 4), prov.clone())
        .expect("issue");
    for (key, value) in [
        (IssueField::Title.key(), "uplink flapping"),
        (IssueField::Device.key(), device.as_str()),
        (IssueField::OpenedAt.key(), "2026-11-01T10:00:00Z"),
    ] {
        g.set_field(issue.into(), key, scalar::Text(value.into()), prov.clone())
            .expect("issue field");
    }
    g.set_field(
        issue.into(),
        IssueField::Stage.key(),
        IssueStage::from_token("closed"),
        prov,
    )
    .expect("issue stage");
    g.end_batch().expect("close batch");
    (
        fathom_workspace::write_plain(&g).expect("a graph this crate built must write"),
        plan.to_string(),
        issue.to_string(),
    )
}

/// **Every plan and issue in a design reaches the Work tab with a Fathom number, open work and
/// finished work apart, and only for those who may read the design.** The number finds the work
/// from Search, the title is not stored in the clear, and the design's own route names the
/// numbers and who may be assigned there.
#[tokio::test]
async fn work_reaches_the_work_tab_with_a_fathom_number_and_only_for_readers() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let title = unique("junos-upgrade");
    let (payload, plan, issue) = a_payload_with_work(43, &title, &drawer.account.to_string());
    let versions_path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions_path,
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let work = format!("/organisations/{}/work/page", estate.organisation);
    let open = canon(vec![]);
    let mut text = String::new();
    for _ in 0..40 {
        let (status, body) = call(addr, &reader, "POST", &work, &open).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        text = String::from_utf8_lossy(&body).into_owned();
        if text.contains(&title) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let answer = fathom_canon::Json::parse_canonical(text.as_bytes()).expect("canonical JSON");
    let fathom_canon::Json::Obj(answer) = answer else {
        panic!("an object")
    };
    let Some(fathom_canon::Json::Arr(hits)) = answer.get("hits") else {
        panic!("hits: {text}")
    };
    assert_eq!(hits.len(), 1, "only the open plan: {text}");
    let fathom_canon::Json::Obj(row) = &hits[0] else {
        panic!("a row")
    };
    assert_eq!(row.get("element"), Some(&jstr(&plan)));
    assert_eq!(row.get("kind"), Some(&jstr("plan")));
    let Some(fathom_canon::Json::Int(number)) = row.get("number") else {
        panic!("a Fathom number: {text}")
    };
    assert!(*number >= 1);
    assert!(text.contains("NET-42"), "the outside ticket: {text}");
    match answer.get("people") {
        Some(fathom_canon::Json::Obj(p)) => assert!(
            p.contains_key(&drawer.account.to_string()),
            "the assignee is named: {text}"
        ),
        _ => panic!("people: {text}"),
    }

    let (status, body) = call(
        addr,
        &reader,
        "POST",
        &work,
        &canon(vec![("done", fathom_canon::Json::Bool(true))]),
    )
    .await;
    assert_eq!(status, "200");
    let done = String::from_utf8_lossy(&body);
    assert!(
        done.contains(&issue) && !done.contains(&title),
        "finished work apart: {done}"
    );

    let (status, body) = call(addr, &outsider, "POST", &work, &open).await;
    assert_eq!(status, "200");
    assert!(
        !String::from_utf8_lossy(&body).contains(&title),
        "a member with no grant sees no work"
    );

    // The number finds the plan from Search.
    let search = format!("/organisations/{}/estate/search", estate.organisation);
    let (_, body) = call(
        addr,
        &reader,
        "POST",
        &search,
        &canon(vec![("q", jstr(&format!("W-{number}")))]),
    )
    .await;
    assert!(String::from_utf8_lossy(&body).contains(&title));

    let su = support::superuser_client_on_test_database().await;
    let leaked: i64 = su
        .query_one(
            "SELECT count(*) FROM estate_rows WHERE position($1::bytea IN sealed) > 0",
            &[&title.as_bytes()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(leaked, 0, "the title is not stored in the clear");

    // The design's own route: its numbers, and who may be assigned there (Draw on its folder).
    let mine = format!(
        "/organisations/{}/designs/{}/work",
        estate.organisation, design
    );
    let (status, body) = call(addr, &reader, "POST", &mine, &canon(vec![])).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains(&plan) && text.contains(&issue), "{text}");
    assert!(text.contains(&drawer.account.to_string()), "{text}");
    assert!(
        !text.contains(&reader.account.to_string())
            && !text.contains(&outsider.account.to_string()),
        "only those who can draw there: {text}"
    );
    let (status, _) = call(addr, &outsider, "POST", &mine, &canon(vec![])).await;
    assert_ne!(
        status, "200",
        "someone who cannot read the design is refused"
    );

    // A rebuild keeps the numbers it gave.
    let (status, body) = call(addr, &reader, "POST", &mine, &canon(vec![])).await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains(&format!("\"{plan}\":{number}")));
}

// ---------------------------------------------------------------------------
// Work that clashes across designs (sign-off r105 part 2, ADR-0107)
// ---------------------------------------------------------------------------

/// One side of a link between sites: a device with a serial and one port, the port's cable to an
/// `ExternalPeer` naming `far` when given, and an open plan on the cable (or, with no link, on the
/// device), assigned to `assignee`. Answers the payload, the port's, the plan's and the device's ids.
fn a_payload_with_linked_work(
    seed: u128,
    hostname: &str,
    serial: &str,
    far: Option<(&str, &str)>,
    plan: (&str, &str, &str, &str),
) -> (Vec<u8>, String, String, String) {
    a_payload_with_work_at(seed, hostname, serial, far, plan, "planned")
}

/// [`a_payload_with_linked_work`] with the plan at `stage`.
fn a_payload_with_work_at(
    seed: u128,
    hostname: &str,
    serial: &str,
    far: Option<(&str, &str)>,
    plan: (&str, &str, &str, &str),
    stage: &str,
) -> (Vec<u8>, String, String, String) {
    use fathom_ir::generated::ir_types::{
        ChassisField, DeviceField, ExternalPeerField, MaintenancePlanField, MaintenancePlanStage,
        PhysicalPortField, PlanStepField, PlanStepKind,
    };
    let at = |k: u128| Ulid(seed * 100 + k);
    let prov = ProvenanceRecord {
        id: ProvenanceId(at(1)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(at(2))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(at(3)), "clash fixture")
        .expect("open batch");
    let device = g
        .insert_node(NodeKind::Device, at(4), prov.clone())
        .expect("device");
    g.set_field(
        device.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier(hostname.into()),
        prov.clone(),
    )
    .expect("hostname");
    let chassis = g
        .insert_node(NodeKind::Chassis, at(5), prov.clone())
        .expect("chassis");
    g.set_field(
        chassis.into(),
        ChassisField::Serial.key(),
        scalar::Identifier(serial.into()),
        prov.clone(),
    )
    .expect("serial");
    g.insert_edge(EdgeKind::HasChassis, at(6), device, chassis, prov.clone())
        .expect("has chassis");
    let port = g
        .insert_node(NodeKind::PhysicalPort, at(7), prov.clone())
        .expect("port");
    g.set_field(
        port.into(),
        PhysicalPortField::Label.key(),
        scalar::Text("xe-0/0/1".into()),
        prov.clone(),
    )
    .expect("port label");
    g.insert_edge(EdgeKind::HasPort, at(8), chassis, port, prov.clone())
        .expect("has port");
    let target = match far {
        Some((far_design, far_port)) => {
            let peer = g
                .insert_node(NodeKind::ExternalPeer, at(9), prov.clone())
                .expect("peer");
            for (key, value) in [
                (ExternalPeerField::FarDesign.key(), far_design),
                (ExternalPeerField::FarElement.key(), far_port),
            ] {
                g.set_field(
                    peer.into(),
                    key,
                    scalar::Identifier(value.into()),
                    prov.clone(),
                )
                .expect("far end");
            }
            g.set_field(
                peer.into(),
                ExternalPeerField::Label.key(),
                scalar::Text("far site".into()),
                prov.clone(),
            )
            .expect("peer label");
            let cable = g
                .insert_node(NodeKind::Cable, at(10), prov.clone())
                .expect("cable");
            g.insert_edge(EdgeKind::Terminates, at(11), cable, port, prov.clone())
                .expect("near end");
            g.insert_edge(EdgeKind::Terminates, at(12), cable, peer, prov.clone())
                .expect("far end");
            cable.to_string()
        }
        None => device.to_string(),
    };
    let (title, start, end, assignee) = plan;
    let p = g
        .insert_node(NodeKind::MaintenancePlan, at(13), prov.clone())
        .expect("plan");
    for (key, value) in [
        (MaintenancePlanField::Title.key(), title),
        (MaintenancePlanField::WindowStart.key(), start),
        (MaintenancePlanField::WindowEnd.key(), end),
        (MaintenancePlanField::AssignedTo.key(), assignee),
    ] {
        if !value.is_empty() {
            g.set_field(p.into(), key, scalar::Text(value.into()), prov.clone())
                .expect("plan field");
        }
    }
    g.set_field(
        p.into(),
        MaintenancePlanField::Stage.key(),
        MaintenancePlanStage::from_token(stage),
        prov.clone(),
    )
    .expect("stage");
    let step = g
        .insert_node(NodeKind::PlanStep, at(14), prov.clone())
        .expect("step");
    g.set_field(
        step.into(),
        PlanStepField::Ordinal.key(),
        1u32,
        prov.clone(),
    )
    .expect("ordinal");
    g.set_field(
        step.into(),
        PlanStepField::Kind.key(),
        PlanStepKind::from_token("other"),
        prov.clone(),
    )
    .expect("kind");
    g.set_field(
        step.into(),
        PlanStepField::Targets.key(),
        scalar::Text(target),
        prov.clone(),
    )
    .expect("targets");
    g.insert_edge(EdgeKind::HasStep, at(15), p, step, prov)
        .expect("has step");
    g.end_batch().expect("close batch");
    (
        fathom_workspace::write_plain(&g).expect("a graph this crate built must write"),
        port.to_string(),
        p.to_string(),
        device.to_string(),
    )
}

/// **Work clashes across designs.** A plan on one end of a link between sites meets a plan on the
/// far device; the person on both is marked busy on the Work tab; work in a design the caller
/// can't read is said only as "other work you can't open" on their own device, and never through
/// a serial number alone.
#[tokio::test]
async fn work_clashes_across_designs_named_where_readable_and_unseen_where_not() {
    use fathom_canon::Json;
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (network, building_a, building_b, _) = a_scope_tree(&pool, &estate).await;
    let new_design = |scope| {
        let pool = pool.clone();
        let org = estate.organisation;
        let steward = estate.steward.account;
        async move {
            designs::create_design(&pool, org, steward, scope)
                .await
                .expect("create design")
        }
    };
    let a = new_design(building_a).await;
    let b = new_design(building_b).await;
    let (_, c) = a_scope_and_design(&pool, &estate).await;
    let (_, d) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader =
        a_member_with_scope(&pool, &ring, &estate, "reader", network, Capability::Read).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let sam = drawer.account.to_string();
    let (a_id, b_id, c_id, d_id) = (a.to_string(), b.to_string(), c.to_string(), d.to_string());

    // B first, so A can link to its port; C links to A's; D only shares B's serial.
    let (pb, b_port, b_plan, b_device) = a_payload_with_linked_work(
        71,
        "edge-b",
        "SNB20020",
        None,
        ("B firmware", "2026-11-05T01:00", "2026-11-05T03:00", &sam),
    );
    let (pa, a_port, a_plan, _) = a_payload_with_linked_work(
        72,
        "edge-a",
        "SNA10010",
        Some((&b_id, &b_port)),
        (
            "A uplink swap",
            "2026-11-04T22:00",
            "2026-11-05T02:00",
            &sam,
        ),
    );
    let (pc, _, _, _) = a_payload_with_linked_work(
        73,
        "edge-c",
        "SNC30030",
        Some((&a_id, &a_port)),
        ("C hidden work", "", "", ""),
    );
    let (pd, _, _, _) = a_payload_with_linked_work(
        74,
        "edge-d",
        "SNB20020",
        None,
        ("D serial twin", "", "", ""),
    );
    for (design, payload) in [(&a_id, &pa), (&b_id, &pb), (&c_id, &pc), (&d_id, &pd)] {
        let path = format!(
            "/organisations/{}/designs/{}/versions?base=0",
            estate.organisation, design
        );
        let (status, body) = call(
            addr,
            &drawer,
            "POST",
            &path,
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, payload),
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    }

    let clashes = format!("/organisations/{}/work/clashes", estate.organisation);
    let ask =
        |design: &str, plan: &str| canon(vec![("design", jstr(design)), ("plan", jstr(plan))]);
    // The rebuilds run after the saves go quiet; poll until all four are in.
    let mut text = String::new();
    for _ in 0..60 {
        let (status, body) = call(addr, &reader, "POST", &clashes, &ask(&a_id, &a_plan)).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        text = String::from_utf8_lossy(&body).into_owned();
        if text.contains("B firmware") && text.contains("\"unseen\"") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(
        text.contains("B firmware"),
        "the far device's plan, named: {text}"
    );
    assert!(
        text.contains("edge-a xe-0/0/1"),
        "named by the reader's own end of the link: {text}"
    );
    assert!(
        text.contains("\"unseen\""),
        "work they can't open is said: {text}"
    );
    for secret in [
        "C hidden work",
        "edge-c",
        &c_id,
        "D serial twin",
        &d_id,
        "SNC30030",
    ] {
        assert!(!text.contains(secret), "nothing of {secret} leaks: {text}");
    }

    // From B: A is named; D shares only a serial, so the reader hears nothing of it.
    let (status, body) = call(addr, &reader, "POST", &clashes, &ask(&b_id, &b_plan)).await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("A uplink swap"), "{text}");
    assert!(
        !text.contains("\"unseen\"") && !text.contains(&d_id),
        "a serial alone says nothing about a design they can't read: {text}"
    );
    // The steward reads D, so the serial twin is named there.
    let mut text = String::new();
    for _ in 0..20 {
        let (_, body) = call(
            addr,
            &estate.steward,
            "POST",
            &clashes,
            &ask(&b_id, &b_plan),
        )
        .await;
        text = String::from_utf8_lossy(&body).into_owned();
        if text.contains("D serial twin") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(text.contains("D serial twin"), "{text}");

    // Asking about a design the caller can't read is refused.
    let (status, _) = call(addr, &reader, "POST", &clashes, &ask(&c_id, &a_plan)).await;
    assert_ne!(status, "200");

    // Things an order holds: B's port meets both B's plan and A's (through the link), and a
    // thing in a design the reader can't read is passed over.
    let held = canon(vec![(
        "things",
        Json::Arr(vec![
            Json::Arr(vec![jstr(&b_id), jstr(&b_device), jstr(&b_port)]),
            Json::Arr(vec![jstr(&c_id), jstr(&b_device), Json::Null]),
        ]),
    )]);
    let (status, body) = call(addr, &reader, "POST", &clashes, &held).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("B firmware") && text.contains("A uplink swap"),
        "{text}"
    );
    assert!(
        text.contains("edge-b xe-0/0/1"),
        "the held port, by name: {text}"
    );

    // The Work tab: each row carries its clashes, and Sam is busy on both.
    let work = format!("/organisations/{}/work/page", estate.organisation);
    let (status, body) = call(addr, &reader, "POST", &work, &canon(vec![])).await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"clashes\""), "{text}");
    assert!(text.contains("\"busy\""), "{text}");
    assert!(
        !text.contains("\"touch\""),
        "the reach stays on the server: {text}"
    );
    for secret in ["C hidden work", "edge-c", "D serial twin"] {
        assert!(!text.contains(secret), "nothing of {secret} leaks: {text}");
    }
}

/// **The IP plan store's routes (ADR-0083): a steward plans a prefix, next free looks without
/// holding, a take hands out the lowest free block under a key and the same key again answers the
/// same block, a member with no grant sees nothing, and a prefix with host bits is refused with a
/// sentence a person can read.**
#[tokio::test]
async fn the_ip_plan_routes_plan_look_take_and_answer_the_same_block_twice() {
    use fathom_canon::Json;
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/ipam", estate.organisation);
    let prefix = |p: &str| {
        Json::Obj(
            [
                ("prefix", jstr(p)),
                ("status", jstr("container")),
                ("is_pool", Json::Bool(false)),
                ("mark_utilised", Json::Bool(false)),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        )
    };

    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/create"),
        &canon(vec![
            ("kind", jstr("prefix")),
            ("fields", prefix("10.20.0.1/24")),
        ]),
    )
    .await;
    assert_eq!(status, "422", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("prefix is not valid here"));

    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/create"),
        &canon(vec![
            ("kind", jstr("prefix")),
            ("fields", prefix("10.20.0.0/24")),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let created = Json::parse_canonical(&body).expect("json");
    let Json::Obj(top) = created else { panic!() };
    let Some(Json::Obj(record)) = top.get("record") else {
        panic!()
    };
    let Some(Json::Str(parent)) = record.get("id") else {
        panic!()
    };
    assert_eq!(record.get("usable"), Some(&jstr("254")));

    let look = canon(vec![
        ("parent", jstr(parent)),
        ("want", jstr("prefix")),
        ("length", Json::Int(29)),
    ]);
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/next"),
        &look,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("\"free\":\"10.20.0.0/29\""));

    let hold = Json::Obj(
        [("reason", jstr("branch WAN")), ("work", jstr("W-77"))]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    );
    let take = canon(vec![
        ("parent", jstr(parent)),
        ("want", jstr("prefix")),
        ("length", Json::Int(29)),
        ("take", Json::Bool(true)),
        ("key", jstr("W-77/wan")),
        ("hold", hold),
    ]);
    let (status, first) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/next"),
        &take,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&first));
    let first = String::from_utf8_lossy(&first).into_owned();
    assert!(first.contains("\"prefix\":\"10.20.0.0/29\""), "{first}");
    assert!(first.contains("\"again\":false"), "{first}");
    let (_, second) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/next"),
        &take,
    )
    .await;
    let second = String::from_utf8_lossy(&second).into_owned();
    assert!(second.contains("\"prefix\":\"10.20.0.0/29\""), "{second}");
    assert!(second.contains("\"again\":true"), "{second}");

    let (status, body) = call(
        addr,
        &outsider,
        "POST",
        &format!("{base}/list"),
        &canon(vec![]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(
        String::from_utf8_lossy(&body).starts_with("{\"records\":[]"),
        "a member with no grant sees nothing: {}",
        String::from_utf8_lossy(&body)
    );
    let (_, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/list"),
        &canon(vec![]),
    )
    .await;
    let listed = String::from_utf8_lossy(&body).into_owned();
    assert!(listed.contains("\"lapsed\":false"), "{listed}");
    assert!(listed.contains("10.20.0.0/24"), "{listed}");
}

// ---------------------------------------------------------------------------
// Retired Link (sign-off r107): an old Link turns into a cable when the design
// opens for someone with Draw, in a change by the system account (`0074`).
// ---------------------------------------------------------------------------

mod retired_links {
    use super::*;
    use fathom_graph::ElementId;
    use fathom_ir::bag::typed;
    use fathom_ir::generated::ir_types::{CableField, InterfaceField, LinkField, LinkMedia};
    use fathom_server::system_account::SYSTEM_ACCOUNT_ID;

    const AT: u64 = 1_700_000_000_000;

    fn u(n: u128) -> Ulid {
        Ulid::from_parts(AT, n).expect("48-bit timestamp")
    }

    fn prov(n: u128, by: AccountId) -> ProvenanceRecord {
        ProvenanceRecord {
            id: ProvenanceId(u(1_000_000 + n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(AT),
            asserted_by: Actor::User(UserId(by.0)),
            confidence: Confidence::Asserted,
            supersedes: None,
        }
    }

    /// Two devices, each with an interface on a port, and a Link between the
    /// interfaces labelled "patch 12".
    fn a_design_with_a_link(by: AccountId) -> Vec<u8> {
        let mut g = Graph::new();
        let mut n = 0u128;
        let mut next = || {
            n += 1;
            n
        };
        g.begin_batch(BatchId(u(900_000)), "drawn before Link retired")
            .unwrap();
        let mut ifaces = Vec::new();
        for _ in 0..2 {
            let i = next();
            let dev = g.insert_node(NodeKind::Device, u(i), prov(i, by)).unwrap();
            let i = next();
            let iface = g
                .insert_node(NodeKind::Interface, u(i), prov(i, by))
                .unwrap();
            g.set_field(
                iface.into(),
                InterfaceField::Name.key(),
                scalar::InterfaceName("ge-0/0/1".into()),
                prov(next(), by),
            )
            .unwrap();
            let i = next();
            g.insert_edge(EdgeKind::HasInterface, u(i), dev, iface, prov(i, by))
                .unwrap();
            let i = next();
            let chassis = g.insert_node(NodeKind::Chassis, u(i), prov(i, by)).unwrap();
            let i = next();
            g.insert_edge(EdgeKind::HasChassis, u(i), dev, chassis, prov(i, by))
                .unwrap();
            let i = next();
            let port = g
                .insert_node(NodeKind::PhysicalPort, u(i), prov(i, by))
                .unwrap();
            let i = next();
            g.insert_edge(EdgeKind::HasPort, u(i), chassis, port, prov(i, by))
                .unwrap();
            let i = next();
            g.insert_edge(EdgeKind::Occupies, u(i), iface, port, prov(i, by))
                .unwrap();
            ifaces.push(iface);
        }
        let i = next();
        let link = g
            .insert_edge(EdgeKind::Link, u(i), ifaces[0], ifaces[1], prov(i, by))
            .unwrap();
        g.set_field(
            ElementId::Edge(link),
            LinkField::Label.key(),
            scalar::Text("patch 12".into()),
            prov(next(), by),
        )
        .unwrap();
        g.set_field(
            ElementId::Edge(link),
            LinkField::Media.key(),
            LinkMedia::Dac,
            prov(next(), by),
        )
        .unwrap();
        g.end_batch().unwrap();
        fathom_workspace::write_plain(&g).unwrap()
    }

    async fn created_by(design: DesignId, version: i64) -> Option<String> {
        let su = support::superuser_client_on_test_database().await;
        su.query_opt(
            "SELECT created_by FROM design_change WHERE design_id = $1 AND design_version = $2",
            &[&design.to_string(), &version],
        )
        .await
        .unwrap()
        .map(|r| r.get(0))
    }

    #[tokio::test]
    async fn a_reader_opens_it_unchanged_and_someone_with_draw_turns_the_link_into_a_cable() {
        let _site = support::lock_the_site_chain().await;
        let pool = support::migrated_pool().await;
        let ring = ring();
        let estate = bootstrap(&pool, &ring).await;
        let (_scope, design) = a_scope_and_design(&pool, &estate).await;
        designs::write_version(
            &pool,
            &ring,
            estate.organisation,
            estate.steward.account,
            design,
            &a_design_with_a_link(estate.steward.account),
            CURRENT_SCHEMA_WIRE_VERSION as i32,
        )
        .await
        .expect("version 1");
        let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
        let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
        let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
        let open = format!("/organisations/{}/designs/{}", estate.organisation, design);
        let latest = || async {
            designs::read_version(
                &pool,
                &ring,
                estate.organisation,
                estate.steward.account,
                design,
                None,
            )
            .await
            .expect("the head")
        };

        // A reader causes no write: the design opens as it is, Link and all.
        let (status, body) = call(addr, &reader, "GET", &open, b"").await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        let g = fathom_workspace::read_plain(&body).expect("opens");
        assert_eq!(fathom_workspace::live_links(&g).len(), 1);
        assert_eq!(latest().await.version, 1, "a reader wrote nothing");

        // Someone with Draw opens it: the server converts it as the system account.
        let (status, body) = call(addr, &drawer, "GET", &open, b"").await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        let g = fathom_workspace::read_plain(&body).expect("opens");
        assert!(
            fathom_workspace::live_links(&g).is_empty(),
            "the Link is closed"
        );
        let cables: Vec<_> = g
            .nodes_of_kind(NodeKind::Cable)
            .filter(|c| c.absent_since.is_none())
            .collect();
        assert_eq!(cables.len(), 1, "one cable in its place");
        assert_eq!(
            typed::<scalar::Text, _>(cables[0], CableField::Label.key())
                .map(|t| t.0.as_str())
                .ok(),
            Some("patch 12")
        );
        assert_eq!(g.out(cables[0].id, EdgeKind::Terminates).count(), 2);
        let last = g.log().last().expect("a batch");
        assert_eq!(last.label, fathom_workspace::LINKS_TO_CABLES_LABEL);
        let note = last
            .comment
            .as_ref()
            .map(|c| c.0.clone())
            .unwrap_or_default();
        assert!(
            note.contains(&drawer.account.to_string()),
            "the note names who opened it: {note}"
        );
        assert_eq!(latest().await.version, 2);
        assert_eq!(
            created_by(design, 2).await.as_deref(),
            Some(SYSTEM_ACCOUNT_ID),
            "stored as the system account, never the person who opened it"
        );

        // The history verifies with the system change in it.
        let verify = format!("{open}/verify");
        let (status, body) = call(addr, &estate.steward, "GET", &verify, b"").await;
        assert_eq!(status, "200");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("\"outcome\":\"verified\""), "{text}");

        // Opening again changes nothing more.
        let (status, _) = call(addr, &estate.steward, "GET", &open, b"").await;
        assert_eq!(status, "200");
        assert_eq!(latest().await.version, 2);
    }

    #[tokio::test]
    async fn a_change_sent_over_the_api_as_the_system_account_or_adding_a_link_is_refused() {
        let _site = support::lock_the_site_chain().await;
        let pool = support::migrated_pool().await;
        let ring = ring();
        let estate = bootstrap(&pool, &ring).await;
        let (_scope, design) = a_scope_and_design(&pool, &estate).await;
        designs::write_version(
            &pool,
            &ring,
            estate.organisation,
            estate.steward.account,
            design,
            &a_plain_face_payload(1),
            CURRENT_SCHEMA_WIRE_VERSION as i32,
        )
        .await
        .expect("version 1");
        let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
        let changes = format!(
            "/organisations/{}/designs/{}/changes?after=1",
            estate.organisation, design
        );
        let base = fathom_workspace::read_plain(&a_plain_face_payload(1)).unwrap();
        let system: AccountId = SYSTEM_ACCOUNT_ID.parse().unwrap();

        let send = |who: AccountId, kind: Option<EdgeKind>| {
            let mut g = base.clone();
            g.begin_batch(BatchId(u(950_000 + kind.is_some() as u128)), "sent")
                .unwrap();
            let rec = prov(500 + kind.is_some() as u128 * 10, who);
            let mut recs = vec![rec.clone()];
            let a = g.insert_node(NodeKind::Interface, u(800), rec).unwrap();
            if let Some(k) = kind {
                let r2 = prov(501, who);
                let r3 = prov(502, who);
                let b = g
                    .insert_node(NodeKind::Interface, u(801), r2.clone())
                    .unwrap();
                g.insert_edge(k, u(802), a, b, r3.clone()).unwrap();
                recs.push(r2);
                recs.push(r3);
            }
            g.end_batch().unwrap();
            recs.sort_by_key(|r| r.id);
            save_body(
                CURRENT_SCHEMA_WIRE_VERSION,
                &fathom_workspace::write_change(&fathom_workspace::Change {
                    batch: g.log().last().unwrap().clone(),
                    provenance: recs,
                    values: Vec::new(),
                }),
            )
        };

        let (status, body) =
            call(addr, &estate.steward, "POST", &changes, &send(system, None)).await;
        assert_ne!(
            status, "200",
            "a change naming the system account is refused"
        );
        assert!(
            String::from_utf8_lossy(&body).contains("system account"),
            "{}",
            String::from_utf8_lossy(&body)
        );

        let (status, body) = call(
            addr,
            &estate.steward,
            "POST",
            &changes,
            &send(estate.steward.account, Some(EdgeKind::Link)),
        )
        .await;
        assert_ne!(status, "200", "a new Link is refused");
        assert!(
            String::from_utf8_lossy(&body).contains("retired"),
            "{}",
            String::from_utf8_lossy(&body)
        );
    }
}

// ---------------------------------------------------------------------------
// Faceplate templates and Cables lists (migration 0076, sign-off r114)
// ---------------------------------------------------------------------------

fn a_port(label: &str) -> fathom_canon::Json {
    fathom_canon::Json::Obj(
        [
            ("connector", jstr("rj45")),
            ("face", jstr("front")),
            ("label", jstr(label)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    )
}

fn template_body(name: &str, labels: &[&str], replaces: Option<&str>) -> Vec<u8> {
    let mut fields = vec![
        ("name", jstr(name)),
        (
            "ports",
            fathom_canon::Json::Arr(labels.iter().map(|l| a_port(l)).collect()),
        ),
        ("role", jstr("patch-panel")),
    ];
    if let Some(r) = replaces {
        fields.push(("replaces", jstr(r)));
    }
    canon(fields)
}

#[tokio::test]
async fn a_template_is_shared_in_the_organisation_and_only_its_maker_or_a_steward_removes_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let maker = a_member_with(&pool, &ring, &estate, "maker", Some(Capability::Draw)).await;
    let other = a_member_with(&pool, &ring, &estate, "other", Some(Capability::Draw)).await;
    let viewer = a_member_with(&pool, &ring, &estate, "viewer", Some(Capability::Read)).await;
    let outsider = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/faceplate-templates", estate.organisation);

    let (status, body) = call(
        addr,
        &maker,
        "POST",
        &base,
        &template_body("Keystone 24", &["PP-SECRETLABEL-1", "2"], None),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let made = parsed(&body);
    let id = text_of(&made, "id");
    assert_eq!(text_of(&made, "createdBy"), maker.account.to_string());
    assert_eq!(text_of(&made, "role"), "patch-panel");

    // Everyone in the organisation sees it, a viewer included; another organisation does not.
    let (status, body) = call(addr, &viewer, "GET", &base, b"").await;
    assert_eq!(status, "200");
    let all = list_of(&body);
    assert_eq!(all.len(), 1);
    assert_eq!(text_of(&all[0], "name"), "Keystone 24");
    match &all[0]["ports"] {
        fathom_canon::Json::Arr(p) => assert_eq!(p.len(), 2),
        other => panic!("ports: {other:?}"),
    }
    let theirs = format!(
        "/organisations/{}/faceplate-templates",
        outsider.organisation
    );
    let (_, body) = call(addr, &outsider.steward, "GET", &theirs, b"").await;
    assert!(list_of(&body).is_empty());

    // A viewer cannot save one.
    let (status, _) = call(
        addr,
        &viewer,
        "POST",
        &base,
        &template_body("V", &["1"], None),
    )
    .await;
    assert_eq!(status, "403");

    // Nothing of the name or the ports is in the clear.
    let client = support::superuser_client_on_test_database().await;
    let row = client
        .query_one(
            "SELECT t::text FROM faceplate_templates t WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap();
    let raw: String = row.get(0);
    assert!(
        !raw.contains("Keystone") && !raw.contains("SECRETLABEL"),
        "{raw}"
    );
    drop(client);

    // Another drawer may not remove it, and the refusal reads the same as for an invented id.
    let real = format!("{base}/{id}");
    let ghost = format!("{base}/{}", fathom_server::ids::new_ulid());
    let refused_real = call(addr, &other, "DELETE", &real, b"").await;
    let refused_ghost = call(addr, &other, "DELETE", &ghost, b"").await;
    assert_eq!(refused_real.0, "403");
    assert_eq!(refused_real, refused_ghost);
    // Nor replace it by saving under its name.
    let (status, _) = call(
        addr,
        &other,
        "POST",
        &base,
        &template_body("Keystone 24", &["1"], Some(&id)),
    )
    .await;
    assert_eq!(status, "403");

    // The maker replaces it in one go: one template, the new one.
    let (status, body) = call(
        addr,
        &maker,
        "POST",
        &base,
        &template_body("Keystone 24", &["1", "2", "3"], Some(&id)),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let newer = text_of(&parsed(&body), "id");
    let (_, body) = call(addr, &maker, "GET", &base, b"").await;
    let all = list_of(&body);
    assert_eq!(all.len(), 1);
    assert_eq!(text_of(&all[0], "id"), newer);

    // A Steward who did not make it may remove it; a missing one is 404 to a Steward.
    let (status, _) = call(
        addr,
        &estate.steward,
        "DELETE",
        &format!("{base}/{newer}"),
        b"",
    )
    .await;
    assert_eq!(status, "204");
    let (status, _) = call(addr, &estate.steward, "DELETE", &ghost, b"").await;
    assert_eq!(status, "404");
    let (_, body) = call(addr, &viewer, "GET", &base, b"").await;
    assert!(list_of(&body).is_empty());
}

#[tokio::test]
async fn a_template_with_a_bad_port_is_refused_and_nothing_is_stored() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/faceplate-templates", estate.organisation);
    for labels in [vec![""], vec!["a\u{202E}b"]] {
        let (status, _) = call(
            addr,
            &estate.steward,
            "POST",
            &base,
            &template_body("Bad", &labels, None),
        )
        .await;
        assert_eq!(status, "400");
    }
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &template_body("", &["1"], None),
    )
    .await;
    assert_eq!(status, "400");
    let (_, body) = call(addr, &estate.steward, "GET", &base, b"").await;
    assert!(list_of(&body).is_empty());
}

fn shared_view_body(name: &str, line: &str) -> Vec<u8> {
    let sort = canon_obj(vec![("dir", jstr("desc")), ("key", jstr("due"))]);
    canon(vec![
        ("kind", jstr("parts")),
        ("name", jstr(name)),
        ("q", jstr(line)),
        ("sorts", fathom_canon::Json::Arr(vec![sort])),
    ])
}

fn canon_obj(fields: Vec<(&str, fathom_canon::Json)>) -> fathom_canon::Json {
    fathom_canon::Json::Obj(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn flag_of(m: &Obj, key: &str) -> bool {
    match &m[key] {
        fathom_canon::Json::Bool(b) => *b,
        other => panic!("{key}: {other:?}"),
    }
}

#[tokio::test]
async fn a_shared_view_reaches_the_organisation_only_and_only_its_maker_or_a_steward_changes_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let maker = a_member_with(&pool, &ring, &estate, "maker", Some(Capability::Draw)).await;
    let other = a_member_with(&pool, &ring, &estate, "other", Some(Capability::Draw)).await;
    let viewer = a_member_with(&pool, &ring, &estate, "viewer", Some(Capability::Read)).await;
    let outsider = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/shared-views", estate.organisation);

    let (status, body) = call(
        addr,
        &maker,
        "POST",
        &base,
        &shared_view_body("Overdue repairs", "state:in_repair rack:LON1-SECRETRACK"),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let made = parsed(&body);
    let id = text_of(&made, "id");
    assert_eq!(text_of(&made, "createdBy"), maker.account.to_string());
    assert_eq!(text_of(&made, "kind"), "parts");

    // A second person in the organisation sees it, a reader included, and again on a fresh
    // read (a reload); another organisation does not.
    for _ in 0..2 {
        let (status, body) = call(addr, &viewer, "GET", &base, b"").await;
        assert_eq!(status, "200");
        let all = list_of(&body);
        assert_eq!(all.len(), 1);
        assert_eq!(text_of(&all[0], "name"), "Overdue repairs");
        assert_eq!(
            text_of(&all[0], "q"),
            "state:in_repair rack:LON1-SECRETRACK"
        );
        assert!(!flag_of(&all[0], "mayChange"));
    }
    let (_, body) = call(addr, &maker, "GET", &base, b"").await;
    assert!(flag_of(&list_of(&body)[0], "mayChange"));
    let (_, body) = call(addr, &estate.steward, "GET", &base, b"").await;
    assert!(flag_of(&list_of(&body)[0], "mayChange"));
    let theirs = format!("/organisations/{}/shared-views", outsider.organisation);
    let (_, body) = call(addr, &outsider.steward, "GET", &theirs, b"").await;
    assert!(list_of(&body).is_empty());

    // A reader cannot share one.
    let (status, _) = call(addr, &viewer, "POST", &base, &shared_view_body("V", "")).await;
    assert_eq!(status, "403");

    // Nothing of the name or the line is in the clear.
    let client = support::superuser_client_on_test_database().await;
    let row = client
        .query_one("SELECT v::text FROM shared_views v WHERE id = $1", &[&id])
        .await
        .unwrap();
    let raw: String = row.get(0);
    assert!(
        !raw.contains("Overdue") && !raw.contains("SECRETRACK") && !raw.contains("in_repair"),
        "{raw}"
    );
    drop(client);

    // Another drawer may neither rename nor remove it, and is refused as for an invented id.
    let real = format!("{base}/{id}");
    let ghost = format!("{base}/{}", fathom_server::ids::new_ulid());
    let refused_real = call(addr, &other, "DELETE", &real, b"").await;
    let refused_ghost = call(addr, &other, "DELETE", &ghost, b"").await;
    assert_eq!(refused_real.0, "403");
    assert_eq!(refused_real, refused_ghost);
    let rename_body = canon(vec![("name", jstr("Repairs late"))]);
    let (status, _) = call(
        addr,
        &other,
        "POST",
        &format!("{real}/rename"),
        &rename_body,
    )
    .await;
    assert_eq!(status, "403");

    // A Steward renames it: a new id, the same maker, the same line.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{real}/rename"),
        &rename_body,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let renamed = parsed(&body);
    let newer = text_of(&renamed, "id");
    assert_ne!(newer, id);
    assert_eq!(text_of(&renamed, "createdBy"), maker.account.to_string());
    let (_, body) = call(addr, &maker, "GET", &base, b"").await;
    let all = list_of(&body);
    assert_eq!(all.len(), 1);
    assert_eq!(text_of(&all[0], "name"), "Repairs late");
    assert_eq!(
        text_of(&all[0], "q"),
        "state:in_repair rack:LON1-SECRETRACK"
    );
    assert!(flag_of(&all[0], "mayChange"));

    // Its maker removes it; a missing one is 404 to a Steward.
    let (status, _) = call(addr, &maker, "DELETE", &format!("{base}/{newer}"), b"").await;
    assert_eq!(status, "204");
    let (status, _) = call(addr, &estate.steward, "DELETE", &ghost, b"").await;
    assert_eq!(status, "404");
    let (_, body) = call(addr, &viewer, "GET", &base, b"").await;
    assert!(list_of(&body).is_empty());
}

#[tokio::test]
async fn a_shared_view_with_a_bad_line_or_kind_is_refused_and_nothing_is_stored() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/shared-views", estate.organisation);
    for (name, line) in [("", "x"), ("V", "a\u{202E}b")] {
        let (status, _) = call(
            addr,
            &estate.steward,
            "POST",
            &base,
            &shared_view_body(name, line),
        )
        .await;
        assert_eq!(status, "400");
    }
    let bad_kind = canon(vec![("kind", jstr("Parts!")), ("name", jstr("V"))]);
    let (status, _) = call(addr, &estate.steward, "POST", &base, &bad_kind).await;
    assert_eq!(status, "400");
    let (_, body) = call(addr, &estate.steward, "GET", &base, b"").await;
    assert!(list_of(&body).is_empty());
}

#[tokio::test]
async fn a_view_shared_with_a_design_reaches_its_readers_only_and_is_bound_to_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    let (other_scope, other_design) = a_scope_and_design(&pool, &estate).await;
    let drawer =
        a_member_with_scope(&pool, &ring, &estate, "drawer", scope, Capability::Draw).await;
    let reader =
        a_member_with_scope(&pool, &ring, &estate, "reader", scope, Capability::Read).await;
    let elsewhere = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "elsewhere",
        other_scope,
        Capability::Draw,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let org_list = format!("/organisations/{}/shared-views", estate.organisation);
    let here = format!(
        "/organisations/{}/designs/{design}/shared-views",
        estate.organisation
    );
    let there = format!(
        "/organisations/{}/designs/{other_design}/shared-views",
        estate.organisation
    );

    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &here,
        &shared_view_body("Switches on cam path", "path-to:10.0.20.15 role:switch"),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let made = parsed(&body);
    let id = text_of(&made, "id");
    assert_eq!(text_of(&made, "design"), design.to_string());

    // A reader of the design sees it; the organisation's list and the other design's do not.
    let (status, body) = call(addr, &reader, "GET", &here, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let all = list_of(&body);
    assert_eq!(all.len(), 1);
    assert_eq!(text_of(&all[0], "q"), "path-to:10.0.20.15 role:switch");
    assert!(!flag_of(&all[0], "mayChange"));
    let (_, body) = call(addr, &estate.steward, "GET", &org_list, b"").await;
    assert!(list_of(&body).is_empty());
    let (_, body) = call(addr, &estate.steward, "GET", &there, b"").await;
    assert!(list_of(&body).is_empty());

    // A reader cannot share with the design; a drawer elsewhere can neither share nor read, and is
    // refused as for a design that does not exist.
    let (status, _) = call(addr, &reader, "POST", &here, &shared_view_body("V", "")).await;
    assert_eq!(status, "403");
    let (status, _) = call(addr, &elsewhere, "POST", &here, &shared_view_body("V", "")).await;
    assert_eq!(status, "403");
    let fake = format!(
        "/organisations/{}/designs/{}/shared-views",
        estate.organisation,
        a_design_id_nothing_was_ever_created_under()
    );
    let real_refused = call(addr, &elsewhere, "GET", &here, b"").await;
    let fake_refused = call(addr, &elsewhere, "GET", &fake, b"").await;
    assert_eq!(real_refused.0, "403");
    assert_eq!(real_refused, fake_refused);
    let (status, _) = call(addr, &elsewhere, "DELETE", &format!("{org_list}/{id}"), b"").await;
    assert_eq!(status, "403");

    // The row is bound to its design: moved to the organisation's list or to another design, it
    // does not open.
    let client = support::superuser_client_on_test_database().await;
    for moved in [None, Some(other_design.to_string())] {
        client
            .execute(
                "UPDATE shared_views SET design_id = $2 WHERE id = $1",
                &[&id, &moved],
            )
            .await
            .unwrap();
        let path = if moved.is_some() { &there } else { &org_list };
        let (status, _) = call(addr, &estate.steward, "GET", path, b"").await;
        assert_ne!(status, "200", "a moved view opened under {moved:?}");
    }
    client
        .execute(
            "UPDATE shared_views SET design_id = $2 WHERE id = $1",
            &[&id, &design.to_string()],
        )
        .await
        .unwrap();
    drop(client);

    // Its maker renames it and it stays with the design; a Steward removes it.
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{org_list}/{id}/rename"),
        &canon(vec![("name", jstr("Cam path switches"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let renamed = parsed(&body);
    assert_eq!(text_of(&renamed, "design"), design.to_string());
    let newer = text_of(&renamed, "id");
    let (_, body) = call(addr, &reader, "GET", &here, b"").await;
    assert_eq!(text_of(&list_of(&body)[0], "name"), "Cam path switches");
    let (status, _) = call(
        addr,
        &estate.steward,
        "DELETE",
        &format!("{org_list}/{newer}"),
        b"",
    )
    .await;
    assert_eq!(status, "204");
    let (_, body) = call(addr, &reader, "GET", &here, b"").await;
    assert!(list_of(&body).is_empty());
}

fn cable_view_body(hidden: &[&str]) -> Vec<u8> {
    let view = fathom_canon::Json::parse_canonical(
        format!(
            "{{\"groups\":[{{\"on\":true,\"ref\":{{\"kind\":\"type\",\"type\":\"fibre\"}}}}],\"hiddenCableIds\":[{}],\"none\":false}}\n",
            hidden.iter().map(|h| format!("\"{h}\"")).collect::<Vec<_>>().join(",")
        )
        .as_bytes(),
    )
    .unwrap();
    canon(vec![("view", view)])
}

fn cable_view_path(estate: &Estate, design: impl std::fmt::Display) -> String {
    format!(
        "/organisations/{}/designs/{}/cable-view",
        estate.organisation, design
    )
}

#[tokio::test]
async fn a_cables_list_is_each_persons_own_and_needs_read_on_the_design() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (other_scope, _other) = a_scope_and_design(&pool, &estate).await;
    let me = a_member_with(&pool, &ring, &estate, "me", Some(Capability::Read)).await;
    let colleague = a_member_with(&pool, &ring, &estate, "colleague", Some(Capability::Draw)).await;
    let elsewhere = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "elsewhere",
        other_scope,
        Capability::Read,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = cable_view_path(&estate, design);

    // Nothing saved yet reads as null.
    let (status, body) = call(addr, &me, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(parsed(&body)["view"], fathom_canon::Json::Null);

    let (status, body) = call(
        addr,
        &me,
        "PUT",
        &path,
        &cable_view_body(&["cable:SECRETID1"]),
    )
    .await;
    assert_eq!(status, "204", "{}", String::from_utf8_lossy(&body));
    let (_, body) = call(addr, &me, "GET", &path, b"").await;
    let view = match parsed(&body).remove("view") {
        Some(fathom_canon::Json::Obj(m)) => m,
        other => panic!("view: {other:?}"),
    };
    assert_eq!(view["hiddenCableIds"], jarr(&["cable:SECRETID1"]));

    // A second save replaces the first.
    let (status, _) = call(addr, &me, "PUT", &path, &cable_view_body(&[])).await;
    assert_eq!(status, "204");
    let (_, body) = call(addr, &me, "GET", &path, b"").await;
    let view = match parsed(&body).remove("view") {
        Some(fathom_canon::Json::Obj(m)) => m,
        other => panic!("view: {other:?}"),
    };
    assert_eq!(view["hiddenCableIds"], fathom_canon::Json::Arr(vec![]));

    // A colleague on the same design sees their own (none), never mine.
    let (_, body) = call(addr, &colleague, "GET", &path, b"").await;
    assert_eq!(parsed(&body)["view"], fathom_canon::Json::Null);

    // Read on another place is not read on this design; an invented design reads the same.
    let fake = cable_view_path(&estate, a_design_id_nothing_was_ever_created_under());
    let real_refused = call(addr, &elsewhere, "GET", &path, b"").await;
    let fake_refused = call(addr, &elsewhere, "GET", &fake, b"").await;
    assert_eq!(real_refused.0, "403");
    assert_eq!(real_refused, fake_refused);
    let (status, _) = call(addr, &elsewhere, "PUT", &path, &cable_view_body(&[])).await;
    assert_eq!(status, "403");

    // A wrong shape is refused.
    let (status, _) = call(
        addr,
        &me,
        "PUT",
        &path,
        &canon(vec![("view", fathom_canon::Json::Arr(vec![]))]),
    )
    .await;
    assert_eq!(status, "400");

    // Sealed: one row, no id in the clear.
    let client = support::superuser_client_on_test_database().await;
    let rows = client
        .query(
            "SELECT t::text FROM member_cable_views t WHERE design_id = $1",
            &[&design.to_string()],
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let raw: String = rows[0].get(0);
    assert!(!raw.contains("fibre"), "{raw}");
}

/// The elements a search or page answered, in the order it answered them.
fn hit_elements(hits: &[fathom_server::estate::Hit]) -> Vec<String> {
    hits.iter()
        .filter_map(|h| match &h.row {
            fathom_canon::Json::Obj(m) => match m.get("element") {
                Some(fathom_canon::Json::Str(s)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// **Estate search keeps its answers after the rewrite for a million devices (ADR-0089 §8.4),
/// and a rebuild of an older version never replaces a newer one.** The rarest word drives,
/// every other word must match too, the kind comes from the row, and a kind alone is the
/// first page of that kind. A rebuild that read version 1 after version 2 was indexed adds
/// nothing, so two servers rebuilding one design cannot put the older rows back.
#[tokio::test]
async fn estate_search_keeps_its_answers_and_an_older_rebuild_never_wins() {
    use fathom_server::estate::{self, IndexKeys, Row};

    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate_org = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate_org).await;
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate_org.organisation, estate_org.steward.account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, &ring, &ctx)
        .await
        .expect("tenant key");
    let org = estate_org.organisation.to_string();
    let index = IndexKeys::derive(&tenant_key, &org);
    let d = design.to_string();
    let row = |element: &str, kind: &'static str, name: &str, serial: &str| Row {
        element: element.into(),
        kind,
        open: element.into(),
        name: name.into(),
        model: "EX4300-48T".into(),
        serial: serial.into(),
        device: String::new(),
        place: String::new(),
        addresses: Vec::new(),
        ports: Vec::new(),
        work: None,
        touch: None,
        point: None,
        wifi: None,
    };
    let version_two = vec![
        row("e1", "device", "core-sw-01", "PE3714AF0001"),
        row("e2", "device", "core-sw-02", "PE3714AF0002"),
        row("e3", "card", "core-sw-01 slot 1", "CARD00000003"),
        row("e4", "device", "edge-rtr-01", "JN11F2A30004"),
    ];
    // e1 carries "PCI scope"; e3 is a card, so the same tag on it never reaches its row.
    let mut tagged = estate::DesignTags::default();
    tagged
        .by_element
        .insert("e1".into(), vec!["PCI scope".into()]);
    tagged
        .by_element
        .insert("e3".into(), vec!["PCI scope".into()]);
    estate::replace_design(
        &tx,
        &index,
        &org,
        &d,
        2,
        &version_two,
        &tagged,
        &Default::default(),
    )
    .await
    .expect("indexed at version 2");
    let ids = vec![d.clone()];
    let search = |q: &'static str, kind: Option<&'static str>| {
        let (tx, index, org, ids) = (&tx, &index, org.clone(), ids.clone());
        async move {
            hit_elements(
                &estate::search(tx, index, &org, &ids, q, kind, 100)
                    .await
                    .expect("search"),
            )
        }
    };

    assert_eq!(search("core", None).await, ["e1", "e2", "e3"], "one word");
    assert_eq!(
        search("core", Some("device")).await,
        ["e1", "e2"],
        "word and kind"
    );
    assert_eq!(
        search("core-sw-01", None).await,
        ["e1", "e3"],
        "a longer prefix"
    );
    assert_eq!(
        search("core slot", None).await,
        ["e3"],
        "every word must match"
    );
    assert_eq!(
        search("ex4300 core-sw-0", Some("device")).await,
        ["e1", "e2"],
        "two common words and a kind"
    );
    assert_eq!(
        search("pe3714af0002", Some("device")).await,
        ["e2"],
        "a serial with the device filter, the query that took 15 s at a million"
    );
    assert_eq!(
        search("core edge", None).await,
        Vec::<String>::new(),
        "no row has both"
    );
    assert_eq!(search("nothing-here", None).await, Vec::<String>::new());
    assert_eq!(
        search("tag:pci  SCOPE", None).await,
        ["e1"],
        "a tag across designs, by its key, a device's own"
    );
    assert_eq!(search("tag:pci", None).await, Vec::<String>::new());
    assert_eq!(search("", Some("card")).await, ["e3"], "a kind alone");
    assert_eq!(
        search("", None).await,
        Vec::<String>::new(),
        "nothing asked"
    );

    // A rebuild that read version 1 arrives after version 2 was indexed: nothing changes.
    let version_one = vec![row("e9", "device", "old-name-01", "OLD000000009")];
    estate::replace_design(
        &tx,
        &index,
        &org,
        &d,
        1,
        &version_one,
        &estate::DesignTags::default(),
        &Default::default(),
    )
    .await
    .expect("an older rebuild is not an error");
    assert_eq!(
        search("old", None).await,
        Vec::<String>::new(),
        "older rows not put back"
    );
    assert_eq!(search("edge", None).await, ["e4"], "newer rows kept");
    let built = estate::built_versions(&tx, &org, &ids)
        .await
        .expect("built");
    assert_eq!(built.get(&d).copied(), Some(2));

    // The same version again, or a newer one, still replaces.
    let version_three = vec![row("e5", "device", "spine-01", "SP0000000005")];
    estate::replace_design(
        &tx,
        &index,
        &org,
        &d,
        3,
        &version_three,
        &estate::DesignTags::default(),
        &Default::default(),
    )
    .await
    .expect("indexed at version 3");
    assert_eq!(search("spine", None).await, ["e5"]);
    assert_eq!(
        search("core", None).await,
        Vec::<String>::new(),
        "version 2's rows replaced"
    );
    tx.rollback().await.expect("rollback");
}

/// **A new design is held to the guards: all it holds is new (an import, or a copy built in
/// the browser).** A 40-octet SSID is refused and no design is made; 32 octets is kept.
#[tokio::test]
async fn a_new_design_with_a_refused_value_is_not_created() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = repo::create_scope(
        &pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("scope");
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = format!(
        "/organisations/{}/scopes/{}/designs",
        estate.organisation, scope.id
    );
    let long = save_body(
        CURRENT_SCHEMA_WIRE_VERSION,
        &a_payload_with_a_wifi_network(44, &"w".repeat(40)),
    );
    let (status, resp) = call(addr, &drawer, "POST", &path, &long).await;
    let resp = String::from_utf8_lossy(&resp).into_owned();
    assert_eq!(status, "422", "{resp}");
    assert!(resp.contains("at most 32 octets"), "{resp}");
    // The guard runs before the row is inserted, in the same transaction: nothing is made.

    let fits = save_body(
        CURRENT_SCHEMA_WIRE_VERSION,
        &a_payload_with_a_wifi_network(45, &"w".repeat(32)),
    );
    let (status, resp) = call(addr, &drawer, "POST", &path, &fits).await;
    let resp = String::from_utf8_lossy(&resp).into_owned();
    assert_eq!(status, "200", "{resp}");
    assert!(resp.contains("\"latest_version\":1"), "{resp}");
}

// ---------------------------------------------------------------------------
// #50: removing access given to the whole organisation, and making an existing member a Steward
// ---------------------------------------------------------------------------

/// The hex `bytes` of a proposal or revoke-bytes answer, decoded.
fn d50_bytes(answer: &[u8]) -> Vec<u8> {
    let text = json_field(answer, "bytes");
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// GET the revoke bytes at `path` as `by`, sign them, POST them back. Answers the POST.
async fn d50_revoke(addr: SocketAddr, by: &Person, path: &str) -> (String, Vec<u8>) {
    let (status, prep) = call(addr, by, "GET", path, b"").await;
    if status != "200" {
        return (status, prep);
    }
    let mut body = Vec::new();
    lp(&mut body, json_field(&prep, "at").as_bytes());
    lp(&mut body, hex(by.key.sign(&d50_bytes(&prep))).as_bytes());
    call(addr, by, "POST", path, &body).await
}

#[tokio::test]
async fn a_root_steward_removes_access_given_to_the_whole_organisation() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    designs::write_version(
        &pool,
        &ring,
        estate.organisation,
        estate.steward.account,
        design,
        b"on file",
        1,
    )
    .await
    .expect("seed");
    let (reader, grant) =
        a_member_with_revocable_grant(&pool, &ring, &estate, "d50-root-reader", Capability::Read)
            .await;
    let scoped_steward = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "d50-scoped",
        scope,
        Capability::Steward,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let open = format!("/organisations/{}/designs/{}", estate.organisation, design);
    let root_path = format!(
        "/organisations/{}/grants/{grant}/revoke",
        estate.organisation
    );

    let (status, _) = call(addr, &reader, "GET", &open, b"").await;
    assert_eq!(status, "200", "the organisation-wide Read works first");

    // A folder's Steward does not steward the organisation, and the folder route does not
    // reach a grant made above the folder.
    let (status, _) = call(addr, &scoped_steward, "GET", &root_path, b"").await;
    assert_eq!(
        status, "403",
        "a folder Steward cannot remove organisation-wide access"
    );
    let (status, _) = call(
        addr,
        &estate.steward,
        "GET",
        &share_path(&estate, scope, &format!("grants/{grant}/revoke")),
        b"",
    )
    .await;
    assert_eq!(
        status, "403",
        "the folder route does not reach a root grant"
    );
    // Nor the reader themselves.
    let (status, _) = call(addr, &reader, "GET", &root_path, b"").await;
    assert_eq!(status, "403");

    let (status, answer) = d50_revoke(addr, &estate.steward, &root_path).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
    let (status, _) = call(addr, &reader, "GET", &open, b"").await;
    assert_eq!(status, "403", "removed: the next request is refused");

    // Once revoked, it cannot be revoked again.
    let (status, _) = call(addr, &estate.steward, "GET", &root_path, b"").await;
    assert_eq!(status, "403");
}

#[tokio::test]
async fn a_steward_cannot_remove_their_own_access_or_a_genesis_grant() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let genesis: String = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT id FROM scope_grants WHERE organisation_id = $1 AND is_genesis",
            &[&estate.organisation.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    let (status, _) = call(
        addr,
        &estate.steward,
        "GET",
        &format!(
            "/organisations/{}/grants/{genesis}/revoke",
            estate.organisation
        ),
        b"",
    )
    .await;
    assert_eq!(
        status, "403",
        "a genesis grant, the caller's own, is not removable here"
    );
}

/// The body of `POST .../stewards/propose`.
fn d50_steward_propose(by: &Person, person: &Person, scope: Option<ScopeId>) -> Vec<u8> {
    let mut body = Vec::new();
    lp(&mut body, hex(by.key.fingerprint()).as_bytes());
    lp(&mut body, person.account.to_string().as_bytes());
    lp(
        &mut body,
        scope.map(|s| s.to_string()).unwrap_or_default().as_bytes(),
    );
    body
}

/// The body of `POST .../stewards/sign` for a proposal, with the expiry and sole flag
/// overridable so a test can forge them.
fn d50_steward_sign(
    proposal: &[u8],
    signer: &Person,
    scope: Option<ScopeId>,
    expires: Option<i64>,
    sole: Option<&str>,
) -> Vec<u8> {
    let signature = signer.key.sign(&d50_bytes(proposal));
    let mut body = Vec::new();
    lp(&mut body, json_field(proposal, "subject").as_bytes());
    lp(
        &mut body,
        scope.map(|s| s.to_string()).unwrap_or_default().as_bytes(),
    );
    for key in [
        "effective_from_unix",
        "auth_epoch",
        "granter_key_fpr",
        "subject_key_fpr",
        "root_pubkey_fpr",
    ] {
        lp(&mut body, json_field(proposal, key).as_bytes());
    }
    let expires_at = expires
        .map(|e| e.to_string())
        .unwrap_or_else(|| json_field(proposal, "expires_at_unix"));
    lp(&mut body, expires_at.as_bytes());
    let sole_flag = sole.map(str::to_string).unwrap_or_else(|| {
        if json_field(proposal, "sole_steward_appointment") == "true" {
            "1".into()
        } else {
            "0".into()
        }
    });
    lp(&mut body, sole_flag.as_bytes());
    lp(&mut body, hex(signature).as_bytes());
    body
}

#[tokio::test]
async fn a_sole_steward_makes_an_existing_member_a_steward_and_it_waits_a_day() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let member = a_member_with(&pool, &ring, &estate, "d50-to-steward", None).await;
    let bystander = a_member_with(&pool, &ring, &estate, "d50-bystander", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let propose = format!("/organisations/{}/stewards/propose", estate.organisation);
    let sign = format!("/organisations/{}/stewards/sign", estate.organisation);

    // A plain member cannot propose anyone, themselves included.
    let (status, _) = call(
        addr,
        &bystander,
        "POST",
        &propose,
        &d50_steward_propose(&bystander, &member, None),
    )
    .await;
    assert_eq!(status, "403");
    // The caller cannot appoint themselves.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &propose,
        &d50_steward_propose(&estate.steward, &estate.steward, None),
    )
    .await;
    assert_ne!(status, "200", "a Steward cannot propose themselves");

    let (status, proposal) = call(
        addr,
        &estate.steward,
        "POST",
        &propose,
        &d50_steward_propose(&estate.steward, &member, None),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&proposal));
    assert_eq!(json_field(&proposal, "capability"), "steward");
    assert_eq!(
        json_field(&proposal, "sole_steward_appointment"),
        "true",
        "the genesis Steward is alone, so this is the sole-steward path"
    );
    let expires: i64 = json_field(&proposal, "expires_at_unix").parse().unwrap();
    assert!(expires > now_unix() + 364 * 24 * 3600 && expires <= now_unix() + 365 * 24 * 3600);
    let effective: i64 = json_field(&proposal, "effective_from_unix")
        .parse()
        .unwrap();
    assert!(
        effective >= now_unix() + 23 * 3600,
        "a sole appointment waits a day (§3.5)"
    );

    // Forged expiry past a year, and a forged sole flag, are refused and write nothing.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &sign,
        &d50_steward_sign(
            &proposal,
            &estate.steward,
            None,
            Some(now_unix() + 400 * 24 * 3600),
            None,
        ),
    )
    .await;
    assert_eq!(status, "400", "an expiry past a year is refused");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &sign,
        &d50_steward_sign(&proposal, &estate.steward, None, None, Some("0")),
    )
    .await;
    assert_ne!(
        status, "200",
        "a sole flag the state does not say is refused"
    );

    // Signed by someone else's key: refused.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &sign,
        &d50_steward_sign(&proposal, &member, None, None, None),
    )
    .await;
    assert_ne!(status, "200", "a signature by another key is refused");

    let (status, signed) = call(
        addr,
        &estate.steward,
        "POST",
        &sign,
        &d50_steward_sign(&proposal, &estate.steward, None, None, None),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&signed));
    assert_eq!(json_field(&signed, "needs_second"), "false");
    let grant = json_field(&signed, "grant");
    let row = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT capability, scope_id IS NULL, sole_steward_appointment, subject_id \
               FROM scope_grants WHERE id = $1",
            &[&grant],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>(0), "steward");
    assert!(row.get::<_, bool>(1), "a Steward of the whole organisation");
    assert!(row.get::<_, bool>(2));
    assert_eq!(row.get::<_, String>(3), member.account.to_string());

    // Not yet: the day has not passed, so the new Steward cannot list the organisation's
    // browsers' folder access either. Their own Steward check refuses today.
    let (status, _) = call(
        addr,
        &member,
        "POST",
        &propose,
        &d50_steward_propose(&member, &bystander, None),
    )
    .await;
    assert_eq!(
        status, "403",
        "a sole appointment is not in force for a day"
    );
}

#[tokio::test]
async fn a_steward_appointment_on_a_folder_needs_a_steward_there_and_a_member() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, _design) = a_scope_and_design(&pool, &estate).await;
    let drawer =
        a_member_with_scope(&pool, &ring, &estate, "d50-drawer", scope, Capability::Draw).await;
    let member = a_member_with(&pool, &ring, &estate, "d50-folder-member", None).await;
    let outsider = bootstrap(&pool, &ring).await.steward;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let propose = format!("/organisations/{}/stewards/propose", estate.organisation);

    // Draw on the folder is not Steward there.
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &propose,
        &d50_steward_propose(&drawer, &member, Some(scope)),
    )
    .await;
    assert_eq!(status, "403");
    // Someone from another organisation is not a member here.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &propose,
        &d50_steward_propose(&estate.steward, &outsider, Some(scope)),
    )
    .await;
    assert_ne!(
        status, "200",
        "only a member of this organisation can be made a Steward"
    );

    let (status, proposal) = call(
        addr,
        &estate.steward,
        "POST",
        &propose,
        &d50_steward_propose(&estate.steward, &member, Some(scope)),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&proposal));
    // The scope is in the signed bytes: the same signature sent for the whole organisation
    // is refused.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{}/stewards/sign", estate.organisation),
        &d50_steward_sign(&proposal, &estate.steward, None, None, None),
    )
    .await;
    assert_ne!(
        status, "200",
        "a folder appointment cannot be replayed at the root"
    );
    let (status, signed) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{}/stewards/sign", estate.organisation),
        &d50_steward_sign(&proposal, &estate.steward, Some(scope), None, None),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&signed));
}

/// With a second Steward of the whole organisation, an appointment is not the sole path: it
/// starts now, needs that Steward's second, and gives nothing until then. An expiry of a day
/// or less is refused like one past a year.
#[tokio::test]
async fn with_two_stewards_an_appointment_waits_for_the_second_and_gives_nothing_before() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (estate, others) = bootstrap_stewards(&pool, &ring, 2).await;
    let member = a_member_with(&pool, &ring, &estate, "d50-seconded", None).await;
    let third = a_member_with(&pool, &ring, &estate, "d50-third", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let propose = format!("/organisations/{}/stewards/propose", estate.organisation);
    let sign = format!("/organisations/{}/stewards/sign", estate.organisation);
    assert_eq!(others.len(), 1);

    let (status, proposal) = call(
        addr,
        &estate.steward,
        "POST",
        &propose,
        &d50_steward_propose(&estate.steward, &member, None),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&proposal));
    assert_eq!(json_field(&proposal, "sole_steward_appointment"), "false");
    let effective: i64 = json_field(&proposal, "effective_from_unix")
        .parse()
        .unwrap();
    assert!(
        (effective - now_unix()).abs() <= 60,
        "it starts now, not in a day"
    );

    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &sign,
        &d50_steward_sign(
            &proposal,
            &estate.steward,
            None,
            Some(now_unix() + 3600),
            None,
        ),
    )
    .await;
    assert_eq!(status, "400", "an expiry within a day is refused");

    let (status, signed) = call(
        addr,
        &estate.steward,
        "POST",
        &sign,
        &d50_steward_sign(&proposal, &estate.steward, None, None, None),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&signed));
    assert_eq!(json_field(&signed, "needs_second"), "true");

    // Unseconded, the member is no Steward: they may not appoint anyone.
    let (status, _) = call(
        addr,
        &member,
        "POST",
        &propose,
        &d50_steward_propose(&member, &third, None),
    )
    .await;
    assert_eq!(status, "403", "an unseconded appointment gives nothing");
}

// ---------------------------------------------------------------------------
// Receive and Unsorted (ADR-0094 decision 10; migration 0120; VER-5)
// ---------------------------------------------------------------------------

/// A JPEG-shaped photo as a phone camera writes one: Exif with a GPS position before the picture.
/// The server knows a picture by its segments only, so the scan data is just the tag.
fn a_jpeg(tag: &str) -> Vec<u8> {
    let exif = b"Exif\0\0MM\0*GPSLatitude 51.5007N";
    let mut b = vec![0xff, 0xd8, 0xff, 0xe1];
    b.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
    b.extend_from_slice(exif);
    b.extend_from_slice(&a_clean_jpeg(tag)[2..]);
    b
}

/// What the server keeps of [`a_jpeg`]: the picture, no metadata.
fn a_clean_jpeg(tag: &str) -> Vec<u8> {
    let mut b = vec![0xff, 0xd8, 0xff, 0xdb, 0, 3, 0, 0xff, 0xda, 0, 3, 1];
    b.extend_from_slice(tag.as_bytes());
    b.extend_from_slice(&[0xff, 0xd9]);
    b
}

fn unsorted_path(estate: &Estate, design: impl std::fmt::Display) -> String {
    format!(
        "/organisations/{}/designs/{}/unsorted",
        estate.organisation, design
    )
}

fn receive_body(read: &str, note: Option<&str>, place: Option<&str>) -> Vec<u8> {
    let mut fields = vec![("read", jstr(read))];
    if let Some(n) = note {
        fields.push(("note", jstr(n)));
    }
    if let Some(p) = place {
        fields.push(("place", jstr(p)));
    }
    canon(fields)
}

/// `{entries: [{id, ifVersion, became?}]}`.
fn entries_body(items: &[(&str, i64, Option<&str>)]) -> Vec<u8> {
    let list = items
        .iter()
        .map(|(id, v, became)| {
            let mut m = std::collections::BTreeMap::new();
            m.insert("id".to_string(), jstr(id));
            m.insert("ifVersion".to_string(), fathom_canon::Json::Int(*v));
            if let Some(b) = became {
                m.insert("became".to_string(), jstr(b));
            }
            fathom_canon::Json::Obj(m)
        })
        .collect();
    canon(vec![("entries", fathom_canon::Json::Arr(list))])
}

async fn receive(addr: SocketAddr, who: &Person, path: &str, read: &str) -> Obj {
    expect_ok(
        call(
            addr,
            who,
            "POST",
            path,
            &receive_body(read, None, Some(A_RACK)),
        )
        .await,
    )
    .await
}

#[tokio::test]
async fn unsorted_refuses_a_caller_without_read_the_same_for_a_real_design_and_an_invented_one() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ungranted = a_member_as(&pool, &ring, &estate, "ungranted", repo::Role::Member).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let real = unsorted_path(&estate, design);
    let fake = unsorted_path(&estate, a_design_id_nothing_was_ever_created_under());
    let id = fathom_server::ids::new_ulid().to_string();
    let calls: Vec<(&str, String, Vec<u8>)> = vec![
        (
            "POST",
            String::new(),
            receive_body("FOC2145X0AB", None, None),
        ),
        ("GET", String::new(), Vec::new()),
        ("POST", format!("/{id}/photos"), a_jpeg("x")),
        ("GET", format!("/{id}/photos/1"), Vec::new()),
        (
            "POST",
            "/sort".to_string(),
            entries_body(&[(&id, 1, Some(&a_node(1)))]),
        ),
        (
            "POST",
            "/discard".to_string(),
            entries_body(&[(&id, 1, None)]),
        ),
    ];
    for (method, tail, body) in calls {
        let (rs, rb) = call(addr, &ungranted, method, &format!("{real}{tail}"), &body).await;
        let (fs, fb) = call(addr, &ungranted, method, &format!("{fake}{tail}"), &body).await;
        assert_eq!(
            rs,
            "403",
            "{method} {tail}: {}",
            String::from_utf8_lossy(&rb)
        );
        assert_eq!(
            (rs, rb),
            (fs, fb),
            "{method} {tail}: real and invented read the same"
        );
    }
    let client = support::superuser_client_on_test_database().await;
    let n: i64 = client
        .query_one(
            "SELECT count(*) FROM unsorted_entries WHERE organisation_id = $1",
            &[&estate.organisation.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 0, "the refused add stored nothing");
}

/// The plan's "done when": three boxes received on a phone become one device to place and two
/// spares at a desk, in one call, with their serials and photos.
#[tokio::test]
async fn unsorted_three_boxes_received_become_one_device_and_two_spares() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);

    // Ann receives three boxes on her phone; the first with a note.
    let first = expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &path,
            &receive_body("FOC2145X0AB", Some(" dented\n box "), Some(A_RACK)),
        )
        .await,
    )
    .await;
    assert_eq!(text_of(&first, "read"), "FOC2145X0AB");
    assert_eq!(text_of(&first, "note"), "dented box");
    assert_eq!(text_of(&first, "place"), A_RACK);
    assert_eq!(text_of(&first, "state"), "waiting");
    assert_eq!(text_of(&first, "addedByName"), "ann");
    assert_eq!(int_of(&first, "photos"), 0);
    let e1 = text_of(&first, "id");
    let e2 = text_of(&receive(addr, &ann, &path, "FOC2145X0AC").await, "id");
    let e3 = text_of(&receive(addr, &ann, &path, "FOC2145X0AD").await, "id");

    // A box with no label is kept by its photo alone.
    let bare = expect_ok(call(addr, &ann, "POST", &path, &canon(vec![])).await).await;
    assert_eq!(text_of(&bare, "read"), "");

    // A note typed after the scan, by the one who added it only.
    let noted = expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{e2}/note"),
            &canon(vec![("note", jstr("two in one box"))]),
        )
        .await,
    )
    .await;
    assert_eq!(text_of(&noted, "note"), "two in one box");
    assert_eq!(
        text_of(&noted, "read"),
        "FOC2145X0AC",
        "what was read stays"
    );
    let (status, _) = call(
        addr,
        &bob,
        "POST",
        &format!("{path}/{e2}/note"),
        &canon(vec![("note", jstr("x"))]),
    )
    .await;
    assert_eq!(status, "404");
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{e2}/note"),
        &canon(vec![("note", jstr("enable secret cisco123"))]),
    )
    .await;
    assert_eq!(status, "422", "a note is checked as a count's is");

    // Photos: two at most, pictures only, and only by the one who added the entry.
    for (n, e) in [(1, &e1), (2, &e2), (3, &e3)] {
        let r = expect_ok(
            call(
                addr,
                &ann,
                "POST",
                &format!("{path}/{e}/photos"),
                &a_jpeg(&format!("box{n}")),
            )
            .await,
        )
        .await;
        assert_eq!(int_of(&r, "photos"), 1);
    }
    expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{e1}/photos"),
            &a_jpeg("label"),
        )
        .await,
    )
    .await;
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{e1}/photos"),
        &a_jpeg("3rd"),
    )
    .await;
    assert_eq!(status, "429", "a third photo");
    let (status, _) = call(
        addr,
        &ann,
        "POST",
        &format!("{path}/{e2}/photos"),
        b"not a picture",
    )
    .await;
    assert_eq!(status, "400", "not a picture");
    let (status, _) = call(
        addr,
        &bob,
        "POST",
        &format!("{path}/{e2}/photos"),
        &a_jpeg("b"),
    )
    .await;
    assert_eq!(status, "404", "someone else's entry is not there");

    // Each reader sees only their own; a drawer sees all four, and the photos.
    let (_, body) = call(addr, &ann, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 4);
    let (_, body) = call(addr, &bob, "GET", &path, b"").await;
    assert_eq!(list_of(&body).len(), 0);
    let (status, _) = call(addr, &bob, "GET", &format!("{path}/{e1}/photos/1"), b"").await;
    assert_eq!(status, "404");
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    let all = list_of(&body);
    assert_eq!(all.len(), 4);
    let versions: std::collections::BTreeMap<String, i64> = all
        .iter()
        .map(|e| (text_of(e, "id"), int_of(e, "version")))
        .collect();
    let (status, photo) = call(addr, &drawer, "GET", &format!("{path}/{e1}/photos/2"), b"").await;
    assert_eq!(status, "200");
    assert_eq!(photo, a_clean_jpeg("label"), "kept without its Exif");
    let (status, photo) = call(addr, &ann, "GET", &format!("{path}/{e1}/photos/1"), b"").await;
    assert_eq!(status, "200", "the one who added it reads it back");
    assert_eq!(photo, a_clean_jpeg("box1"));

    // A reader sorts nothing.
    let sorting = [
        (
            e1.as_str(),
            versions[&e1],
            Some(format!("device:{}", fathom_server::ids::new_ulid())),
        ),
        (
            e2.as_str(),
            versions[&e2],
            Some(format!("stock-item:{}", fathom_server::ids::new_ulid())),
        ),
        (
            e3.as_str(),
            versions[&e3],
            Some(format!("stock-item:{}", fathom_server::ids::new_ulid())),
        ),
    ];
    let sort_body = entries_body(
        &sorting
            .iter()
            .map(|(id, v, b)| (*id, *v, b.as_deref()))
            .collect::<Vec<_>>(),
    );
    let (status, _) = call(addr, &ann, "POST", &format!("{path}/sort"), &sort_body).await;
    assert_eq!(status, "403");

    // All or none: one stale version refuses the lot.
    let stale = entries_body(&[
        (&e1, versions[&e1], Some(&a_node(1))),
        (&e2, 1, Some(&a_node(2))),
    ]);
    let (status, _) = call(addr, &drawer, "POST", &format!("{path}/sort"), &stale).await;
    assert_eq!(status, "409");
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    assert!(list_of(&body)
        .iter()
        .all(|e| text_of(e, "state") == "waiting"));

    // The drawer sorts the three in one call.
    let (status, body) = call(addr, &drawer, "POST", &format!("{path}/sort"), &sort_body).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let done = list_of(&body);
    assert_eq!(done.len(), 3);
    for (e, (_, _, became)) in done.iter().zip(sorting.iter()) {
        assert_eq!(text_of(e, "state"), "sorted");
        assert_eq!(&text_of(e, "became"), became.as_ref().unwrap());
        assert_eq!(text_of(e, "decidedBy"), drawer.account.to_string());
        assert_eq!(int_of(e, "photos"), 0, "the photos were emptied");
    }
    assert_eq!(
        text_of(&done[0], "read"),
        "FOC2145X0AB",
        "the record keeps what was read"
    );
    let (status, _) = call(addr, &drawer, "GET", &format!("{path}/{e1}/photos/1"), b"").await;
    assert_eq!(status, "404", "an emptied photo is not there");
    let (status, _) = call(addr, &drawer, "POST", &format!("{path}/sort"), &sort_body).await;
    assert_eq!(status, "409", "sorted once");

    let client = support::superuser_client_on_test_database().await;
    let left: i64 = client
        .query_one(
            "SELECT COALESCE(sum(bytes), 0)::bigint FROM unsorted_photos WHERE entry_id = ANY($1)",
            &[&vec![e1.clone(), e2.clone(), e3.clone()]],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(left, 0);

    // Discarding re-seals what was read as empty.
    let bare_id = text_of(&bare, "id");
    let bare_v = int_of(&bare, "version");
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/discard"),
        &entries_body(&[(&bare_id, bare_v, None)]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (_, body) = call(addr, &ann, "GET", &path, b"").await;
    let mine = list_of(&body);
    let b = mine.iter().find(|e| text_of(e, "id") == bare_id).unwrap();
    assert_eq!(text_of(b, "state"), "discarded");
}

#[tokio::test]
async fn unsorted_discarding_empties_what_was_read_and_the_photos() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);

    let e = receive(addr, &ann, &path, "QWV-9931-DISCARD-ME").await;
    let id = text_of(&e, "id");
    let e = expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{id}/photos"),
            &a_jpeg("p"),
        )
        .await,
    )
    .await;
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/discard"),
        &entries_body(&[(&id, int_of(&e, "version"), None)]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    let all = list_of(&body);
    let d = all.iter().find(|x| text_of(x, "id") == id).unwrap();
    assert_eq!(text_of(d, "state"), "discarded");
    assert_eq!(text_of(d, "read"), "");
    assert_eq!(int_of(d, "photos"), 0);
    let (status, _) = call(addr, &drawer, "GET", &format!("{path}/{id}/photos/1"), b"").await;
    assert_eq!(status, "404");
    let client = support::superuser_client_on_test_database().await;
    let bytes: i32 = client
        .query_one(
            "SELECT bytes FROM unsorted_photos WHERE entry_id = $1",
            &[&id],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(bytes, 0);
}

#[tokio::test]
async fn unsorted_a_photo_is_refused_once_decided_under_another_design_and_over_the_limit() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (_other_scope, other) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);
    let other_path = unsorted_path(&estate, other);
    let photo = |id: &str, on: &str| format!("{on}/{id}/photos");

    // Under another design's path an entry is not there, though Ann may use that design.
    let e = receive(addr, &ann, &path, "LATE-PHOTO-0001").await;
    let id = text_of(&e, "id");
    let (status, _) = call(addr, &ann, "GET", &other_path, b"").await;
    assert_eq!(status, "200", "Ann can read the other design");
    let (status, _) = call(addr, &ann, "POST", &photo(&id, &other_path), &a_jpeg("x")).await;
    assert_eq!(status, "404", "an entry under another design's path");
    let (status, _) = call(
        addr,
        &ann,
        "GET",
        &format!("{other_path}/{id}/photos/1"),
        b"",
    )
    .await;
    assert_eq!(status, "404");

    // Over the limit, and pictures the phone never sends.
    let mut big = a_jpeg("big");
    big.splice(
        big.len() - 2..big.len() - 2,
        std::iter::repeat_n(7u8, 1_000_001),
    );
    let (status, _) = call(addr, &ann, "POST", &photo(&id, &path), &big).await;
    assert_eq!(status, "400", "a photo over 1 MB");
    let png = [
        &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..],
        b"tEXtGPS",
    ]
    .concat();
    let (status, _) = call(addr, &ann, "POST", &photo(&id, &path), &png).await;
    assert_eq!(
        status, "400",
        "a PNG: only a JPEG, which the server can clean"
    );
    let mut cut = a_jpeg("cut");
    cut.truncate(cut.len() - 2);
    let (status, _) = call(addr, &ann, "POST", &photo(&id, &path), &cut).await;
    assert_eq!(status, "400", "a JPEG with no end");

    // Once sorted or discarded, an entry takes no more photos.
    let d = receive(addr, &ann, &path, "LATE-PHOTO-0002").await;
    let did = text_of(&d, "id");
    let became = format!("stock-item:{}", fathom_server::ids::new_ulid());
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/sort"),
        &entries_body(&[(&id, int_of(&e, "version"), Some(&became))]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &format!("{path}/discard"),
        &entries_body(&[(&did, int_of(&d, "version"), None)]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    for gone in [&id, &did] {
        let (status, _) = call(addr, &ann, "POST", &photo(gone, &path), &a_jpeg("late")).await;
        assert_eq!(status, "409", "a photo after the entry was decided");
    }
    let client = support::superuser_client_on_test_database().await;
    let photos: i64 = client
        .query_one(
            "SELECT count(*) FROM unsorted_photos WHERE entry_id = ANY($1)",
            &[&vec![id.clone(), did.clone()]],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(photos, 0, "nothing was stored by any refused photo");
}
#[tokio::test]
async fn unsorted_an_entry_keeps_the_order_it_came_in_against_sealed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);
    let order = format!("stock-item:{}", fathom_server::ids::new_ulid());

    let with = |o: &str| canon(vec![("read", jstr("ORD-BOX-0001")), ("order", jstr(o))]);
    let e = expect_ok(call(addr, &ann, "POST", &path, &with(&order)).await).await;
    assert_eq!(text_of(&e, "order"), order);
    for bad in [
        "chassis:01JABCDEFGHJKMNPQRSTVWXYZ9",
        "stock-item:nope",
        "EX2300 x3",
    ] {
        let (status, _) = call(addr, &ann, "POST", &path, &with(bad)).await;
        assert_eq!(status, "400", "{bad} is not an order");
    }
    // Changing the note keeps the order; an entry with none says null.
    let id = text_of(&e, "id");
    let noted = expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{id}/note"),
            &canon(vec![("note", jstr("two boxes taped"))]),
        )
        .await,
    )
    .await;
    assert_eq!(text_of(&noted, "order"), order);
    let plain = receive(addr, &ann, &path, "NO-ORDER-0002").await;
    assert!(matches!(plain.get("order"), Some(fathom_canon::Json::Null)));
    // The order is inside the sealed body, not beside it.
    let client = support::superuser_client_on_test_database().await;
    let clear: i64 = client
        .query_one(
            "SELECT count(*) FROM unsorted_entries \
             WHERE position(convert_to($1, 'UTF8') in ciphertext) > 0",
            &[&order],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(clear, 0);
}

#[tokio::test]
async fn unsorted_an_entry_and_a_photo_are_sealed_at_rest_and_bound_to_their_rows() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);

    let read = "ZQX-5512-UNIQUE-BOX";
    let a = expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &path,
            &receive_body(read, Some("Hartwell crate"), None),
        )
        .await,
    )
    .await;
    let b = receive(addr, &ann, &path, "ZQX-5513-OTHER-BOX").await;
    let (a, b) = (text_of(&a, "id"), text_of(&b, "id"));
    let picture = a_jpeg("PICTURE-OF-A-LABEL-FOC2145X0AB");
    expect_ok(call(addr, &ann, "POST", &format!("{path}/{a}/photos"), &picture).await).await;
    expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{b}/photos"),
            &a_jpeg("other"),
        )
        .await,
    )
    .await;

    let client = support::superuser_client_on_test_database().await;
    let row = client
        .query_one(
            "SELECT t::text, ciphertext, nonce FROM unsorted_entries t WHERE id = $1",
            &[&a],
        )
        .await
        .unwrap();
    let (rendered, ciphertext, nonce): (String, Vec<u8>, Vec<u8>) =
        (row.get(0), row.get(1), row.get(2));
    for needle in [read, "UNIQUE", "Hartwell"] {
        assert!(!rendered.contains(needle), "{needle} in {rendered}");
        assert!(
            !ciphertext
                .windows(needle.len())
                .any(|w| w == needle.as_bytes()),
            "{needle} in the ciphertext"
        );
    }
    let photo = client
        .query_one(
            "SELECT ciphertext, nonce FROM unsorted_photos WHERE entry_id = $1 AND slot = 1",
            &[&a],
        )
        .await
        .unwrap();
    let (photo_ct, photo_nonce): (Vec<u8>, Vec<u8>) = (photo.get(0), photo.get(1));
    let needle = b"PICTURE-OF-A-LABEL";
    assert!(!photo_ct.windows(needle.len()).any(|w| w == needle));

    // Moved onto another entry, either sealed body fails to open.
    client
        .execute(
            "UPDATE unsorted_entries SET ciphertext = $1, nonce = $2 WHERE id = $3",
            &[&ciphertext, &nonce, &b],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(status, "500");
    client
        .execute(
            "UPDATE unsorted_photos SET ciphertext = $1, nonce = $2 WHERE entry_id = $3",
            &[&photo_ct, &photo_nonce, &b],
        )
        .await
        .unwrap();
    let (status, _) = call(addr, &drawer, "GET", &format!("{path}/{b}/photos/1"), b"").await;
    assert_eq!(status, "500", "a photo is bound to its entry");
    // The entry's place is bound into its body.
    client
        .execute(
            "UPDATE unsorted_entries SET place = 'rack:01JABCDEFGHJKMNPQRSTVWXYZ9' WHERE id = $1",
            &[&a],
        )
        .await
        .unwrap();
    let (status, photo) = call(addr, &drawer, "GET", &format!("{path}/{a}/photos/1"), b"").await;
    assert_eq!(status, "200", "the photo itself still opens");
    assert_eq!(photo, a_clean_jpeg("PICTURE-OF-A-LABEL-FOC2145X0AB"));
}

#[tokio::test]
async fn unsorted_the_app_role_cannot_delete_or_rewrite_and_the_database_binds_who() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let bob = a_member_with(&pool, &ring, &estate, "bob", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);
    let id = text_of(&receive(addr, &ann, &path, "FOC2145X0AB").await, "id");
    expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{id}/photos"),
            &a_jpeg("p"),
        )
        .await,
    )
    .await;
    let org = estate.organisation.to_string();
    let (a, b) = (ann.account.to_string(), bob.account.to_string());

    for sql in [
        "DELETE FROM unsorted_entries WHERE id = $1",
        "DELETE FROM unsorted_photos WHERE entry_id = $1",
        "UPDATE unsorted_entries SET place = NULL WHERE id = $1",
        "UPDATE unsorted_entries SET added_by = added_by WHERE id = $1",
        "UPDATE unsorted_photos SET added_by = added_by WHERE entry_id = $1",
    ] {
        let r = run_as_app(&pool, &org, &a, &[(sql, &[&id])]).await;
        assert!(r.is_err(), "{sql} must be refused");
    }
    // Deciding in someone else's name is refused by the database itself.
    let r = run_as_app(
        &pool,
        &org,
        &a,
        &[(
            "UPDATE unsorted_entries SET state = 'discarded', decided_by = $2, decided_at = now() \
             WHERE id = $1",
            &[&id, &b],
        )],
    )
    .await;
    assert!(r.is_err(), "decided_by must be the session's account");
    // Adding in someone else's name is refused too.
    let other = fathom_server::ids::new_ulid().to_string();
    let r = run_as_app(
        &pool,
        &org,
        &a,
        &[(
            "INSERT INTO unsorted_entries (organisation_id, id, design_id, added_by, ciphertext, \
             nonce, key_epoch) VALUES ($1, $2, $3, $4, '\\x00', '\\x000000000000000000000000', 1)",
            &[&org, &other, &design.to_string(), &b],
        )],
    )
    .await;
    assert!(r.is_err(), "added_by must be the session's account");
}

#[tokio::test]
async fn unsorted_entries_do_not_cross_organisations_and_are_capped() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let path = unsorted_path(&estate, design);
    let id = text_of(&receive(addr, &ann, &path, "FOC2145X0AB").await, "id");
    let other = bootstrap(&pool, &ring).await;

    let count_as = |org: String| {
        let pool = pool.clone();
        let account = ann.account.to_string();
        async move {
            let mut conn = pool.get().await.unwrap();
            let tx = conn.transaction().await.unwrap();
            tx.execute(
                "SELECT set_config('app.tenant_id', $1, true), \
                        set_config('app.account_id', $2, true)",
                &[&org, &account],
            )
            .await
            .unwrap();
            let n: i64 = tx
                .query_one("SELECT count(*) FROM unsorted_entries", &[])
                .await
                .unwrap()
                .get(0);
            let p: i64 = tx
                .query_one("SELECT count(*) FROM unsorted_photos", &[])
                .await
                .unwrap()
                .get(0);
            (n, p)
        }
    };
    expect_ok(
        call(
            addr,
            &ann,
            "POST",
            &format!("{path}/{id}/photos"),
            &a_jpeg("p"),
        )
        .await,
    )
    .await;
    assert_eq!(count_as(estate.organisation.to_string()).await, (1, 1));
    assert_eq!(count_as(other.organisation.to_string()).await, (0, 0));

    // The design's ceiling: fill it as the superuser, then one more is refused.
    let client = support::superuser_client_on_test_database().await;
    client
        .execute(
            "INSERT INTO unsorted_entries (organisation_id, id, design_id, added_by, ciphertext, \
             nonce, key_epoch) \
             SELECT $1, substr(md5(g::text), 1, 26), $2, $3, '\\x00', \
                    '\\x000000000000000000000000', 1 \
             FROM generate_series(1, 499) g",
            &[
                &estate.organisation.to_string(),
                &design.to_string(),
                &estate.steward.account.to_string(),
            ],
        )
        .await
        .unwrap();
    let (status, body) = call(addr, &ann, "POST", &path, &receive_body("X1", None, None)).await;
    assert_eq!(status, "429", "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn accepting_a_count_moves_not_in_fathom_to_unsorted_and_empties_the_scan() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let ann = a_member_with(&pool, &ring, &estate, "ann", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let counts = counts_path(&estate, design);
    let path = unsorted_path(&estate, design);

    let id = start_count(addr, &ann, &counts, None).await;
    scan_found(addr, &ann, &counts, &id, "FOC2145X0AB", 1).await;
    for read in ["00:1A:2B:3C:4D:5E", "SN-NOT-IN-FATHOM"] {
        expect_ok(
            call(
                addr,
                &ann,
                "POST",
                &format!("{counts}/{id}/scans"),
                &scan_body(read, "unknown", None),
            )
            .await,
        )
        .await;
    }
    expect_ok(count_verb(addr, &ann, &counts, &id, "finish", 1).await).await;
    expect_ok(count_verb(addr, &drawer, &counts, &id, "accept", 2).await).await;

    let (_, body) = call(addr, &drawer, "GET", &path, b"").await;
    let all = list_of(&body);
    assert_eq!(all.len(), 2);
    let reads: Vec<String> = all.iter().map(|e| text_of(e, "read")).collect();
    assert_eq!(reads, ["00:1A:2B:3C:4D:5E", "SN-NOT-IN-FATHOM"]);
    for e in &all {
        assert_eq!(text_of(e, "countId"), id);
        assert_eq!(text_of(e, "place"), A_RACK, "where the count was");
        assert_eq!(text_of(e, "scannedByName"), "ann");
        assert_eq!(text_of(e, "addedBy"), drawer.account.to_string());
    }
    // The count keeps the found scan's text and holds Not in Fathom's only in Unsorted.
    let one = expect_ok(call(addr, &drawer, "GET", &format!("{counts}/{id}"), b"").await).await;
    let scans = match &one["scans"] {
        fathom_canon::Json::Arr(items) => items.clone(),
        other => panic!("scans: {other:?}"),
    };
    let reads: Vec<String> = scans
        .iter()
        .map(|s| match s {
            fathom_canon::Json::Obj(m) => text_of(m, "read"),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(reads, ["FOC2145X0AB", "", ""]);
}

// ---------------------------------------------------------------------------
// Discovery: sources and the sweep (sign-off research-discovery-status, #56)
// ---------------------------------------------------------------------------

/// A reader that answers ping, and a sweep with one agent it was asked about and one it was not.
struct Sweeping;

impl fathom_server::device_read::Transport for Sweeping {
    fn call(&self, request: fathom_canon::Json) -> fathom_server::device_read::ReaderFuture<'_> {
        Box::pin(async move {
            let op = match &request {
                fathom_canon::Json::Obj(m) => match m.get("op") {
                    Some(fathom_canon::Json::Str(o)) => o.clone(),
                    _ => String::new(),
                },
                _ => String::new(),
            };
            let body: &[u8] = match op.as_str() {
                "ping" => b"{\"ok\":true,\"protocol\":1}",
                "snmp_discover" => b"{\"asked\":254,\"found\":[{\"address\":\"10.20.5.7\",\"engineId\":\"80000009030000aabbcc\"},{\"address\":\"10.99.0.1\",\"engineId\":\"80000009030000ddeeff\"}],\"ok\":true,\"outcome\":\"swept\",\"protocol\":1}",
                _ => return Err("this stand-in answers ping and a sweep only".to_string()),
            };
            let mut b = body.to_vec();
            b.push(b'\n');
            Ok(fathom_canon::Json::parse_canonical(&b).expect("canonical JSON"))
        })
    }
}

/// A POST with its body as canonical JSON on one line, as a browser signs it.
async fn post(addr: SocketAddr, person: &Person, path: &str, body: &[u8]) -> (String, Vec<u8>) {
    let mut b = body.to_vec();
    if !b.ends_with(b"\n") {
        b.push(b'\n');
    }
    call(addr, person, "POST", path, &b).await
}

#[tokio::test]
async fn sources_sweeps_and_found_are_the_organisations_stewards_and_stay_inside_listed_ranges() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    // A Steward of the design's own folder: not the organisation's Steward, so refused every
    // organisation-wide part of discovery (the director's review of 2026-12-11).
    let folder_steward = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "folder-steward",
        scope,
        Capability::Steward,
    )
    .await;
    let addr = serve(
        app_with_reader(
            &pool,
            Arc::clone(&ring),
            Vec::new(),
            Some(Arc::new(Sweeping)),
        )
        .await,
    )
    .await;
    let org = estate.organisation;
    let steward = &estate.steward;

    // Reading on, one /16.
    let (status, body) = post(
        addr,
        steward,
        &format!("/organisations/{org}/device-read"),
        br#"{"on":true,"ranges":[{"cidr":"10.20.0.0/16"}]}"#,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    // A source: only a Steward adds one, only inside a listed range.
    let sources = format!("/organisations/{org}/device-read/sources");
    let login = fathom_server::ids::new_ulid().to_string();
    let inside = format!(r#"{{"address":"10.20.1.5","login":"{login}","name":"Zabbix"}}"#);
    for who in [&drawer, &folder_steward] {
        let (status, _) = post(addr, who, &sources, inside.as_bytes()).await;
        assert_eq!(status, "403");
    }
    let outside = format!(r#"{{"address":"192.168.9.5","login":"{login}","name":"Zabbix"}}"#);
    let (status, body) = post(addr, steward, &sources, outside.as_bytes()).await;
    assert_ne!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("outside every management range"));
    // A login nobody holds is refused: a Steward lists only a login they can open themselves (#579).
    let (status, body) = post(addr, steward, &sources, inside.as_bytes()).await;
    assert_eq!(status, "404", "{}", String::from_utf8_lossy(&body));
    // A row put in the table by hand is not trusted: it is shown by name to be removed, never read,
    // and it can be removed. A row with the organisation's seal is trusted (what Fathom itself
    // writes is exactly that).
    let su = support::superuser_client_on_test_database().await;
    let hand = fathom_server::ids::new_ulid().to_string();
    su.execute(
        "INSERT INTO device_read_sources (organisation_id, id, system, name, address, port, path, \
             login, added_by) \
         VALUES ($1, $2, 'zabbix', 'By hand', '10.20.1.6', 443, '/z', $3, $4)",
        &[
            &org.to_string(),
            &hand,
            &login,
            &steward.account.to_string(),
        ],
    )
    .await
    .unwrap();
    let (status, body) = call(addr, steward, "GET", &sources, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body).to_string();
    assert!(
        text.contains("By hand")
            && text.contains("\"untrusted\":true")
            && !text.contains("10.20.1.6"),
        "{text}"
    );
    let (status, _) = post(addr, steward, &format!("{sources}/{hand}/remove"), b"{}").await;
    assert_eq!(status, "200", "an untrusted row can be removed");
    let source_id = fathom_server::ids::new_ulid().to_string();
    let listed = fathom_server::discovery::Source::from_json(
        &fathom_canon::Json::Obj(
            [
                ("name", "Zabbix"),
                ("address", "10.20.1.5"),
                ("login", login.as_str()),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), fathom_canon::Json::Str(v.to_string())))
            .collect(),
        ),
        &fathom_server::device_read::Settings {
            on: true,
            ranges: vec![
                fathom_server::device_read::Range::parse("10.20.0.0/16", None, None).unwrap(),
            ],
            set_by: None,
            set_at_ms: None,
        },
    )
    .unwrap();
    let listed = fathom_server::discovery::Source {
        id: source_id.clone(),
        version: 1,
        ..listed
    };
    let seal = fathom_server::discovery::seal_of(&ring, &org.to_string(), &listed, false);
    su.execute(
        "INSERT INTO device_read_sources (organisation_id, id, system, name, address, port, path, \
             login, added_by, row_version, chain_seq, row_seal) \
         VALUES ($1, $2, 'zabbix', 'Zabbix', '10.20.1.5', 443, $3, $4, $5, 1, 0, $6)",
        &[
            &org.to_string(),
            &source_id,
            &listed.path,
            &login,
            &steward.account.to_string(),
            &seal.to_vec(),
        ],
    )
    .await
    .unwrap();
    let added = String::new();
    let (status, body) = call(addr, steward, "GET", &sources, b"").await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("10.20.1.5"));
    for who in [&drawer, &folder_steward] {
        let (status, body) = call(addr, who, "GET", &sources, b"").await;
        assert_eq!(status, "403");
        assert!(!String::from_utf8_lossy(&body).contains("10.20.1.5"));
    }

    // The design's Found list: the organisation's Steward picks the source and hides a find;
    // what the list is worked out from comes back. Nobody else touches it, not even a Steward
    // of the design's own folder, and a refusal does not say whether the source exists.
    let _ = &added;
    let found = format!("/organisations/{org}/designs/{design}/found");
    let choices = format!("{found}/choices");
    let pick = format!(r#"{{"groups":["Branch 12"],"source":"{source_id}"}}"#);
    let hide = br#"{"decision":"hidden","key":"ip:10.20.5.9"}"#;
    for who in [&drawer, &folder_steward] {
        for body in [pick.as_bytes(), hide, br#"{"source":"nope"}"#] {
            let (status, answer) = post(addr, who, &choices, body).await;
            assert_eq!(status, "403", "{}", String::from_utf8_lossy(body));
            assert!(!String::from_utf8_lossy(&answer).contains("no such source"));
        }
        let (status, _) = call(addr, who, "GET", &found, b"").await;
        assert_eq!(status, "403");
        let (status, _) = post(addr, who, &format!("{found}/read"), b"{}").await;
        assert_eq!(status, "403");
    }
    let (status, body) = post(addr, steward, &choices, pick.as_bytes()).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (status, _) = post(addr, steward, &choices, hide).await;
    assert_eq!(status, "200");
    let (status, _) = post(
        addr,
        steward,
        &choices,
        br#"{"decision":"gone","key":"ip:10.20.5.9"}"#,
    )
    .await;
    assert_eq!(status, "400");
    let (status, body) = call(addr, steward, "GET", &found, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body).to_string();
    assert!(text.contains("\"ip:10.20.5.9\":\"hidden\""), "{text}");
    assert!(text.contains("\"groups\":[\"Branch 12\"]"), "{text}");
    // The design's choices are sealed: the hidden address is not in the row in the clear.
    let raw: Vec<u8> = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT sealed FROM device_read_found WHERE organisation_id = $1 AND design_id = $2",
            &[&org.to_string(), &design.to_string()],
        )
        .await
        .expect("the design's choices")
        .get(0);
    assert!(!raw.windows(9).any(|w| w == b"10.20.5.9"));

    // A sweep: only a Steward, only inside a listed range, at most a /24.
    let sweep = format!("/organisations/{org}/device-read/sweep");
    for who in [&drawer, &folder_steward] {
        let (status, _) = post(addr, who, &sweep, br#"{"cidr":"10.20.5.0/24"}"#).await;
        assert_eq!(status, "403");
    }
    for bad in [r#"{"cidr":"10.21.0.0/24"}"#, r#"{"cidr":"10.20.0.0/22"}"#] {
        let (status, _) = post(addr, steward, &sweep, bad.as_bytes()).await;
        assert_ne!(status, "200", "{bad}");
    }
    assert_eq!(org_entries_of(org, "device_read_swept").await, 0);
    let (status, body) = post(addr, steward, &sweep, br#"{"cidr":"10.20.5.0/24"}"#).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    // The agent at an address the sweep did not ask is dropped.
    assert_eq!(body, b"{\"answered\":1,\"asked\":254,\"fresh\":1}\n");
    assert_eq!(org_entries_of(org, "device_read_swept").await, 1);
    // It waits in the Steward's list, and shows on the design's Found list.
    let (_, body) = call(
        addr,
        steward,
        "GET",
        &format!("/organisations/{org}/device-read/engines"),
        b"",
    )
    .await;
    let text = String::from_utf8_lossy(&body).to_string();
    assert!(
        text.contains("10.20.5.7") && !text.contains("10.99.0.1"),
        "{text}"
    );
    let (_, body) = call(addr, steward, "GET", &found, b"").await;
    assert!(String::from_utf8_lossy(&body).contains("80000009030000aabbcc"));
    let (status, body) = call(addr, &folder_steward, "GET", &found, b"").await;
    assert_eq!(status, "403");
    assert!(!String::from_utf8_lossy(&body).contains("80000009030000aabbcc"));
    // The same sweep again finds nothing new.
    let (_, body) = post(addr, steward, &sweep, br#"{"cidr":"10.20.5.0/24"}"#).await;
    assert_eq!(body, b"{\"answered\":1,\"asked\":254,\"fresh\":0}\n");

    // Removing the source keeps its row and files once more.
    let (status, _) = post(
        addr,
        steward,
        &format!("{sources}/{source_id}/remove"),
        b"{}",
    )
    .await;
    assert_eq!(status, "200");
    let (_, body) = call(addr, steward, "GET", &sources, b"").await;
    assert_eq!(body, b"{\"sources\":[]}\n");
    assert_eq!(org_entries_of(org, "device_read_source_set").await, 2); // the untrusted row's removal and this one's
}

/// A reader that answers ping and a NetBird first contact: one certificate and one issuing key.
/// It refuses a request that carries a login when no key is confirmed.
struct NetBirding(Arc<std::sync::atomic::AtomicUsize>);

const NB_CERT: &str = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99";
const NB_KEY: &str = "DF:86:89:2F:CA:1C:12:CD:50:BC:6A:0E:DA:B4:A2:95:2D:FC:39:01:51:9E:D0:6A:0B:38:C9:C0:3D:C7:ED:EE";

impl fathom_server::device_read::Transport for NetBirding {
    fn call(&self, request: fathom_canon::Json) -> fathom_server::device_read::ReaderFuture<'_> {
        Box::pin(async move {
            use fathom_canon::Json;
            let Json::Obj(m) = &request else {
                return Err("not an object".to_string());
            };
            let op = match m.get("op") {
                Some(Json::Str(o)) => o.clone(),
                _ => String::new(),
            };
            let body = match op.as_str() {
                "ping" => "{\"ok\":true,\"protocol\":1}".to_string(),
                "netbird_read" => {
                    self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(Json::Obj(job)) = m.get("job") else {
                        return Err("no job".to_string());
                    };
                    let learning =
                        matches!(job.get("confirmed"), Some(Json::Arr(a)) if a.is_empty());
                    if learning && m.contains_key("login") {
                        return Err("a first contact must carry no login".to_string());
                    }
                    format!(
                        "{{\"certificate\":\"{NB_CERT}\",\"host\":\"api.netbird.io\",\"issuers\":[{{\"key\":\"{NB_KEY}\",\"name\":\"Test Issuer A\"}}],\"ok\":true,\"outcome\":\"learned\",\"protocol\":1}}"
                    )
                }
                _ => return Err("this stand-in answers ping and NetBird only".to_string()),
            };
            let mut b = body.into_bytes();
            b.push(b'\n');
            Ok(fathom_canon::Json::parse_canonical(&b).expect("canonical JSON"))
        })
    }
}

#[tokio::test]
async fn netbird_hosts_are_a_stewards_a_public_name_needs_the_setting_and_only_a_shown_key_is_confirmed(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let folder_steward = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "folder-steward",
        scope,
        Capability::Steward,
    )
    .await;
    let addr = serve(
        app_with_reader(
            &pool,
            Arc::clone(&ring),
            Vec::new(),
            Some(Arc::new(NetBirding(Arc::default()))),
        )
        .await,
    )
    .await;
    let org = estate.organisation;
    let steward = &estate.steward;
    let (status, body) = post(
        addr,
        steward,
        &format!("/organisations/{org}/device-read"),
        br#"{"on":true,"ranges":[{"cidr":"10.20.0.0/16"}]}"#,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let base = format!("/organisations/{org}/netbird");
    let hosts = format!("{base}/hosts");
    let login = format!("cred_{}", fathom_server::ids::new_ulid());
    let cloud = format!(r#"{{"host":"api.netbird.io","login":"{login}","name":"NetBird Cloud"}}"#);

    // Nobody but the organisation's Steward lists, sees or sets anything.
    for who in [&drawer, &folder_steward] {
        let (status, _) = post(addr, who, &hosts, cloud.as_bytes()).await;
        assert_eq!(status, "403");
        let (status, _) = call(addr, who, "GET", &base, b"").await;
        assert_eq!(status, "403");
        let (status, _) = post(
            addr,
            who,
            &format!("{base}/public-hosts"),
            br#"{"on":true}"#,
        )
        .await;
        assert_eq!(status, "403");
    }
    // A named public host waits for the setting, which is off to begin with.
    let (status, body) = post(addr, steward, &hosts, cloud.as_bytes()).await;
    assert_ne!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("named public hosts are off"));
    assert_eq!(org_entries_of(org, "device_read_source_set").await, 0);
    let (status, _) = post(
        addr,
        steward,
        &format!("{base}/public-hosts"),
        br#"{"on":true}"#,
    )
    .await;
    assert_eq!(status, "200");
    // A self-hosted address must sit inside a listed range.
    let outside = format!(
        r#"{{"address":"192.168.9.5","host":"nb.example.net","login":"{login}","name":"Office"}}"#
    );
    let (status, body) = post(addr, steward, &hosts, outside.as_bytes()).await;
    assert_ne!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("outside every management range"));
    let (status, body) = post(addr, steward, &hosts, cloud.as_bytes()).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let added = String::from_utf8_lossy(&body).to_string();
    let id = added
        .split("\"id\":\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .expect("the new host's id")
        .to_string();
    assert!(added.contains("\"trust\":\"public_ca\""), "{added}");
    assert!(added.contains("\"confirmed\":[]"), "{added}");
    assert_eq!(org_entries_of(org, "device_read_source_set").await, 2);

    // Nothing to confirm before the reader has shown a key; a read sends nothing before then.
    let confirm = format!("{hosts}/{id}/confirm");
    let (status, body) = post(addr, steward, &confirm, br#"{"keys":["0b38c9c03dc7edee"]}"#).await;
    assert_ne!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("run Look first"));
    let read = format!("/organisations/{org}/designs/{design}/netbird/hosts/{id}/read");
    for who in [&drawer, &folder_steward] {
        let (status, _) = post(addr, who, &read, b"{}").await;
        assert_eq!(status, "403");
    }
    let (status, body) = post(addr, steward, &read, b"{}").await;
    assert_ne!(status, "200");
    assert!(
        String::from_utf8_lossy(&body).contains("Fathom sends no token until a Steward has"),
        "{}",
        String::from_utf8_lossy(&body)
    );

    // First contact: the stand-in shows a key, and it is kept for confirming.
    let (status, body) = post(addr, steward, &format!("{hosts}/{id}/learn"), b"{}").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body).to_string();
    assert!(
        text.contains("\"outcome\":\"learned\"") && text.contains(NB_KEY),
        "{text}"
    );
    // Only the end of a key it showed is accepted: a wrong one, a short one, and too many.
    for bad in [
        r#"{"keys":["0000000000000000"]}"#,
        r#"{"keys":["c9c03dc7edee"]}"#,
        r#"{"keys":["0b38c9c03dc7edee","0b38c9c03dc7edee","1","2","3"]}"#,
    ] {
        let (status, _) = post(addr, steward, &confirm, bad.as_bytes()).await;
        assert_ne!(status, "200", "{bad}");
    }
    for who in [&drawer, &folder_steward] {
        let (status, _) = post(addr, who, &confirm, br#"{"keys":["0b38c9c03dc7edee"]}"#).await;
        assert_eq!(status, "403");
    }
    // The tail as the key is written, with colons and capitals, is the same sixteen digits.
    let (status, body) = post(
        addr,
        steward,
        &confirm,
        br#"{"keys":["0B:38:C9:C0:3D:C7:ED:EE"]}"#,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (status, body) = post(addr, steward, &confirm, br#"{"keys":["0b38c9c03dc7edee"]}"#).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains(NB_KEY));
    let before = org_entries_of(org, "device_read_source_set").await;
    // Confirming nothing removes the key again.
    let (status, body) = post(addr, steward, &confirm, br#"{"keys":[]}"#).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("\"confirmed\":[]"));
    assert_eq!(
        org_entries_of(org, "device_read_source_set").await,
        before + 1
    );

    // The setting off again stops a first contact with a public name, and the host stays listed.
    let (status, _) = post(
        addr,
        steward,
        &format!("{base}/public-hosts"),
        br#"{"on":false}"#,
    )
    .await;
    assert_eq!(status, "200");
    let (status, body) = post(addr, steward, &format!("{hosts}/{id}/learn"), b"{}").await;
    assert_ne!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("named public hosts are off"));
    let (_, body) = call(addr, steward, "GET", &base, b"").await;
    assert!(String::from_utf8_lossy(&body).contains(&id));

    let (status, _) = post(addr, steward, &format!("{hosts}/{id}/remove"), b"{}").await;
    assert_eq!(status, "200");
    let (_, body) = call(addr, steward, "GET", &base, b"").await;
    assert_eq!(body, b"{\"hosts\":[],\"publicHosts\":false}\n");
}

/// A host edited in the database, by someone who can write there but holds no key, no longer
/// verifies: nothing is sent to it, whatever it was edited to (director's check on step two).
#[tokio::test]
async fn a_netbird_host_edited_in_the_database_fails_closed_and_nothing_is_sent() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let addr = serve(
        app_with_reader(
            &pool,
            Arc::clone(&ring),
            Vec::new(),
            Some(Arc::new(NetBirding(Arc::clone(&calls)))),
        )
        .await,
    )
    .await;
    let org = estate.organisation;
    let steward = &estate.steward;
    let (status, _) = post(
        addr,
        steward,
        &format!("/organisations/{org}/device-read"),
        br#"{"on":true,"ranges":[{"cidr":"10.20.0.0/16"}]}"#,
    )
    .await;
    assert_eq!(status, "200");
    let base = format!("/organisations/{org}/netbird");
    let hosts = format!("{base}/hosts");
    let (status, _) = post(
        addr,
        steward,
        &format!("{base}/public-hosts"),
        br#"{"on":true}"#,
    )
    .await;
    assert_eq!(status, "200");
    let login = format!("cred_{}", fathom_server::ids::new_ulid());
    let (status, body) = post(
        addr,
        steward,
        &hosts,
        format!(r#"{{"host":"api.netbird.io","login":"{login}","name":"NetBird Cloud"}}"#)
            .as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let id = String::from_utf8_lossy(&body)
        .split("\"id\":\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .expect("id")
        .to_string();
    let (status, _) = post(addr, steward, &format!("{hosts}/{id}/learn"), b"{}").await;
    assert_eq!(status, "200");
    let (status, _) = post(
        addr,
        steward,
        &format!("{hosts}/{id}/confirm"),
        br#"{"keys":["0b38c9c03dc7edee"]}"#,
    )
    .await;
    assert_eq!(status, "200");
    // It lists and looks, sealed as it was filed.
    let (status, _) = call(addr, steward, "GET", &base, b"").await;
    assert_eq!(status, "200");
    let looked = calls.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(looked, 1);

    let db = support::superuser_client_on_test_database().await;
    let attacker_key = "11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00";
    let read = format!("/organisations/{org}/designs/{design}/netbird/hosts/{id}/read");
    let edits: [(&str, &str); 4] = [
        ("confirmed", attacker_key),
        ("host", "evil.example.net"),
        ("address", "10.20.0.66"),
        ("login", "cred_01ARZ3NDEKTSV4RRFFQ69G5FAV"),
    ];
    for (column, value) in edits {
        let old: String = db
            .query_one(
                &format!("SELECT coalesce({column}::text, '') FROM netbird_hosts WHERE id = $1"),
                &[&id],
            )
            .await
            .unwrap()
            .get(0);
        db.execute(
            &format!("UPDATE netbird_hosts SET {column} = $2 WHERE id = $1"),
            &[&id, &value],
        )
        .await
        .unwrap();
        for path in [read.clone(), format!("{hosts}/{id}/learn")] {
            let (status, body) = post(addr, steward, &path, b"{}").await;
            assert_ne!(
                status,
                "200",
                "{column}: {path}: {}",
                String::from_utf8_lossy(&body)
            );
        }
        let (status, _) = call(addr, steward, "GET", &base, b"").await;
        assert_ne!(status, "200", "{column} listed");
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            looked,
            "{column}: something was sent"
        );
        db.execute(
            &format!("UPDATE netbird_hosts SET {column} = nullif($2, '') WHERE id = $1"),
            &[&id, &old],
        )
        .await
        .unwrap();
    }
    // Un-removing a removed host does not verify either.
    let (status, _) = post(addr, steward, &format!("{hosts}/{id}/remove"), b"{}").await;
    assert_eq!(status, "200");
    db.execute(
        "UPDATE netbird_hosts SET removed_at = NULL, removed_by = NULL WHERE id = $1",
        &[&id],
    )
    .await
    .unwrap();
    let (status, _) = post(addr, steward, &read, b"{}").await;
    assert_ne!(status, "200");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), looked);
    // Host, address, trust, login and keys are on the history.
    let seen: i64 = db
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE organisation_id = $1 AND entry_type = 'device_read_source_set'",
            &[&org.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    assert!(seen >= 4, "{seen}");
}

/// A reader that answers ping, a monitoring first contact (one certificate), and a status read.
/// It refuses a request that carries a login when no certificate is pinned.
struct Monitoring(Arc<std::sync::atomic::AtomicUsize>);

impl fathom_server::device_read::Transport for Monitoring {
    fn call(&self, request: fathom_canon::Json) -> fathom_server::device_read::ReaderFuture<'_> {
        Box::pin(async move {
            use fathom_canon::Json;
            let Json::Obj(m) = &request else {
                return Err("not an object".to_string());
            };
            let op = match m.get("op") {
                Some(Json::Str(o)) => o.clone(),
                _ => String::new(),
            };
            let body = match op.as_str() {
                "ping" => "{\"ok\":true,\"protocol\":1}".to_string(),
                "monitor_read" => {
                    self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(Json::Obj(job)) = m.get("job") else {
                        return Err("no job".to_string());
                    };
                    let learning =
                        matches!(job.get("confirmed"), Some(Json::Arr(a)) if a.is_empty());
                    if learning && m.contains_key("login") {
                        return Err("a first contact must carry no login".to_string());
                    }
                    if learning {
                        format!(
                            "{{\"certificate\":\"{NB_CERT}\",\"ok\":true,\"outcome\":\"learned\",\"protocol\":1}}"
                        )
                    } else {
                        format!(
                            "{{\"certificate\":\"{NB_CERT}\",\"incomplete\":false,\"ok\":true,\"outcome\":\"read\",\"protocol\":1,\"reading\":{{\"targets\":[{{\"health\":\"down\",\"host\":\"10.20.0.5\",\"instance\":\"10.20.0.5:9100\",\"job\":\"node\"}}]}}}}"
                        )
                    }
                }
                _ => return Err("this stand-in answers ping and monitoring only".to_string()),
            };
            let mut b = body.into_bytes();
            b.push(b'\n');
            Ok(fathom_canon::Json::parse_canonical(&b).expect("canonical JSON"))
        })
    }
}

#[tokio::test]
async fn monitoring_sources_are_a_stewards_only_a_shown_certificate_is_pinned_and_a_tampered_row_fails_closed(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let folder_steward = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "folder-steward",
        scope,
        Capability::Steward,
    )
    .await;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let addr = serve(
        app_with_reader(
            &pool,
            Arc::clone(&ring),
            Vec::new(),
            Some(Arc::new(Monitoring(Arc::clone(&calls)))),
        )
        .await,
    )
    .await;
    let org = estate.organisation;
    let steward = &estate.steward;
    let (status, _) = post(
        addr,
        steward,
        &format!("/organisations/{org}/device-read"),
        br#"{"on":true,"ranges":[{"cidr":"10.20.0.0/16"}]}"#,
    )
    .await;
    assert_eq!(status, "200");
    let base = format!("/organisations/{org}/monitor");
    let sources = format!("{base}/sources");
    let one = br#"{"address":"10.20.0.9","name":"Lab","system":"prometheus"}"#;
    let count = || org_entries_of(org, "device_read_source_set");

    // Only the organisation's Steward lists, sees or sets anything.
    for who in [&drawer, &folder_steward] {
        let (status, _) = post(addr, who, &sources, one).await;
        assert_eq!(status, "403");
        let (status, _) = call(addr, who, "GET", &base, b"").await;
        assert_eq!(status, "403");
    }
    // An address outside every listed range, a name, plain http and a login nobody holds are refused.
    for bad in [
        r#"{"address":"192.168.9.5","name":"Lab","system":"prometheus"}"#,
        r#"{"address":"prom.lab","name":"Lab","system":"prometheus"}"#,
        r#"{"address":"10.20.0.9","name":"Lab","system":"prometheus","scheme":"http"}"#,
        r#"{"address":"10.20.0.9","name":"Lab","system":"prometheus","auth":"bearer","login":"cred_01ARZ3NDEKTSV4RRFFQ69G5FAV"}"#,
    ] {
        let (status, _) = post(addr, steward, &sources, bad.as_bytes()).await;
        assert_ne!(status, "200", "{bad}");
    }
    assert_eq!(count().await, 0);

    let (status, body) = post(addr, steward, &sources, one).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let added = String::from_utf8_lossy(&body).to_string();
    let id = added
        .split("\"id\":\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .expect("id")
        .to_string();
    assert!(
        added.contains("\"port\":9090") && added.contains("\"confirmed\":\"\""),
        "{added}"
    );
    assert_eq!(count().await, 1);

    // Nothing to pin before a first contact; a status read sends nothing before a pin.
    let confirm = format!("{sources}/{id}/confirm");
    let (status, body) = post(addr, steward, &confirm, br#"{"key":"0000000000000000"}"#).await;
    assert_ne!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("run Look first"));
    let status_path = format!("/organisations/{org}/designs/{design}/monitor");
    let (status, body) = call(addr, steward, "GET", &status_path, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body).to_string();
    assert!(text.contains("has not pinned"), "{text}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);

    // First contact shows the certificate and sends no login.
    let (status, body) = post(addr, steward, &format!("{sources}/{id}/learn"), b"{}").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains(NB_CERT));
    for bad in [r#"{"key":"1111111111111111"}"#, r#"{"key":"c9c03dc7edee"}"#] {
        let (status, _) = post(addr, steward, &confirm, bad.as_bytes()).await;
        assert_ne!(status, "200", "{bad}");
    }
    for who in [&drawer, &folder_steward] {
        let (status, _) = post(addr, who, &confirm, br#"{"key":"2233445566778899"}"#).await;
        assert_eq!(status, "403");
    }
    let (status, body) = post(
        addr,
        steward,
        &confirm,
        br#"{"key":"22:33:44:55:66:77:88:99"}"#,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains(NB_CERT));

    // With no job counted nothing is shown, and a job list is a Steward's.
    let (_, body) = call(addr, steward, "GET", &status_path, b"").await;
    assert!(String::from_utf8_lossy(&body).contains("no jobs are counted"));
    let jobs = format!("{sources}/{id}/jobs");
    for bad in [r#"{"jobs":["a\nb"]}"#, r#"{"jobs":[1]}"#] {
        let (status, _) = post(addr, steward, &jobs, bad.as_bytes()).await;
        assert_ne!(status, "200", "{bad}");
    }
    let (status, _) = post(addr, &drawer, &jobs, br#"{"jobs":["node"]}"#).await;
    assert_eq!(status, "403");
    let (status, _) = post(addr, steward, &jobs, br#"{"jobs":["node"]}"#).await;
    assert_eq!(status, "200");
    let before = calls.load(std::sync::atomic::Ordering::SeqCst);

    // The reader answers a target at 10.20.0.5, but this design has no such device: nothing of
    // it is shown, held or served to anyone who can read this design (another folder's targets
    // never reach a person who is not shown that device).
    let (_, body) = call(addr, steward, "GET", &status_path, b"").await;
    let text = String::from_utf8_lossy(&body).to_string();
    assert!(text.contains("\"outcome\":\"read\""), "{text}");
    assert!(
        !text.contains("10.20.0.5") && !text.contains("\"health\""),
        "{text}"
    );
    let asked = calls.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(asked, before + 1);
    let (_, again) = call(addr, steward, "GET", &status_path, b"").await;
    assert!(!String::from_utf8_lossy(&again).contains("10.20.0.5"));
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        asked,
        "held, not asked again"
    );
    // A reader of the design with reading switched off is served nothing, held or not.
    let (status, _) = post(
        addr,
        steward,
        &format!("/organisations/{org}/device-read"),
        br#"{"on":false,"ranges":[{"cidr":"10.20.0.0/16"}]}"#,
    )
    .await;
    assert_eq!(status, "200");
    let (_, off) = call(addr, &drawer, "GET", &status_path, b"").await;
    assert!(
        String::from_utf8_lossy(&off).contains("reading is off"),
        "{}",
        String::from_utf8_lossy(&off)
    );
    let (status, _) = post(
        addr,
        steward,
        &format!("/organisations/{org}/device-read"),
        br#"{"on":true,"ranges":[{"cidr":"10.20.0.0/16"}]}"#,
    )
    .await;
    assert_eq!(status, "200");

    // A row edited in the database fails closed: nothing is sent to it, whatever it became.
    let db = support::superuser_client_on_test_database().await;
    let after = calls.load(std::sync::atomic::Ordering::SeqCst);
    let evil_cert = "11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00";
    let edits: [(&str, &str); 4] = [
        ("confirmed", evil_cert),
        ("address", "10.20.0.66"),
        ("jobs", "everything"),
        ("login", "cred_01ARZ3NDEKTSV4RRFFQ69G5FAV"),
    ];
    for (column, value) in edits {
        let old: String = db
            .query_one(
                &format!("SELECT coalesce({column}::text, '') FROM monitor_sources WHERE id = $1"),
                &[&id],
            )
            .await
            .unwrap()
            .get(0);
        // `auth` stays none, so a login may not be set beside it: that edit is refused by the table.
        let set = db
            .execute(
                &format!("UPDATE monitor_sources SET {column} = $2 WHERE id = $1"),
                &[&id, &value],
            )
            .await;
        if set.is_err() {
            continue;
        }
        let (status, body) = post(addr, steward, &format!("{sources}/{id}/learn"), b"{}").await;
        assert_ne!(
            status,
            "200",
            "{column}: {}",
            String::from_utf8_lossy(&body)
        );
        let (status, _) = call(addr, steward, "GET", &base, b"").await;
        assert_ne!(status, "200", "{column} listed");
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            after,
            "{column}"
        );
        db.execute(
            &format!("UPDATE monitor_sources SET {column} = nullif($2, '') WHERE id = $1"),
            &[&id, &old],
        )
        .await
        .ok();
        let _ = db
            .execute(
                &format!("UPDATE monitor_sources SET {column} = $2 WHERE id = $1"),
                &[&id, &old],
            )
            .await;
    }
    // Un-removing a removed source does not verify either.
    let (status, _) = post(addr, steward, &format!("{sources}/{id}/remove"), b"{}").await;
    assert_eq!(status, "200");
    db.execute(
        "UPDATE monitor_sources SET removed_at = NULL, removed_by = NULL WHERE id = $1",
        &[&id],
    )
    .await
    .unwrap();
    let (status, _) = post(addr, steward, &format!("{sources}/{id}/learn"), b"{}").await;
    assert_ne!(status, "200");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), after);
}

// ---------------------------------------------------------------------------
// View links (#50, migration 0091)
// ---------------------------------------------------------------------------

/// A design with a hostname (layout), a domain name (addresses), a note (notes) and a cable
/// label that reads as a credential, as a real device takes one.
fn d50_view_payload(seed: u128, hostname: &str) -> Vec<u8> {
    use fathom_ir::generated::ir_types::{CableField, DeviceField};
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(1_765_000_000_000),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "view link fixture")
        .expect("open batch");
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov.clone())
        .expect("device");
    g.set_field(
        device.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier(hostname.into()),
        prov.clone(),
    )
    .expect("hostname");
    g.set_field(
        device.into(),
        DeviceField::DomainName.key(),
        scalar::Fqdn("lab.example.org".into()),
        prov.clone(),
    )
    .expect("domain");
    let note = g
        .insert_node(NodeKind::Note, Ulid(seed * 10 + 4), prov.clone())
        .expect("note");
    g.set_field(
        note.into(),
        NoteField::Text.key(),
        scalar::Text("Behind the blanking plate in B3".into()),
        prov.clone(),
    )
    .expect("note text");
    let cable = g
        .insert_node(NodeKind::Cable, Ulid(seed * 10 + 5), prov.clone())
        .expect("cable");
    g.set_field(
        cable.into(),
        CableField::Label.key(),
        scalar::Text("snmp-server community s3cr3tR0 RO".into()),
        prov,
    )
    .expect("label");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("writes")
}

fn d50_open_body(token: &str) -> Vec<u8> {
    canon(vec![("token", jstr(token))])
}

async fn d50_open(addr: SocketAddr, token: &str) -> (String, Vec<u8>) {
    post_bytes(addr, "/view-links/open", &d50_open_body(token), &[]).await
}

async fn d50_opened_entries(organisation: OrganisationId) -> i64 {
    support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE organisation_id = $1 \
             AND entry_type = 'view_link_opened'",
            &[&organisation.to_string()],
        )
        .await
        .expect("count")
        .get(0)
}

#[tokio::test]
async fn a_view_link_shows_its_snapshot_at_its_ticks_to_someone_with_no_account_until_it_is_ended()
{
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (estate, others) = bootstrap_stewards(&pool, &ring, 2).await;
    let second = &others[0];
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer =
        a_member_with_scope(&pool, &ring, &estate, "drawer", scope, Capability::Draw).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let org = estate.organisation;

    let versions = format!("/organisations/{org}/designs/{design}/versions?base=0");
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &versions,
        &save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &d50_view_payload(501, "core-sw1"),
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let links = format!("/organisations/{org}/designs/{design}/view-links");
    let settings = format!("/organisations/{org}/view-links/settings");
    let make = |days: i64, addresses: bool, notes: bool| {
        canon(vec![
            ("addresses", fathom_canon::Json::Bool(addresses)),
            ("days", fathom_canon::Json::Int(days)),
            ("notes", fathom_canon::Json::Bool(notes)),
        ])
    };

    // Off until a Steward of the whole organisation allows them.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &links,
        &make(7, false, false),
    )
    .await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("view links are off"));
    let allow = |on: bool| canon(vec![("allowed", fathom_canon::Json::Bool(on))]);
    let (status, _) = call(addr, &drawer, "POST", &settings, &allow(true)).await;
    assert_eq!(status, "403", "a drawer cannot allow view links");
    let (status, body) = call(addr, &estate.steward, "POST", &settings, &allow(true)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (status, body) = call(addr, &drawer, "GET", &settings, b"").await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("\"allowed\":true"));

    // Only a Steward of the design's folder makes one, for 1 to 30 days.
    let (status, _) = call(addr, &drawer, "POST", &links, &make(7, false, false)).await;
    assert_eq!(status, "403", "a drawer cannot make a view link");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &links,
        &make(31, false, false),
    )
    .await;
    assert_eq!(status, "400", "31 days is past the ceiling");

    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &links,
        &make(7, false, false),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let made = parsed(&body);
    let layout_token = text_of(&made, "token");
    assert!(layout_token.starts_with("vl_") && layout_token.len() == 67);
    assert_eq!(text_of(&made, "path"), format!("/view#{layout_token}"));
    let fathom_canon::Json::Obj(layout_link) = made["link"].clone() else {
        panic!("link")
    };
    let layout_id = text_of(&layout_link, "id");
    assert_eq!(
        int_of(&layout_link, "expiresAt") - int_of(&layout_link, "madeAt"),
        7 * 86_400
    );
    // The token is stored only as its hash.
    let stored: Vec<u8> = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT token_hash FROM view_links WHERE id = $1",
            &[&layout_id],
        )
        .await
        .expect("row")
        .get(0);
    assert_eq!(stored.len(), 32);
    assert!(!hex(&stored).contains(&layout_token[3..]));
    // The snapshot is sealed: the hostname is nowhere in the row, as text or as hex.
    let row_text: String = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT t::text FROM view_links t WHERE id = $1",
            &[&layout_id],
        )
        .await
        .expect("row")
        .get(0);
    assert!(!row_text.contains("core-sw1") && !row_text.contains(&hex("core-sw1")));

    // Opened with no account: layout only, and nothing that names who made what.
    let (status, body) = d50_open(addr, &layout_token).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body).into_owned();
    assert!(text.contains("core-sw1"), "{text}");
    for kept in [
        "lab.example.org",
        "blanking plate",
        "s3cr3tR0",
        &estate.steward.account.to_string(),
        &drawer.account.to_string(),
        &Ulid(5013).to_string(),
    ] {
        assert!(!text.contains(kept), "{kept} must not leave: {text}");
    }
    let opened = parsed(&body);
    assert_eq!(
        int_of(&opened, "withheld"),
        0,
        "a cable's label is not in a layout-only link at all"
    );
    let fathom_canon::Json::Str(plain) = &opened["design"] else {
        panic!("design")
    };
    fathom_workspace::read_plain(plain.as_bytes()).expect("the snapshot is a design");

    // A later save does not reach a link already made.
    let versions = format!("/organisations/{org}/designs/{design}/versions?base=1");
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &versions,
        &save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &d50_view_payload(502, "core-sw2"),
        ),
    )
    .await;
    assert_eq!(status, "200");
    let (status, body) = d50_open(addr, &layout_token).await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("core-sw1") && !text.contains("core-sw2"),
        "{text}"
    );

    // Ticks open addresses and notes, never the credential.
    let (status, body) = call(addr, second, "POST", &links, &make(30, true, true)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let full_token = text_of(&parsed(&body), "token");
    let (status, body) = d50_open(addr, &full_token).await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    for shown in ["core-sw2", "lab.example.org", "blanking plate"] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    assert!(!text.contains("s3cr3tR0"), "{text}");
    assert_eq!(
        int_of(&parsed(&body), "withheld"),
        1,
        "ticked, the credential-looking label is withheld and counted"
    );

    // The list: both links, the opens counted, every open on the sealed history.
    let (status, body) = call(addr, &estate.steward, "GET", &links, b"").await;
    assert_eq!(status, "200");
    let listed = parsed(&body);
    let fathom_canon::Json::Arr(rows) = &listed["links"] else {
        panic!("links")
    };
    assert_eq!(rows.len(), 2);
    let text = String::from_utf8_lossy(&body);
    assert!(!text.contains(&layout_token) && !text.contains(&full_token));
    assert_eq!(d50_opened_entries(org).await, 3);
    let (status, _) = call(addr, &drawer, "GET", &links, b"").await;
    assert_eq!(status, "403", "a drawer does not see the links");
    let (status, _) = call(
        addr,
        &drawer,
        "GET",
        &format!("/organisations/{org}/view-links"),
        b"",
    )
    .await;
    assert_eq!(status, "403");

    // Ended: gone, and an end is only a Steward's or the maker's.
    let end = format!("/organisations/{org}/view-links/{layout_id}/end");
    let (status, _) = call(addr, &drawer, "POST", &end, b"").await;
    assert_eq!(status, "403");
    let (status, _) = call(addr, &estate.steward, "POST", &end, b"").await;
    assert_eq!(status, "200");
    let (status, body) = d50_open(addr, &layout_token).await;
    assert_eq!(status, "410", "{}", String::from_utf8_lossy(&body));

    // Disabling its maker ends a link, and enabling them again brings it back no more.
    let sessions = store(&pool, Arc::clone(&ring)).await;
    sessions
        .set_account_disabled(&second.account.to_string(), true)
        .await
        .expect("disable");
    let (status, _) = d50_open(addr, &full_token).await;
    assert_eq!(status, "410", "a disabled maker's link stops");
    sessions
        .set_account_disabled(&second.account.to_string(), false)
        .await
        .expect("enable");
    let (status, _) = d50_open(addr, &full_token).await;
    assert_eq!(status, "410", "enabling the maker again revives none");
    let ended_by: Option<String> = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT ended_by FROM view_links WHERE made_by = $1 AND notes",
            &[&second.account.to_string()],
        )
        .await
        .expect("row")
        .get(0);
    assert_eq!(ended_by, Some(second.account.to_string()));

    // A maker who is no longer a Steward of the design's folder: their link stops at once.
    // (Here they give up their own steward grant, which takes effect now.)
    let (status, body) = call(addr, second, "POST", &links, &make(7, false, false)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let seconds_token = text_of(&parsed(&body), "token");
    let (status, _) = d50_open(addr, &seconds_token).await;
    assert_eq!(status, "200");
    let grant: String = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT id FROM scope_grants WHERE subject_id = $1 AND capability = 'steward'",
            &[&second.account.to_string()],
        )
        .await
        .expect("second's grant")
        .get(0);
    revoke_as(&pool, &ring, &estate, second, &grant).await;
    let (status, body) = d50_open(addr, &seconds_token).await;
    assert_eq!(status, "410", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("can no longer share this design"));

    // Off stops every link; on again revives none.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &links,
        &make(7, false, false),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let last_token = text_of(&parsed(&body), "token");
    let (status, _) = d50_open(addr, &last_token).await;
    assert_eq!(status, "200");
    let (status, _) = call(addr, &estate.steward, "POST", &settings, &allow(false)).await;
    assert_eq!(status, "200");
    let (status, _) = d50_open(addr, &last_token).await;
    assert_eq!(status, "410");
    let (status, _) = call(addr, &estate.steward, "POST", &settings, &allow(true)).await;
    assert_eq!(status, "200");
    let (status, _) = d50_open(addr, &last_token).await;
    assert_eq!(status, "410", "turning links on again revives none");
    // And the switch's generation only climbs, whoever writes it.
    let lowered = support::superuser_client_on_test_database()
        .await
        .execute(
            "UPDATE view_link_settings SET generation = 1 WHERE organisation_id = $1",
            &[&org.to_string()],
        )
        .await;
    assert!(lowered.is_err(), "a generation never falls");

    // Anything not a live token's shape reads as no link at all.
    for bad in [
        format!("vl_{}", "0".repeat(64)),
        "vl_".to_string(),
        "inv_00".to_string(),
    ] {
        let (status, _) = d50_open(addr, &bad).await;
        assert_eq!(status, "404", "{bad}");
    }
    let (status, _) = post_bytes(addr, "/view-links/open", b"{}", &[]).await;
    assert_eq!(status, "404");
    assert_eq!(
        d50_opened_entries(org).await,
        5,
        "only real opens are filed"
    );
}

/// A link opens at most `OPENS_PER_HOUR` times an hour, so a stranger cannot grow the sealed
/// history at their own pace; the refusal says when to come back.
#[tokio::test]
async fn a_view_link_takes_sixty_opens_an_hour_and_then_says_when_to_come_back() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let org = estate.organisation;
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/designs/{design}/versions?base=0"),
        &save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &d50_view_payload(503, "edge-1"),
        ),
    )
    .await;
    assert_eq!(status, "200");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/view-links/settings"),
        &canon(vec![("allowed", fathom_canon::Json::Bool(true))]),
    )
    .await;
    assert_eq!(status, "200");
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/designs/{design}/view-links"),
        &canon(vec![("days", fathom_canon::Json::Int(1))]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let token = text_of(&parsed(&body), "token");
    for n in 0..fathom_server::view_links::OPENS_PER_HOUR {
        let (status, _) = d50_open(addr, &token).await;
        assert_eq!(status, "200", "open {n}");
    }
    let (status, head, _) = raw_request_full(
        addr,
        "POST",
        "/view-links/open",
        &[],
        &d50_open_body(&token),
    )
    .await;
    assert_eq!(status, "429");
    assert!(head.to_ascii_lowercase().contains("retry-after:"), "{head}");
}

/// One address may open at most `VIEW_LINK_OPENS_MAX_PER_SOURCE` view links a window, whatever
/// tokens it tries; a token not shaped like one is refused before the database and costs
/// nothing.
#[tokio::test]
async fn one_address_guessing_view_link_tokens_runs_out_of_budget() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let source = unique("guesser");
    let open = |token: String| {
        let headers = [(TEST_SOURCE_HEADER, source.clone())];
        async move {
            raw_request_full(
                addr,
                "POST",
                "/view-links/open",
                &headers,
                &d50_open_body(&token),
            )
            .await
        }
    };
    for n in 0..2_000 {
        let (status, _, _) = open(format!("vl_{n}")).await;
        assert_eq!(status, "404", "a malformed token, {n}");
    }
    for n in 0..fathom_server::sessions::VIEW_LINK_OPENS_MAX_PER_SOURCE {
        let (status, _, _) = open(format!("vl_{:064x}", n + 1)).await;
        assert_eq!(status, "404", "guess {n}");
    }
    let (status, head, _) = open(format!("vl_{}", "f".repeat(64))).await;
    assert_eq!(status, "429");
    assert!(head.to_ascii_lowercase().contains("retry-after:"), "{head}");
}

/// Sign-off d49, director's check finding 2: every way a design is written reaches the
/// organisation's log server, because the spool is filled where every design chain entry is
/// written, not route by route. A whole-version save and a rename, neither of which goes through
/// the change path, are both queued.
#[tokio::test]
async fn a_whole_version_save_and_a_rename_are_both_queued_for_the_log_server() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let su = support::superuser_client_on_test_database().await;
    su.execute(
        "INSERT INTO organisation_log_shipping (organisation_id, shipping_on, transport, host, \
             port, path, level, pin_sha256, set_by) \
         VALUES ($1, true, 'syslog_tls', 'logs.example.org', 6514, '', 'names', $2, $3)",
        &[
            &estate.organisation.to_string(),
            &vec![7u8; 32],
            &estate.steward.account.to_string(),
        ],
    )
    .await
    .expect("shipping on");
    let spooled = || async {
        su.query_one(
            "SELECT count(*) FROM log_ship_spool WHERE organisation_id = $1",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("spool")
        .get::<_, i64>(0)
    };
    let before = spooled().await;

    let save = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let body = save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_plain_face_payload(1));
    let (status, said) = call(addr, &estate.steward, "POST", &save, &body).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&said));
    assert_eq!(
        spooled().await,
        before + 1,
        "the whole-version save is queued"
    );

    let rename = format!(
        "/organisations/{}/designs/{}/name",
        estate.organisation, design
    );
    let (status, said) = call(addr, &estate.steward, "POST", &rename, b"Core, 4th floor").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&said));
    assert_eq!(spooled().await, before + 2, "and so is the rename");
}

// ---------------------------------------------------------------------------
// The engine version each design reads with (ADR-0044 Rule 4, migration 0172)
// ---------------------------------------------------------------------------

fn engines_path(estate: &Estate, design: impl std::fmt::Display) -> String {
    format!(
        "/organisations/{}/designs/{}/engines",
        estate.organisation, design
    )
}

fn pin_body(engine: &str, version: i64, why: &str) -> Vec<u8> {
    let mut m = std::collections::BTreeMap::new();
    m.insert("engine".to_string(), fathom_canon::Json::Str(engine.into()));
    m.insert("version".to_string(), fathom_canon::Json::Int(version));
    m.insert("why".to_string(), fathom_canon::Json::Str(why.into()));
    fathom_canon::Json::Obj(m).to_canonical_bytes()
}

fn juniper_of(page: &Obj) -> Obj {
    let fathom_canon::Json::Arr(list) = &page["engines"] else {
        panic!("no engines: {page:?}")
    };
    list.iter()
        .find_map(|e| match e {
            fathom_canon::Json::Obj(m) if text_of(m, "engine") == "juniper" => Some(m.clone()),
            _ => None,
        })
        .expect("juniper is served")
}

/// A paste pins the version it read with, once; only a Steward chooses another; a version that
/// is not kept is refused; another organisation sees none of it; every change is on the chain.
#[tokio::test]
async fn a_design_keeps_the_engine_version_its_first_paste_read_with() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let ctx = {
        let root = repo_root();
        let tree = fathom_schema::SchemaTree::load(&root.join("schema")).expect("schema");
        Arc::new(
            fathom_server::engines::EngineContext::load(&root, &tree)
                .expect("the image's engines build")
                .0,
        )
    };
    {
        let client = pool.get().await.unwrap();
        let deployment = chains::deployment_id(&**client).await.unwrap();
        drop(client);
        fathom_server::engines::seed_on_start(&pool, &ring, &deployment, &ctx)
            .await
            .expect("the image's engines are installed");
    }
    let (estate, seconds) = bootstrap_stewards(&pool, &ring, 2).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    let folder_steward =
        a_seconded_scope_steward(&pool, &ring, &estate, &seconds[0], "fay", scope).await;
    let drawer = a_member_with(&pool, &ring, &estate, "dee", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "rae", Some(Capability::Read)).await;
    let other = bootstrap(&pool, &ring).await;
    let addr =
        serve(app_with_engines(&pool, Arc::clone(&ring), Vec::new(), Some(Arc::clone(&ctx))).await)
            .await;
    let path = engines_path(&estate, design);
    let pin = format!("{path}/pin");

    // Unpinned: served the version in use.
    let (status, body) = call(addr, &drawer, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let page = parsed(&body);
    let j = juniper_of(&page);
    let v = int_of(&j, "version");
    assert_eq!(int_of(&j, "newest"), v);
    assert_eq!(j["pinned"], fathom_canon::Json::Null);
    assert_eq!(page["steward"], fathom_canon::Json::Bool(false));

    // Reading needs draw; a version the design is not served is stale.
    let (status, _) = call(addr, &reader, "POST", &pin, &pin_body("juniper", v, "read")).await;
    assert_eq!(status, "403");
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &pin,
        &pin_body("juniper", v + 1, "read"),
    )
    .await;
    assert_eq!(status, "409");

    // The first paste pins; the second changes nothing.
    let (status, body) = call(addr, &drawer, "POST", &pin, &pin_body("juniper", v, "read")).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let done = parsed(&body);
    assert_eq!(text_of(&done, "why"), "read");
    assert_eq!(done["from"], fathom_canon::Json::Null);
    let (_, body) = call(addr, &drawer, "POST", &pin, &pin_body("juniper", v, "read")).await;
    assert_eq!(parsed(&body)["why"], fathom_canon::Json::Null);
    let (_, body) = call(addr, &reader, "GET", &path, b"").await;
    let j = juniper_of(&parsed(&body));
    assert_eq!(int_of(&j, "pinned"), v);
    assert_eq!(text_of(&j, "pinned_by"), "dee");

    // Choosing is a Steward's; a version never installed is refused, and says why.
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &pin,
        &pin_body("juniper", v, "choose"),
    )
    .await;
    assert_eq!(status, "403");
    assert!(String::from_utf8_lossy(&body).contains("only a Steward"));
    // A Steward of the folder alone is not a Steward of the organisation.
    let (status, body) = call(
        addr,
        &folder_steward,
        "POST",
        &pin,
        &pin_body("juniper", v, "choose"),
    )
    .await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("only a Steward"));
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &pin,
        &pin_body("juniper", 9999, "choose"),
    )
    .await;
    assert_eq!(status, "422", "{}", String::from_utf8_lossy(&body));
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &pin,
        &pin_body("juniper", v, "choose"),
    )
    .await;
    assert_eq!(status, "200");
    assert_eq!(parsed(&body)["why"], fathom_canon::Json::Null);
    let (_, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    let page = parsed(&body);
    assert_eq!(page["steward"], fathom_canon::Json::Bool(true));
    // The cheap check a tab makes before each paste names the same stamp.
    let (status, body) = call(addr, &drawer, "GET", &format!("{path}/stamp"), b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let stamp = text_of(&page, "stamp");
    assert!(!stamp.is_empty());
    assert_eq!(text_of(&parsed(&body), "stamp"), stamp);

    // Another organisation reaches none of it.
    for (method, body) in [
        ("GET", Vec::new()),
        ("POST", pin_body("juniper", v, "read")),
    ] {
        let p = if method == "GET" {
            path.clone()
        } else {
            pin.clone()
        };
        let (status, _) = call(addr, &other.steward, method, &p, &body).await;
        assert_ne!(status, "200", "{method} {p}");
        let theirs = if method == "GET" {
            engines_path(&other, design)
        } else {
            format!("{}/pin", engines_path(&other, design))
        };
        let (status, _) = call(addr, &other.steward, method, &theirs, &body).await;
        assert_ne!(status, "200", "{method} {theirs}");
    }
    let (status, _) = call(addr, &other.steward, "GET", &format!("{path}/stamp"), b"").await;
    assert_ne!(status, "200", "stamp of another organisation's design");
    let mut conn = pool.get().await.unwrap();
    let tx = conn.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('app.tenant_id', $1, true)",
        &[&other.organisation.to_string()],
    )
    .await
    .unwrap();
    let seen: i64 = tx
        .query_one("SELECT count(*) FROM design_engine_pins", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(seen, 0);
    drop(tx);
    // The operator plane counts it (Admin › Engines shows counts only).
    let tx = conn.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('app.operator_custody', 'yes', true)",
        &[],
    )
    .await
    .unwrap();
    let counted: i64 = tx
        .query_one(
            "SELECT count(*) FROM design_engine_pins WHERE design_id = $1",
            &[&design.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(counted, 1);
    drop(tx);

    // The pin is on the organisation's chain, once.
    let su = support::superuser_client_on_test_database().await;
    let entries: i64 = su
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE chain_kind = 'org' \
             AND entry_type = 'design_engine_pinned' AND organisation_id = $1",
            &[&estate.organisation.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(entries, 1);
}

// ---------------------------------------------------------------------------
// The estate overview and connection points (ADR-0095)
// ---------------------------------------------------------------------------

/// A design whose one port is a customer handoff on a link to `far_port` in `far_design`, named
/// "Acme Bakery" by this design.
fn a_payload_with_a_handoff(seed: u128, far_design: &str, far_port: &str) -> Vec<u8> {
    use fathom_ir::generated::ir_types::{
        DeviceField, ExternalPeerField, PhysicalPortConnectionPoint, PhysicalPortField,
    };
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "handoff fixture")
        .expect("open batch");
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov.clone())
        .expect("device");
    g.set_field(
        device.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier("olt-2".into()),
        prov.clone(),
    )
    .expect("hostname");
    let chassis = g
        .insert_node(NodeKind::Chassis, Ulid(seed * 10 + 4), prov.clone())
        .expect("chassis");
    g.insert_edge(
        EdgeKind::HasChassis,
        Ulid(seed * 10 + 5),
        device,
        chassis,
        prov.clone(),
    )
    .expect("has chassis");
    let port = g
        .insert_node(NodeKind::PhysicalPort, Ulid(seed * 10 + 6), prov.clone())
        .expect("port");
    for (key, value) in [
        (PhysicalPortField::Label.key(), "PON 1/4"),
        (PhysicalPortField::Circuit.key(), "CUST-0193"),
    ] {
        g.set_field(port.into(), key, scalar::Text(value.into()), prov.clone())
            .expect("port text");
    }
    g.set_field(
        port.into(),
        PhysicalPortField::ConnectionPoint.key(),
        PhysicalPortConnectionPoint::CustomerHandoff,
        prov.clone(),
    )
    .expect("mark");
    g.insert_edge(
        EdgeKind::HasPort,
        Ulid(seed * 10 + 7),
        chassis,
        port,
        prov.clone(),
    )
    .expect("has port");
    let peer = g
        .insert_node(NodeKind::ExternalPeer, Ulid(seed * 10 + 8), prov.clone())
        .expect("peer");
    g.set_field(
        peer.into(),
        ExternalPeerField::Label.key(),
        scalar::Text("Acme Bakery".into()),
        prov.clone(),
    )
    .expect("label");
    for (key, value) in [
        (ExternalPeerField::FarDesign.key(), far_design),
        (ExternalPeerField::FarElement.key(), far_port),
    ] {
        g.set_field(
            peer.into(),
            key,
            scalar::Identifier(value.into()),
            prov.clone(),
        )
        .expect("far");
    }
    let cable = g
        .insert_node(NodeKind::Cable, Ulid(seed * 10 + 9), prov.clone())
        .expect("cable");
    g.insert_edge(
        EdgeKind::Terminates,
        Ulid(seed * 100 + 1),
        cable,
        port,
        prov.clone(),
    )
    .expect("end a");
    g.insert_edge(
        EdgeKind::Terminates,
        Ulid(seed * 100 + 2),
        cable,
        peer,
        prov,
    )
    .expect("end b");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// **The connection points list never shows more than a person may read** (ADR-0095 decision
/// 11). A reader of the near design sees the point and the name the near design gives the far
/// end, and nothing from the far design; a reader of both sees the far device and port; a member
/// with no grant sees nothing. The circuit is sealed, not stored in the clear.
#[tokio::test]
async fn the_connection_points_list_shows_only_what_each_person_may_read() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (near_scope, near) = a_scope_and_design(&pool, &estate).await;
    let (_far_scope, far) = a_scope_and_design(&pool, &estate).await;
    let reader = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "near-reader",
        near_scope,
        Capability::Read,
    )
    .await;
    let outsider = a_member_with(&pool, &ring, &estate, "outsider", None).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let far_host = unique("cust-ont");
    let (far_payload, far_port) = a_payload_with_a_named_device(71, &far_host, "ONT0193");
    let near_payload = a_payload_with_a_handoff(72, &far.to_string(), &far_port);
    for (design, payload) in [(far, &far_payload), (near, &near_payload)] {
        let path = format!(
            "/organisations/{}/designs/{}/versions?base=0",
            estate.organisation, design
        );
        let (status, body) = call(
            addr,
            &estate.steward,
            "POST",
            &path,
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, payload),
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    }

    let list = format!("/organisations/{}/estate/connections", estate.organisation);
    let empty = canon(Vec::new());
    let mut text = String::new();
    for _ in 0..40 {
        let (status, body) = call(addr, &estate.steward, "POST", &list, &empty).await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        text = String::from_utf8_lossy(&body).into_owned();
        if text.contains("CUST-0193") && text.contains(&far_host) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(
        text.contains("CUST-0193"),
        "the steward sees the point: {text}"
    );
    assert!(text.contains("\"meets\":\"customer_handoff\""), "{text}");
    assert!(
        text.contains(&format!("\"farDevice\":\"{far_host}\"")),
        "{text}"
    );
    assert!(text.contains("\"farPort\":\"xe-0/0/1\""), "{text}");

    let (status, body) = call(addr, &reader, "POST", &list, &empty).await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("CUST-0193") && text.contains("Acme Bakery"),
        "{text}"
    );
    assert!(
        !text.contains(&far_host) && !text.contains("farDevice") && !text.contains("farDesignName"),
        "nothing from the design the reader cannot open: {text}"
    );

    let (status, body) = call(addr, &outsider, "POST", &list, &empty).await;
    assert_eq!(status, "200");
    assert!(
        !String::from_utf8_lossy(&body).contains("CUST-0193"),
        "a member with no grant sees no point"
    );

    let su = support::superuser_client_on_test_database().await;
    let leaked: i64 = su
        .query_one(
            "SELECT count(*) FROM estate_rows WHERE position($1::bytea IN sealed) > 0",
            &[&b"CUST-0193".as_slice()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(leaked, 0, "the circuit is not stored in the clear");
}

/// **A Steward places a folder and names the hub serving a customer; nobody else may**
/// (ADR-0095 decisions 7 and 10). The spot comes back on the folder list; a customer's hub must
/// be a hub; a folder that stops being a customer stops naming one.
#[tokio::test]
async fn a_steward_places_a_folder_and_names_the_hub_serving_a_customer() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_network, building_a, building_b, _rack) = a_scope_tree(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let scopes = format!("/organisations/{}/scopes", estate.organisation);
    let overview = |scope: ScopeId| format!("{scopes}/{scope}/overview");
    let place = |scope: ScopeId| format!("{scopes}/{scope}/place");
    let at = |x: i64, y: i64| {
        canon(vec![(
            "at",
            fathom_canon::Json::Arr(vec![fathom_canon::Json::Int(x), fathom_canon::Json::Int(y)]),
        )])
    };

    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &overview(building_a),
        &at(120, 40),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    assert!(String::from_utf8_lossy(&reply).contains("\"map_at\":[120,40]"));
    let (status, reply) = call(addr, &estate.steward, "GET", &scopes, b"").await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&reply).contains("\"map_at\":[120,40]"));

    let (status, _) = call(addr, &drawer, "POST", &overview(building_a), &at(0, 0)).await;
    assert_eq!(status, "403", "a drawer may not move a folder");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &overview(building_a),
        &at(100_001, 0),
    )
    .await;
    assert_eq!(status, "400");
    // The furthest an i64 goes is refused, never a panic. Badly signed, it is refused before its body is
    // read, and the server still answers after both.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &overview(building_a),
        &at(i64::MIN, 0),
    )
    .await;
    assert_eq!(status, "400");
    let (status, _) = call_badly_signed(
        addr,
        &estate.steward,
        "POST",
        &overview(building_a),
        &at(i64::MIN, 0),
    )
    .await;
    assert_eq!(status, "401");
    let (status, _) = call(addr, &estate.steward, "GET", &scopes, b"").await;
    assert_eq!(status, "200", "the server still answers");

    let served = |hub: ScopeId| canon(vec![("servedBy", jstr(&hub.to_string()))]);
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &overview(building_a),
        &served(building_b),
    )
    .await;
    assert_eq!(status, "400", "only a customer names a hub");

    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &place(building_a),
        &place_body("", "customer"),
    )
    .await;
    assert_eq!(status, "200");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &overview(building_a),
        &served(building_b),
    )
    .await;
    assert_eq!(status, "400", "the hub must be a hub");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &place(building_b),
        &place_body("", "hub"),
    )
    .await;
    assert_eq!(status, "200");
    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &overview(building_a),
        &served(building_b),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&reply));
    assert!(String::from_utf8_lossy(&reply).contains(&format!("\"served_by\":\"{building_b}\"")));

    // Someone who may read the customer folder but not its hub is never told the hub's id.
    let reader = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "near reader",
        building_a,
        Capability::Read,
    )
    .await;
    let (status, reply) = call(addr, &reader, "GET", &scopes, b"").await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&reply);
    assert!(!text.contains(&building_b.to_string()), "{text}");
    assert!(text.contains("\"served_by\":null"), "{text}");
    let (status, reply) = call(addr, &estate.steward, "GET", &scopes, b"").await;
    assert_eq!(status, "200");
    assert!(
        String::from_utf8_lossy(&reply).contains(&format!("\"served_by\":\"{building_b}\"")),
        "a steward of both still sees it"
    );

    let (status, reply) = call(
        addr,
        &estate.steward,
        "POST",
        &place(building_a),
        &place_body("", "branch"),
    )
    .await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&reply);
    assert!(
        text.contains("\"served_by\":null"),
        "a branch names no hub: {text}"
    );
    assert!(
        text.contains("\"map_at\":[120,40]"),
        "the spot stays: {text}"
    );
}

// ---------------------------------------------------------------------------
// The organisation's drawn models (migration 0240, ADR-0101)
// ---------------------------------------------------------------------------

fn a_drawing(name: &str, labels: &[&str]) -> fathom_canon::Json {
    let ports = labels
        .iter()
        .enumerate()
        .map(|(i, l)| {
            fathom_canon::Json::Obj(
                [
                    ("connector", jstr("rj45")),
                    ("label", jstr(l)),
                    ("x_mm", fathom_canon::Json::Int(40 + 16 * i as i64)),
                    ("y_mm", fathom_canon::Json::Int(22)),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            )
        })
        .collect();
    let face = fathom_canon::Json::Obj(
        [("ports".to_string(), fathom_canon::Json::Arr(ports))]
            .into_iter()
            .collect(),
    );
    fathom_canon::Json::Obj(
        [
            ("name", jstr(name)),
            ("kind", jstr("rack")),
            ("height_u", fathom_canon::Json::Int(1)),
            (
                "faces",
                fathom_canon::Json::Obj([("front".to_string(), face)].into_iter().collect()),
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    )
}

fn model_body(drawing: fathom_canon::Json, model: Option<&str>, base: Option<i64>) -> Vec<u8> {
    let mut fields = vec![("drawing", drawing)];
    if let Some(m) = model {
        fields.push(("model", jstr(m)));
    }
    if let Some(b) = base {
        fields.push(("base", fathom_canon::Json::Int(b)));
    }
    canon(fields)
}

fn versions_of(body: &[u8]) -> Vec<Obj> {
    let m = parsed(body);
    match &m["versions"] {
        fathom_canon::Json::Arr(items) => items
            .iter()
            .map(|j| match j {
                fathom_canon::Json::Obj(o) => o.clone(),
                other => panic!("not an object: {other:?}"),
            })
            .collect(),
        other => panic!("versions: {other:?}"),
    }
}

#[tokio::test]
async fn a_drawn_model_is_versioned_sealed_and_signed_by_another_root_steward() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let viewer = a_member_with(&pool, &ring, &estate, "viewer", Some(Capability::Read)).await;
    let (scope, _design) = a_scope_and_design(&pool, &estate).await;
    let folder_steward =
        a_member_with_scope(&pool, &ring, &estate, "folder", scope, Capability::Steward).await;
    let outsider = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/drawn-models", estate.organisation);

    // A drawer saves a new model: version 1, unvouched.
    let (status, body) = call(
        addr,
        &drawer,
        "POST",
        &base,
        &model_body(
            a_drawing("DEC740-SECRETNAME", &["igc0", "igc1"]),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let made = parsed(&body);
    let id = text_of(&made, "id");
    assert_eq!(int_of(&made, "version"), 1);
    assert_eq!(made["signedBy"], fathom_canon::Json::Null);

    // A viewer reads it but cannot save; another organisation sees nothing.
    let (status, body) = call(addr, &viewer, "GET", &base, b"").await;
    assert_eq!(status, "200");
    assert_eq!(versions_of(&body).len(), 1);
    assert_eq!(parsed(&body)["steward"], fathom_canon::Json::Bool(false));
    let (status, _) = call(
        addr,
        &viewer,
        "POST",
        &base,
        &model_body(a_drawing("V", &["1"]), None, None),
    )
    .await;
    assert_eq!(status, "403");
    let theirs = format!("/organisations/{}/drawn-models", outsider.organisation);
    let (_, body) = call(addr, &outsider.steward, "GET", &theirs, b"").await;
    assert!(versions_of(&body).is_empty());

    // The next version needs the version it was drawn from; a stale base is a conflict.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &model_body(
            a_drawing("DEC740", &["igc0", "igc1", "usb"]),
            Some(&id),
            Some(1),
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert_eq!(int_of(&parsed(&body), "version"), 2);
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &base,
        &model_body(a_drawing("DEC740", &["igc0"]), Some(&id), Some(1)),
    )
    .await;
    assert_eq!(status, "409");
    let ghost = fathom_server::ids::new_ulid().to_string();
    let (status, _) = call(
        addr,
        &drawer,
        "POST",
        &base,
        &model_body(a_drawing("DEC740", &["igc0"]), Some(&ghost), Some(1)),
    )
    .await;
    assert_eq!(status, "404");

    // Nothing of the name or the ports is in the clear.
    let client = support::superuser_client_on_test_database().await;
    for row in client
        .query(
            "SELECT m::text FROM drawn_models m WHERE model_id = $1",
            &[&id],
        )
        .await
        .unwrap()
    {
        let raw: String = row.get(0);
        assert!(
            !raw.contains("SECRETNAME") && !raw.contains("igc0"),
            "{raw}"
        );
    }
    drop(client);

    // Signing: a folder Steward is refused, the person who drew a version may not sign it, and a
    // Steward at the organisation's root who did not draw it may, once.
    let sign = |v: i64| format!("{base}/{id}/versions/{v}/sign");
    let (status, _) = call(addr, &folder_steward, "POST", &sign(1), b"").await;
    assert_eq!(status, "403");
    let (status, _) = call(addr, &drawer, "POST", &sign(1), b"").await;
    assert_eq!(status, "403");
    let (status, _) = call(addr, &estate.steward, "POST", &sign(2), b"").await;
    assert_eq!(status, "400", "the Steward drew version 2");
    let (status, _) = call(addr, &estate.steward, "POST", &sign(1), b"").await;
    assert_eq!(status, "204");
    let (status, _) = call(addr, &estate.steward, "POST", &sign(1), b"").await;
    assert_eq!(status, "400", "signed once");
    let (status, _) = call(addr, &estate.steward, "POST", &sign(9), b"").await;
    assert_eq!(status, "404");

    let (_, body) = call(addr, &estate.steward, "GET", &base, b"").await;
    assert_eq!(parsed(&body)["steward"], fathom_canon::Json::Bool(true));
    let all = versions_of(&body);
    assert_eq!(all.len(), 2);
    assert_eq!(
        text_of(&all[0], "signedBy"),
        estate.steward.account.to_string()
    );
    assert_eq!(all[1]["signedBy"], fathom_canon::Json::Null);

    // Every version and signature is kept: not even a superuser rewrites or erases one.
    let su = support::superuser_client_on_test_database().await;
    let org = estate.organisation.to_string();
    for sql in [
        "UPDATE drawn_models SET nonce = nonce WHERE organisation_id = $1",
        "DELETE FROM drawn_models WHERE organisation_id = $1",
        "UPDATE drawn_model_signatures SET nonce = nonce WHERE organisation_id = $1",
        "DELETE FROM drawn_model_signatures WHERE organisation_id = $1",
    ] {
        let err = su.execute(sql, &[&org]).await.expect_err(sql);
        let message = err
            .as_db_error()
            .map(|e| e.message().to_string())
            .unwrap_or_default();
        assert!(message.contains("append-only"), "{sql}: {message}");
    }
}

#[tokio::test]
async fn a_drawn_model_with_a_bad_label_or_shape_is_refused_and_nothing_is_stored() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let base = format!("/organisations/{}/drawn-models", estate.organisation);
    for drawing in [
        a_drawing("Bad", &["a\u{202E}b"]),
        a_drawing("", &["1"]),
        a_drawing("Bad", &[""]),
    ] {
        let (status, _) = call(
            addr,
            &estate.steward,
            "POST",
            &base,
            &model_body(drawing, None, None),
        )
        .await;
        assert_eq!(status, "400");
    }
    let (_, body) = call(addr, &estate.steward, "GET", &base, b"").await;
    assert!(versions_of(&body).is_empty());
}

/// Sign a folder rule over HTTP as `steward`: propose `fields`, sign the bytes, send it back.
async fn sign_plan_rule(
    addr: SocketAddr,
    estate: &Estate,
    steward: &Person,
    mut fields: Vec<(&str, fathom_canon::Json)>,
) -> String {
    use fathom_canon::Json;
    let base = format!("/organisations/{}/plan-rules", estate.organisation);
    let key = hex(steward.key.fingerprint());
    fields.push(("key", jstr(&key)));
    let (status, proposal) = call(
        addr,
        steward,
        "POST",
        &format!("{base}/propose"),
        &canon(fields),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&proposal));
    let Ok(Json::Obj(mut m)) = Json::parse_canonical(&proposal) else {
        panic!("a proposal");
    };
    let Some(Json::Str(bytes)) = m.get("bytes").cloned() else {
        panic!("its bytes");
    };
    let bytes: Vec<u8> = (0..bytes.len() / 2)
        .map(|i| u8::from_str_radix(&bytes[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    m.insert("signature".into(), jstr(&hex(steward.key.sign(&bytes))));
    let back = Json::Obj(m).to_canonical_bytes();
    let (status, signed) = call(addr, steward, "POST", &format!("{base}/sign"), &back).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&signed));
    json_field(&signed, "rule")
}

/// **A folder's stops on the write path (ADR-0107 §2, §3).** A Steward signs a hard stop on
/// clashing work over HTTP: a save that starts a plan on the same box (by serial) as open work in
/// another design, at a time that surely overlaps, is refused, and the refusal names nothing.
/// Then a freeze in force refuses any start, and ending it lets the start through.
#[tokio::test]
async fn a_folder_stop_and_a_freeze_refuse_a_start_on_the_write_path() {
    use fathom_canon::Json;
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_, x) = a_scope_and_design(&pool, &estate).await;
    let (_, y) = a_scope_and_design(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let steward = &estate.steward;
    let (x_id, y_id) = (x.to_string(), y.to_string());
    let save = |design: String, payload: Vec<u8>, base: i64| {
        let organisation = estate.organisation;
        async move {
            let path =
                format!("/organisations/{organisation}/designs/{design}/versions?base={base}");
            let body = save_body(CURRENT_SCHEMA_WIRE_VERSION, &payload);
            call(addr, steward, "POST", &path, &body).await
        }
    };
    // Open work in X on a box with serial SNX40040, in the small hours of 6 November.
    let (px, _, _, _) = a_payload_with_linked_work(
        81,
        "core-x",
        "SNX40040",
        None,
        ("X core swap", "2026-11-06T01:00Z", "2026-11-06T03:00Z", ""),
    );
    let (status, body) = save(x_id.clone(), px, 0).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    // Wait until X's work is in the index (rebuilt a moment after the save goes quiet).
    let page = format!("/organisations/{}/work/page", estate.organisation);
    let mut indexed = false;
    let mut last = String::new();
    for _ in 0..60 {
        let (_, body) = call(addr, steward, "POST", &page, &canon(vec![])).await;
        last = String::from_utf8_lossy(&body).into_owned();
        if last.contains("X core swap") {
            indexed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(indexed, "X's work reached the index: {last}");
    let on = |required: bool| {
        vec![
            ("kind", jstr("clash_stop")),
            ("required", Json::Bool(required)),
        ]
    };
    sign_plan_rule(addr, &estate, steward, on(true)).await;

    // Y's plan on the same box, overlapping X's window.
    let y_plan = |stage: &str| {
        a_payload_with_work_at(
            82,
            "core-y",
            "SNX40040",
            None,
            (
                "Y the same box",
                "2026-11-06T02:00Z",
                "2026-11-06T04:00Z",
                "",
            ),
            stage,
        )
        .0
    };
    let (status, body) = save(y_id.clone(), y_plan("doing"), 0).await;
    let refused = String::from_utf8_lossy(&body).into_owned();
    assert_ne!(status, "200", "{refused}");
    assert!(refused.contains("clashing work"), "{refused}");
    assert!(
        !refused.contains("X core swap") && !refused.contains(&x_id),
        "the refusal names nothing: {refused}"
    );
    // Planned, it saves: a clash only stops a start.
    let (status, body) = save(y_id.clone(), y_plan("planned"), 0).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    // A member who may only draw in folder Z is not stopped by X's work: work they cannot read
    // never changes the answer, not even matched by serial alone (ADR-0107 §1.4).
    let (z_scope, z) = a_scope_and_design(&pool, &estate).await;
    let member = a_member_with(&pool, &ring, &estate, "z-drawer", None).await;
    share(addr, &estate, z_scope, &member, "draw").await;
    let z_path = format!(
        "/organisations/{}/designs/{z}/versions?base=0",
        estate.organisation
    );
    let z_doing = save_body(CURRENT_SCHEMA_WIRE_VERSION, &y_plan("doing"));
    let (status, body) = call(addr, &member, "POST", &z_path, &z_doing).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    sign_plan_rule(addr, &estate, steward, on(false)).await;
    let now = now_unix();
    let freeze = sign_plan_rule(
        addr,
        &estate,
        steward,
        vec![
            ("kind", jstr("freeze")),
            ("required", Json::Bool(true)),
            ("from", Json::Int(now - 60)),
            ("to", Json::Int(now + 3600)),
            ("zone", jstr("Europe/London")),
            ("reason", jstr("Quarter-end close")),
        ],
    )
    .await;
    let (status, body) = save(y_id.clone(), y_plan("doing"), 1).await;
    let refused = String::from_utf8_lossy(&body).into_owned();
    assert_ne!(status, "200", "{refused}");
    assert!(refused.contains("change freeze"), "{refused}");
    let rules = format!("/organisations/{}/plan-rules", estate.organisation);
    let (status, body) = call(addr, steward, "GET", &rules, b"").await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&body).contains("Quarter-end close"));
    // Creating a design with a started plan goes through the same gate.
    let create = format!(
        "/organisations/{}/scopes/{z_scope}/designs",
        estate.organisation
    );
    let (status, body) = call(addr, steward, "POST", &create, &z_doing).await;
    let refused = String::from_utf8_lossy(&body).into_owned();
    assert_ne!(status, "200", "{refused}");
    assert!(refused.contains("change freeze"), "{refused}");
    // A freeze's reason that reads like a device password is refused before it is signed.
    let key = hex(steward.key.fingerprint());
    let leaky = canon(vec![
        ("kind", jstr("freeze")),
        ("required", Json::Bool(true)),
        ("from", Json::Int(now - 60)),
        ("to", Json::Int(now + 3600)),
        ("zone", jstr("Europe/London")),
        ("reason", jstr("enable secret 0 Cisco123")),
        ("key", jstr(&key)),
    ]);
    let (status, body) = call(addr, steward, "POST", &format!("{rules}/propose"), &leaky).await;
    assert_ne!(status, "200", "{}", String::from_utf8_lossy(&body));

    let end = vec![
        ("kind", jstr("freeze")),
        ("required", Json::Bool(false)),
        ("freeze_of", jstr(&freeze)),
    ];
    sign_plan_rule(addr, &estate, steward, end).await;
    let (status, body) = save(y_id.clone(), y_plan("doing"), 1).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    // With approval asked for, a design created with a started plan is refused too.
    sign_plan_rule(addr, &estate, steward, vec![("required", Json::Bool(true))]).await;
    let (status, body) = call(addr, steward, "POST", &create, &z_doing).await;
    let refused = String::from_utf8_lossy(&body).into_owned();
    assert_ne!(status, "200", "{refused}");
    assert!(refused.contains("needs approval"), "{refused}");
    let planned = save_body(CURRENT_SCHEMA_WIRE_VERSION, &y_plan("planned"));
    let (status, body) = call(addr, steward, "POST", &create, &planned).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
}

// ---- Organisation-wide tags (sign-off d86) ----

/// A design holding one device tagged with each of `tags`, as `write_plain` writes it.
fn a_tagged_payload(seed: u128, tags: &[&str]) -> Vec<u8> {
    use fathom_ir::generated::ir_types::TagField;
    let prov = |n: u128| ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 100 + n)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 100 + 99))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 100)), "tagged fixture")
        .expect("open batch");
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 100 + 1), prov(2))
        .expect("device");
    for (i, name) in tags.iter().enumerate() {
        let n = 10 + 3 * i as u128;
        let tag = g
            .insert_node(NodeKind::Tag, Ulid(seed * 100 + n), prov(n + 1))
            .expect("tag");
        g.set_field(
            tag.into(),
            TagField::Name.key(),
            scalar::Text((*name).into()),
            prov(n + 2),
        )
        .expect("tag name");
        g.insert_edge(
            EdgeKind::TaggedWith,
            Ulid(seed * 100 + 50 + i as u128),
            device,
            tag,
            prov(60 + i as u128),
        )
        .expect("tagged");
    }
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// The tag names in a design as it opens now, and the label of its newest change.
async fn tags_now(
    addr: SocketAddr,
    who: &Person,
    organisation: OrganisationId,
    design: DesignId,
) -> (Vec<String>, String) {
    let (status, body) = call(
        addr,
        who,
        "GET",
        &format!("/organisations/{organisation}/designs/{design}"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let g = fathom_workspace::read_plain(&body).expect("opens");
    let names = fathom_workspace::tags::tag_groups(&g)
        .into_values()
        .map(|t| t.name)
        .collect();
    let label = g.log().last().map(|b| b.label.clone()).unwrap_or_default();
    (names, label)
}

#[tokio::test]
async fn a_steward_keeps_the_organisation_tag_list_and_a_rename_or_delete_reaches_every_design() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let outsider = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let org = estate.organisation;
    let base = format!("/organisations/{org}/tags");

    // Two designs: one carries "pci" and "edge", the other "PCI" (the same tag) and "cctv".
    let mut designs_made = Vec::new();
    let mut folder = None;
    for (seed, tags) in [(31u128, vec!["pci", "edge"]), (32, vec!["PCI", "cctv"])] {
        let (scope, design) = a_scope_and_design(&pool, &estate).await;
        folder.get_or_insert(scope);
        let (status, body) = call(
            addr,
            &drawer,
            "POST",
            &format!("/organisations/{org}/designs/{design}/versions?base=0"),
            &save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_tagged_payload(seed, &tags)),
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        designs_made.push(design);
    }

    // A Steward of one folder is not the organisation's Steward.
    let folder_steward = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "folder-steward",
        folder.expect("a folder"),
        Capability::Steward,
    )
    .await;

    // Only the Steward adds to the list; a drawer may not.
    let body = canon(vec![
        ("name", jstr("pci")),
        ("meaning", jstr("In scope for card payments")),
    ]);
    for who in [&drawer, &folder_steward] {
        let (status, _) = call(addr, who, "POST", &base, &body).await;
        assert_eq!(status, "403");
    }
    let (status, made) = call(addr, &estate.steward, "POST", &base, &body).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&made));
    let pci = text_of(&parsed(&made), "id");
    // A second "PCI" is the same name.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &canon(vec![("name", jstr("PCI"))]),
    )
    .await;
    assert_eq!(status, "400");

    // Every member reads the list, so Add tag can offer it; another organisation does not.
    let (status, body) = call(addr, &drawer, "GET", &base, b"").await;
    assert_eq!(status, "200");
    let all = list_of(&body);
    assert_eq!(all.len(), 1);
    assert_eq!(text_of(&all[0], "meaning"), "In scope for card payments");
    let (_, body) = call(
        addr,
        &outsider.steward,
        "GET",
        &format!("/organisations/{}/tags", outsider.organisation),
        b"",
    )
    .await;
    assert!(list_of(&body).is_empty());

    // Nothing of the name or the meaning is in the clear.
    let client = support::superuser_client_on_test_database().await;
    let raw: String = client
        .query_one(
            "SELECT t::text FROM organisation_tags t WHERE id = $1",
            &[&pci],
        )
        .await
        .unwrap()
        .get(0);
    assert!(!raw.contains("pci") && !raw.contains("card"), "{raw}");
    drop(client);

    // Steward › Tags, and every change to the list, is the organisation Steward's alone.
    let rename_body = canon(vec![("name", jstr("pci-dss"))]);
    let merge_body = canon(vec![("from", jstr("cctv")), ("into", jstr(&pci))]);
    let clear_body = canon(vec![("name", jstr("cctv"))]);
    for who in [&drawer, &folder_steward] {
        for (method, path, body) in [
            ("POST", format!("{base}/estate"), &b""[..]),
            ("POST", format!("{base}/{pci}"), &rename_body[..]),
            ("DELETE", format!("{base}/{pci}"), &b""[..]),
            ("POST", format!("{base}/merge"), &merge_body[..]),
            ("POST", format!("{base}/clear"), &clear_body[..]),
        ] {
            let (status, why) = call(addr, who, method, &path, body).await;
            assert_eq!(
                status,
                "403",
                "{method} {path}: {}",
                String::from_utf8_lossy(&why)
            );
        }
    }

    // Inside one design nobody renames the organisation's tag, not even through the API.
    let first = fathom_workspace::read_plain(&a_tagged_payload(31, &["pci", "edge"])).unwrap();
    let change = fathom_workspace::tags::rename_tag(
        &first,
        "pci",
        "card-scope",
        BatchId(Ulid(31_000_001)),
        Actor::User(UserId(drawer.account.0)),
        Timestamp(1),
        "",
        {
            let mut n = 31_000_100u128;
            move || {
                n += 1;
                Ulid(n)
            }
        },
    )
    .unwrap()
    .unwrap();
    let (status, why) = call(
        addr,
        &drawer,
        "POST",
        &format!(
            "/organisations/{org}/designs/{}/changes?after=1",
            designs_made[0]
        ),
        &save_body(
            CURRENT_SCHEMA_WIRE_VERSION,
            &fathom_workspace::write_change(&change),
        ),
    )
    .await;
    assert_eq!(status, "422", "{}", String::from_utf8_lossy(&why));
    assert!(
        String::from_utf8_lossy(&why).contains("Steward › Tags"),
        "{}",
        String::from_utf8_lossy(&why)
    );
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/estate"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let page = parsed(&body);
    match &page["tags"] {
        fathom_canon::Json::Arr(tags) => assert_eq!(tags.len(), 1),
        other => panic!("tags: {other:?}"),
    }
    assert_eq!(int_of(&page, "designs"), 2);

    // A rename reaches both designs, as one change each in the Steward's name.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/{pci}"),
        &rename_body,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let answer = parsed(&body);
    // The list remembers the old name, so a design the rename missed is offered to merge.
    let (_, body) = call(addr, &drawer, "GET", &base, b"").await;
    match &list_of(&body)[0]["was"] {
        fathom_canon::Json::Arr(was) => {
            assert_eq!(was, &vec![fathom_canon::Json::Str("pci".into())])
        }
        other => panic!("was: {other:?}"),
    }
    let reached = match &answer["reached"] {
        fathom_canon::Json::Obj(m) => m.clone(),
        other => panic!("reached: {other:?}"),
    };
    assert_eq!(int_of(&reached, "changed"), 2);
    for design in &designs_made {
        let (names, label) = tags_now(addr, &drawer, org, *design).await;
        assert!(names.contains(&"pci-dss".to_string()), "{names:?}");
        assert!(
            !names.iter().any(|n| n.eq_ignore_ascii_case("pci")),
            "{names:?}"
        );
        assert_eq!(label, fathom_workspace::tags::RENAME_LABEL);
        let (_, history) = call(
            addr,
            &drawer,
            "GET",
            &format!("/organisations/{org}/designs/{design}/history"),
            b"",
        )
        .await;
        assert!(
            String::from_utf8_lossy(&history)
                .contains(&format!("\"actor\":\"{}\"", estate.steward.account)),
            "the change is in the Steward's name"
        );
    }

    // A tag found only in one design merges into the list's tag there.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/merge"),
        &canon(vec![("from", jstr("cctv")), ("into", jstr(&pci))]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (names, _) = tags_now(addr, &drawer, org, designs_made[1]).await;
    assert_eq!(names, vec!["pci-dss".to_string()]);

    // A delete takes it out of the list and off every design.
    let (status, body) = call(
        addr,
        &estate.steward,
        "DELETE",
        &format!("{base}/{pci}"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (names, label) = tags_now(addr, &drawer, org, designs_made[0]).await;
    assert_eq!(names, vec!["edge".to_string()]);
    assert_eq!(label, fathom_workspace::tags::REMOVE_LABEL);
    // A tag found only in designs can be taken off every design, which finishes a delete
    // that did not reach them all; one on the list is deleted there instead.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/clear"),
        &canon(vec![("name", jstr("EDGE"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let (names, _) = tags_now(addr, &drawer, org, designs_made[0]).await;
    assert!(names.is_empty(), "{names:?}");
    let (names, _) = tags_now(addr, &drawer, org, designs_made[1]).await;
    assert!(names.is_empty(), "{names:?}");
    let (_, body) = call(addr, &drawer, "GET", &base, b"").await;
    assert!(list_of(&body).is_empty());
    let (status, _) = call(
        addr,
        &estate.steward,
        "DELETE",
        &format!("{base}/{pci}"),
        b"",
    )
    .await;
    assert_eq!(status, "404");
}

/// A design indexed before migration 0160 has an `estate_built` row and no `estate_tags` row.
/// It counts as behind, so a rename on the list still reaches it (sign-off d86).
#[tokio::test]
async fn a_rename_reaches_a_design_indexed_before_the_tag_list_existed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;
    let org = estate.organisation;
    let base = format!("/organisations/{org}/tags");

    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/designs/{design}/versions?base=0"),
        &save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_tagged_payload(41, &["pci"])),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    // Steward › Tags brings the index up to date; wait until it is.
    let mut indexed = false;
    for _ in 0..100 {
        let (status, body) = call(
            addr,
            &estate.steward,
            "POST",
            &format!("{base}/estate"),
            b"",
        )
        .await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        let page = parsed(&body);
        if int_of(&page, "behind") == 0 {
            indexed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(indexed, "the index caught up");

    // As it was before 0160: the design's index is current, but it has no tag row.
    let client = support::superuser_client_on_test_database().await;
    let gone = client
        .execute(
            "DELETE FROM estate_tags WHERE design_id = $1",
            &[&design.to_string()],
        )
        .await
        .unwrap();
    assert_eq!(gone, 1);
    drop(client);

    let (status, made) = call(
        addr,
        &estate.steward,
        "POST",
        &base,
        &canon(vec![("name", jstr("pci"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&made));
    let pci = text_of(&parsed(&made), "id");
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{base}/{pci}"),
        &canon(vec![("name", jstr("card-scope"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let reached = match &parsed(&body)["reached"] {
        fathom_canon::Json::Obj(m) => m.clone(),
        other => panic!("reached: {other:?}"),
    };
    assert_eq!(int_of(&reached, "changed"), 1, "the old design was reached");
    let (names, label) = tags_now(addr, &estate.steward, org, design).await;
    assert_eq!(names, vec!["card-scope".to_string()]);
    assert_eq!(label, fathom_workspace::tags::RENAME_LABEL);
}

/// A design whose only address is a guest's NIC.
fn a_payload_with_a_guest_nic_at(seed: u128, address: &str) -> Vec<u8> {
    use fathom_ir::generated::ir_types::{GuestField, GuestGuestType, GuestNicField};
    let prov = || ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "guest nic")
        .unwrap();
    let mut node = |kind, n| g.insert_node(kind, Ulid(seed * 10 + n), prov()).unwrap();
    let host = node(NodeKind::Device, 1);
    let guest = node(NodeKind::Guest, 4);
    let nic = node(NodeKind::GuestNic, 5);
    g.insert_edge(EdgeKind::HasGuest, Ulid(seed * 10 + 6), host, guest, prov())
        .unwrap();
    g.insert_edge(
        EdgeKind::HasGuestNic,
        Ulid(seed * 10 + 7),
        guest,
        nic,
        prov(),
    )
    .unwrap();
    g.set_field(
        guest.into(),
        GuestField::Name.key(),
        scalar::Text("vm".into()),
        prov(),
    )
    .unwrap();
    g.set_field(guest.into(), GuestField::Vmid.key(), 100u32, prov())
        .unwrap();
    g.set_field(
        guest.into(),
        GuestField::GuestType.key(),
        GuestGuestType::Vm,
        prov(),
    )
    .unwrap();
    g.set_field(
        nic.into(),
        GuestNicField::Name.key(),
        scalar::Identifier("net0".into()),
        prov(),
    )
    .unwrap();
    let address = <scalar::InterfaceAddress as scalar::Scalar>::parse(address).unwrap();
    g.set_field(
        nic.into(),
        GuestNicField::Address.key(),
        vec![address],
        prov(),
    )
    .unwrap();
    g.end_batch().unwrap();
    fathom_workspace::write_plain(&g).unwrap()
}

/// A design with one device at `address`.
fn a_payload_with_a_device_at(seed: u128, address: &str) -> (Vec<u8>, String) {
    use fathom_ir::generated::ir_types::DeviceField;
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "management address")
        .expect("open batch");
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov.clone())
        .expect("device");
    g.set_field(
        device.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier(format!("sw-{seed}")),
        prov.clone(),
    )
    .expect("hostname");
    g.set_field(
        device.into(),
        DeviceField::ManagementAddress.key(),
        scalar::IpAddr(address.parse().expect("an address")),
        prov,
    )
    .expect("management address");
    g.end_batch().expect("close batch");
    (
        fathom_workspace::write_plain(&g).expect("writes"),
        device.to_string(),
    )
}

/// Wait until the estate index has `design` at `version`.
async fn indexed_at(design: &DesignId, version: i64) {
    let su = support::superuser_client_on_test_database().await;
    for _ in 0..40 {
        let built = su
            .query_opt(
                "SELECT 1 FROM estate_addresses WHERE design_id = $1 AND design_version = $2",
                &[&design.to_string(), &version],
            )
            .await
            .unwrap();
        if built.is_some() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    panic!("the index never had version {version}");
}

/// **A range's login is not offered to someone who draws a device at an address already drawn in
/// a design they cannot read, and the refusal is the one a range with no login gives** (security
/// audit 2026-12-21, finding 3; Key Maker's option A). Asked over SSH, where the route answers a
/// range's login and any other login differently before a vault login is even opened.
#[tokio::test]
async fn a_range_login_is_refused_where_the_address_is_drawn_out_of_the_persons_sight() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let steward = &estate.steward;
    let (_, building_a, building_b, _) = a_scope_tree(&pool, &estate).await;
    let mut made = Vec::new();
    for scope in [building_a, building_b] {
        made.push(
            designs::create_design(&pool, org, steward.account, scope)
                .await
                .expect("design"),
        );
    }
    let (own, theirs) = (made[0], made[1]);
    // Draw on one folder and nothing on the other; and someone who draws on both.
    let drawer = a_member_with_scope(
        &pool,
        &ring,
        &estate,
        "drawer",
        building_a,
        Capability::Draw,
    )
    .await;
    let both = a_member_with(&pool, &ring, &estate, "both", Some(Capability::Draw)).await;
    let addr = serve(
        app_with_reader(
            &pool,
            Arc::clone(&ring),
            Vec::new(),
            Some(Arc::new(Sweeping)),
        )
        .await,
    )
    .await;

    let login = "01JZZZZZZZZZZZZZZZZZZZZZZZ";
    let set_range = |login: Option<&str>| match login {
        Some(l) => format!(r#"{{"on":true,"ranges":[{{"cidr":"10.20.0.0/16","login":"{l}"}}]}}"#),
        None => r#"{"on":true,"ranges":[{"cidr":"10.20.0.0/16"}]}"#.to_string(),
    };
    let settings = format!("/organisations/{org}/device-read");
    let (status, body) = post(addr, steward, &settings, set_range(Some(login)).as_bytes()).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let (mine, element) = a_payload_with_a_device_at(9_301, "10.20.0.9");
    let save = |design: DesignId, base: i64| {
        format!("/organisations/{org}/designs/{design}/versions?base={base}")
    };
    let wire = |p: &[u8]| save_body(CURRENT_SCHEMA_WIRE_VERSION, p);
    let (status, body) = call(addr, &drawer, "POST", &save(own, 0), &wire(&mine)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let read = format!("/organisations/{org}/designs/{own}/device-read");
    let ask = format!(
        r#"{{"confirm":"abcdefgh","element":"{element}","kind":"config","login":"{login}","platform":"junos-srx"}}"#
    );
    let text = |(status, body): (String, Vec<u8>)| (status, String::from_utf8(body).unwrap());

    // Drawn nowhere else: the range's login is used, so a Steward must confirm the host key.
    let as_range = text(post(addr, &drawer, &read, ask.as_bytes()).await);
    assert!(as_range.1.contains("Steward"), "{as_range:?}");

    // What a range with no login answers.
    post(addr, steward, &settings, set_range(None).as_bytes()).await;
    let as_none = text(post(addr, &drawer, &read, ask.as_bytes()).await);
    assert_ne!(as_none, as_range);
    post(addr, steward, &settings, set_range(Some(login)).as_bytes()).await;

    // The same address in a design the drawer cannot read, at first before the index has it.
    let (other, _) = a_payload_with_a_device_at(9_302, "10.20.0.9");
    let (status, body) = call(addr, steward, "POST", &save(theirs, 0), &wire(&other)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let refused = text(post(addr, &drawer, &read, ask.as_bytes()).await);
    assert_eq!(refused, as_none, "the same words as a range with no login");

    // And once the index has it.
    indexed_at(&theirs, 1).await;
    let refused = text(post(addr, &drawer, &read, ask.as_bytes()).await);
    assert_eq!(refused, as_none);

    // The hidden address moves to a guest's NIC: still refused, before and after the rebuild.
    let nic = a_payload_with_a_guest_nic_at(9_303, "10.20.0.9/24");
    let (status, body) = call(addr, steward, "POST", &save(theirs, 1), &wire(&nic)).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let refused = text(post(addr, &drawer, &read, ask.as_bytes()).await);
    assert_eq!(refused, as_none, "a guest's NIC counts as drawn");
    indexed_at(&theirs, 2).await;
    let refused = text(post(addr, &drawer, &read, ask.as_bytes()).await);
    assert_eq!(refused, as_none);

    // Someone who can read both designs still uses the range's login.
    let allowed = text(post(addr, &both, &read, ask.as_bytes()).await);
    assert_eq!(allowed, as_range);
}

// ---------------------------------------------------------------------------
// #444 P2: a BIG-IP HA pair's second unit, joined in the browser, reaches the server as any
// change does: only someone with Draw on the design may save it.
// ---------------------------------------------------------------------------

/// Two BIG-IP units of one sync-failover group, pasted into one device as the browser does
/// (`OP_PASTE_INTO`, then the unit join), written as the `fathom-plain` payload a save carries.
fn a_joined_pair_payload() -> Vec<u8> {
    let dict = fathom_ingest::dict::Dictionary::load_platform(&repo_root(), "bigip")
        .expect("the bigip dictionary loads");
    let unit = |host: &str, own: &str| {
        format!(
            "sys global-settings {{\n    hostname {host}\n}}\ncm device-group /Common/lb-pair1 {{\n    type sync-failover\n}}\nnet vlan /Common/internal {{\n    tag 20\n}}\nnet self /Common/self_{own} {{\n    address 10.20.0.{own}/24\n    vlan internal\n}}\n"
        )
    };
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(9_000)), "placed")
        .expect("open batch");
    let device = g
        .insert_node(
            NodeKind::Device,
            Ulid(9_001),
            ProvenanceRecord {
                id: ProvenanceId(Ulid(9_002)),
                origin: Origin::Hand,
                asserted_at: Timestamp(0),
                asserted_by: Actor::User(UserId(Ulid(9_003))),
                confidence: Confidence::Asserted,
                supersedes: None,
            },
        )
        .expect("a placed device");
    g.end_batch().expect("close batch");
    for (i, (host, own)) in [("bigip-a.example.net", "11"), ("bigip-b.example.net", "12")]
        .into_iter()
        .enumerate()
    {
        let ingest = fathom_ingest::bigip::ingest_bigip(unit(host, own).as_bytes(), &dict)
            .expect("within the caps");
        let n = 10_000 * (i as u128 + 1);
        let manifest = fathom_weld::Manifest {
            at: Timestamp(1_786_147_200_000 + i as u64),
            entropy: n,
            actor: Actor::User(UserId::LOCAL),
            batch: BatchId(Ulid((1_786_147_200_000u128 + i as u128) << 80 | n)),
            label: "paste into",
            platform: scalar::PlatformId("bigip".to_owned()),
        };
        if i == 0 {
            fathom_weld::apply_into_device(&mut g, &ingest, &manifest, device)
                .expect("the first unit");
        } else {
            fathom_weld::apply_as_unit(&mut g, &ingest, &manifest, device)
                .expect("the second unit joins");
        }
    }
    assert_eq!(
        g.nodes_of_kind(NodeKind::Chassis).count(),
        2,
        "a chassis per unit"
    );
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

#[tokio::test]
async fn a_joined_ha_pair_is_saved_only_by_someone_with_draw() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (_scope, design) = a_scope_and_design(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let body = save_body(CURRENT_SCHEMA_WIRE_VERSION, &a_joined_pair_payload());
    let path = format!(
        "/organisations/{}/designs/{}/versions?base=0",
        estate.organisation, design
    );
    let (status, refused) = call(addr, &reader, "POST", &path, &body).await;
    assert_eq!(
        status,
        "403",
        "Read may not save a join: {}",
        String::from_utf8_lossy(&refused)
    );
    let (status, saved) = call(addr, &drawer, "POST", &path, &body).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&saved));
}

// ---- The count of stored pictures that still carry metadata ----

/// A file put into a design the way an install from before #558 stored it: sealed as given, with
/// no cleaning and no content check. Returns its id.
async fn stored_as_sent(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    scope: ScopeId,
    design: DesignId,
    bytes: &[u8],
) -> String {
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, estate.organisation, estate.steward.account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let id = designs::store_file_in_tx(&tx, &auth, design, Some(scope), bytes)
        .await
        .expect("store a file");
    tx.commit().await.expect("commit");
    id
}

/// The count's answer as numbers.
fn counts(body: &[u8]) -> std::collections::BTreeMap<String, String> {
    use fathom_canon::Json;
    let Ok(Json::Obj(map)) = Json::parse_canonical(body) else {
        panic!("not a count: {}", String::from_utf8_lossy(body));
    };
    map.into_iter()
        .map(|(k, v)| {
            let v = match v {
                Json::Int(n) => n.to_string(),
                Json::Bool(b) => b.to_string(),
                Json::Str(s) => s,
                Json::Null => "null".to_string(),
                other => panic!("unexpected {other:?}"),
            };
            (k, v)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_count_finds_pictures_stored_before_cleaning_and_changes_nothing() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, design) = a_scope_and_design(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    // Five files, as an install from before #558 would hold them, and the phone's real photo
    // among them with its position still in it.
    let cleaned_already = fathom_server::image_clean::clean(PHONE_PHOTO)
        .expect("clean")
        .bytes;
    let with_gps = stored_as_sent(&pool, &ring, &estate, scope, design, PHONE_PHOTO).await;
    stored_as_sent(&pool, &ring, &estate, scope, design, &cleaned_already).await;
    stored_as_sent(
        &pool,
        &ring,
        &estate,
        scope,
        design,
        &PHONE_PHOTO[..PHONE_PHOTO.len() / 2],
    )
    .await;
    stored_as_sent(
        &pool,
        &ring,
        &estate,
        scope,
        design,
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"><metadata>home</metadata></svg>",
    )
    .await;
    stored_as_sent(
        &pool,
        &ring,
        &estate,
        scope,
        design,
        b"interface ge-0/0/0\n",
    )
    .await;
    // A file erased for good is not counted.
    let erased = stored_as_sent(&pool, &ring, &estate, scope, design, PHONE_PHOTO).await;
    let files = format!(
        "/organisations/{}/designs/{}/files",
        estate.organisation, design
    );
    let (status, _) = call(
        addr,
        &estate.steward,
        "DELETE",
        &format!("{files}/{erased}"),
        b"",
    )
    .await;
    assert_eq!(status, "200");

    let path = format!("/organisations/{}/pictures/count", estate.organisation);
    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let n = counts(&body);
    assert_eq!(n["designs_checked"], "1", "{n:?}");
    assert_eq!(
        n["pictures"], "3",
        "the photo, the cleaned photo and the cut-short one: {n:?}"
    );
    assert_eq!(n["with_metadata"], "1", "{n:?}");
    assert_eq!(n["designs_with_metadata"], "1");
    assert_eq!(n["cannot_clean"], "1");
    assert_eq!(n["svg_text"], "1");
    assert_eq!(n["no_draw"], "0");
    assert_eq!(n["unreadable"], "0");
    assert_eq!(n["designs_not_readable"], "0");
    assert_eq!(
        (n["stopped_short"].as_str(), n["next_after"].as_str()),
        ("false", "null")
    );

    // It changed nothing: the photo is still the bytes that were stored, position and all, and
    // asking again gives the same answer.
    let (status, got) = call(addr, &drawer, "GET", &format!("{files}/{with_gps}"), b"").await;
    assert_eq!(status, "200");
    assert_eq!(got, PHONE_PHOTO, "the count does not clean");
    let (_, again) = call(addr, &estate.steward, "GET", &path, b"").await;
    assert_eq!(counts(&again), n);

    // Only a Steward of the whole organisation: someone who can draw, or read, is refused, and so
    // is a Steward of another organisation naming this one.
    for person in [&drawer, &reader] {
        let (status, body) = call(addr, person, "GET", &path, b"").await;
        assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));
        assert!(!String::from_utf8_lossy(&body).contains("with_metadata"));
    }
    let other = bootstrap(&pool, &ring).await;
    let (status, body) = call(addr, &other.steward, "GET", &path, b"").await;
    assert_eq!(status, "403", "{}", String::from_utf8_lossy(&body));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_count_never_reads_another_organisations_designs() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let mine = bootstrap(&pool, &ring).await;
    let theirs = bootstrap(&pool, &ring).await;
    let (my_scope, my_design) = a_scope_and_design(&pool, &mine).await;
    let (their_scope, their_design) = a_scope_and_design(&pool, &theirs).await;
    stored_as_sent(&pool, &ring, &mine, my_scope, my_design, PHONE_PHOTO).await;
    for _ in 0..3 {
        stored_as_sent(
            &pool,
            &ring,
            &theirs,
            their_scope,
            their_design,
            PHONE_PHOTO,
        )
        .await;
    }
    let addr = serve(app(&pool, Arc::clone(&ring), Vec::new()).await).await;

    let (status, body) = call(
        addr,
        &mine.steward,
        "GET",
        &format!("/organisations/{}/pictures/count", mine.organisation),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let n = counts(&body);
    assert_eq!(
        (n["designs_checked"].as_str(), n["with_metadata"].as_str()),
        ("1", "1"),
        "{n:?}"
    );
    let (status, body) = call(
        addr,
        &theirs.steward,
        "GET",
        &format!("/organisations/{}/pictures/count", theirs.organisation),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert_eq!(counts(&body)["with_metadata"], "3");

    // Continuing after a design of the other organisation finds nothing of theirs here.
    let (status, body) = call(
        addr,
        &mine.steward,
        "GET",
        &format!(
            "/organisations/{}/pictures/count/{}",
            mine.organisation, their_design
        ),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert_eq!(
        counts(&body)["with_metadata"],
        "0",
        "{}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_count_stops_short_when_its_budget_is_spent_and_says_where_to_go_on() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let (scope, first) = a_scope_and_design(&pool, &estate).await;
    let second = designs::create_design(&pool, estate.organisation, estate.steward.account, scope)
        .await
        .expect("a second design");
    let third = designs::create_design(&pool, estate.organisation, estate.steward.account, scope)
        .await
        .expect("a third design");
    for (design, copies) in [(first, 1), (second, 2), (third, 3)] {
        for _ in 0..copies {
            stored_as_sent(&pool, &ring, &estate, scope, design, PHONE_PHOTO).await;
        }
    }
    // One byte of budget: each request does one design and stops.
    let addr = serve(
        app_built(
            &pool,
            Arc::clone(&ring),
            Vec::new(),
            None,
            None,
            fathom_server::picture_count::Budget {
                bytes: 1,
                time: std::time::Duration::from_secs(60),
            },
        )
        .await,
    )
    .await;
    let base = format!("/organisations/{}/pictures/count", estate.organisation);
    let mut path = base.clone();
    let (mut requests, mut checked, mut with_metadata) = (0, 0u64, 0u64);
    loop {
        let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
        assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
        let n = counts(&body);
        requests += 1;
        checked += n["designs_checked"].parse::<u64>().unwrap();
        with_metadata += n["with_metadata"].parse::<u64>().unwrap();
        if n["stopped_short"] == "false" {
            assert_eq!(n["next_after"], "null");
            break;
        }
        assert_eq!(n["designs_checked"], "1", "one design at a time: {n:?}");
        assert_ne!(n["next_after"], "null");
        path = format!("{base}/{}", n["next_after"]);
        assert!(requests < 10, "it must make progress");
    }
    // Every design was looked at once, and the answers add up to the whole.
    assert_eq!((requests, checked, with_metadata), (3, 3, 6));
}
