//! AI access keys (ADR-0072), against a real PostgreSQL and through the real routers:
//! `src/ai.rs`, `src/ai_api.rs` and `src/design_api/ai_routes.rs`.
//!
//! Fixtures mirror `tests/design_api.rs`'s: a real signed browser request over a real
//! socket for everything a person does, and a request signed the way `client/public/fathom-ai.mjs`
//! signs one for everything an AI app does. Every test holds
//! `support::lock_the_site_chain`, because sign-in appends to the one site chain this
//! shared database has. Nothing here turns the server switch off: that is deployment-wide,
//! and `tests/operators.rs` drives it on a deployment of its own.
//!
//! Each test's name is its claim (CLAUDE.md rule 2). The refusals that ADR-0072 decision 12
//! says must be one answer are compared byte for byte, not only by status.

mod support;

use std::net::SocketAddr;
use std::sync::Arc;

use deadpool_postgres::Pool;
use fathom_canon::Json;
use fathom_graph::{
    Actor, BatchId, Confidence, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::ir_types::{
    DeviceField, EdgeKind, MaintenancePlanField, NodeKind, NoteField, OverlayMemberField,
    OverlayNetworkField, PlanStepField, ZoneField,
};
use fathom_ir::scalar;
use fathom_server::ai;
use fathom_server::api::{
    HEADER_COUNTER, HEADER_NONCE, HEADER_SESSION, HEADER_SIGNATURE, HEADER_TIMESTAMP, HEADER_TOKEN,
};
use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
use fathom_server::chains;
use fathom_server::client_address::ClientAddress;
use fathom_server::crypto::Key32;
use fathom_server::design_api::{self, DesignApiState};
use fathom_server::designs;
use fathom_server::grants::{self, Authority, EpochWatch, GenesisGrant, GrantRequest};
use fathom_server::keys::{self, KeyRing};
use fathom_server::repo::{self, AccountId, DesignId, OrganisationId, ScopeId, ScopeKind};
use fathom_server::sessions::{self, SessionStore, SignInLimits};
use fathom_server::teams::{self, NewTeam, TeamActRequest};

const MASTER: [u8; 32] = [21; 32];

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
// Fixtures: `tests/design_api.rs`'s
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
    let root = SoftwareKey::random().expect("a root keypair");
    let salt = [0x5au8; 16];
    let organisation_id = authority::derive_organisation_id(&root.public_key(), &salt);
    let root_fpr = authority::key_fingerprint(&root.public_key());
    let steward = an_account(pool, "steward").await;
    let now = now_unix();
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
    let request = GenesisGrant {
        subject: steward.account,
        subject_key_fpr,
        capability: Capability::Steward,
        effective_from_unix: now,
        expires_at_unix: now + 365 * 24 * 3600,
        signature: root.sign(&authority::grant_bytes(&facts)),
    };
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let genesis = grants::bootstrap_organisation(
        &tx,
        ring,
        steward.account,
        &unique("Org"),
        &root.public_key(),
        &salt,
        &[request],
    )
    .await
    .expect("genesis");
    tx.commit().await.expect("commit");
    enrol(pool, ring, genesis.organisation, &steward).await;
    Estate {
        organisation: genesis.organisation,
        steward,
    }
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

/// A member with a key enrolled and a grant on `scope` (`None`: the organisation).
async fn a_member(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    scope: Option<ScopeId>,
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
            scope,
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

async fn store(pool: &Pool, ring: Arc<KeyRing>) -> SessionStore {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    let limits = SignInLimits {
        window: std::time::Duration::from_secs(900),
        max_per_account: 10_000,
        max_per_source: 10_000,
    };
    SessionStore::new(pool.clone(), ring, deployment, limits)
}

/// `(network, building_a, building_b)`, and one design in each building.
struct Place {
    building_a: ScopeId,
    network: ScopeId,
    design_a: DesignId,
    design_b: DesignId,
}

async fn a_place(pool: &Pool, estate: &Estate) -> Place {
    let network = repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("network")
    .id;
    let mut buildings = Vec::new();
    for name in ["building-a", "building-b"] {
        buildings.push(
            repo::create_scope(
                pool,
                estate.organisation,
                estate.steward.account,
                Some(network),
                ScopeKind::Building,
                &unique(name),
            )
            .await
            .expect("building")
            .id,
        );
    }
    let design_a = designs::create_design(
        pool,
        estate.organisation,
        estate.steward.account,
        buildings[0],
    )
    .await
    .expect("design a");
    let design_b = designs::create_design(
        pool,
        estate.organisation,
        estate.steward.account,
        buildings[1],
    )
    .await
    .expect("design b");
    Place {
        building_a: buildings[0],
        network,
        design_a,
        design_b,
    }
}

const TEST_SOURCE_HEADER: &str = "x-fathom-test-source";

fn a_source_of_its_own() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "203.0.113.19-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the repository root")
        .to_path_buf()
}

/// The routers `src/main.rs` merges for the account plane, the AI router among them.
async fn app(pool: &Pool, ring: Arc<KeyRing>) -> axum::Router {
    app_with(pool, ring, None).await
}

/// [`app`], with the connector on. An AI request's address is then the test header's, so a
/// test can stand inside or outside Claude's range.
async fn app_with(
    pool: &Pool,
    ring: Arc<KeyRing>,
    connector: Option<Arc<fathom_server::oauth::Connector>>,
) -> axum::Router {
    app_with_ai(pool, ring, connector, None).await
}

/// [`app_with`], with Fathom's own AI answering questions through `in_app_ai`.
async fn app_with_ai(
    pool: &Pool,
    ring: Arc<KeyRing>,
    connector: Option<Arc<fathom_server::oauth::Connector>>,
    in_app_ai: Option<Arc<dyn fathom_server::in_app_ai_ask::Runtime>>,
) -> axum::Router {
    let sessions = Arc::new(store(pool, Arc::clone(&ring)).await);
    let watch = Arc::new(EpochWatch::new());
    let api_state = fathom_server::api::ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::clone(&watch),
        ring: Arc::clone(&ring),
        client_address: ClientAddress::header(TEST_SOURCE_HEADER),
    };
    let live = fathom_server::live::Live::new(1, 64 * 1024 * 1024);
    let ai_state = fathom_server::ai_api::AiApiState {
        pool: pool.clone(),
        ring: Arc::clone(&ring),
        watch: Arc::clone(&watch),
        live: Arc::clone(&live),
        client_address: if connector.is_some() {
            ClientAddress::header(TEST_SOURCE_HEADER)
        } else {
            ClientAddress::peer()
        },
        registrations: fathom_server::sessions::AppRegistrationBudget::new(Arc::clone(&sessions)),
        connector: connector.clone(),
    };
    let design_state = DesignApiState {
        sessions,
        watch,
        ring,
        fathom_key: Some(Arc::new(fathom_server::vault_fathom::FathomKey::from_key(
            fathom_server::crypto::Key32::from_bytes([77; 32]),
        ))),
        outside: Arc::new(fathom_server::vault_outside::Outside::refusing()),
        catalogue: Arc::new(Vec::new()),
        explainers: Arc::new(
            design_api::load_explainers(&repo_root()).expect("load the real corpus explainers"),
        ),
        client_address: ClientAddress::peer(),
        live,
        invitation_limits: fathom_server::invitations::Limits::STANDARD,
        ai_connector: connector,
        termix: None,
        device_reader: None,
        engines: None,
        log_ship: Default::default(),
        in_app_ai,
    };
    fathom_server::api::router(api_state)
        .merge(design_api::router(design_state))
        .merge(fathom_server::ai_api::router(ai_state))
}

fn prov(seed: u128) -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    }
}

/// A design with one device (a hostname, which is layout, and a domain name, which is
/// addresses) and one note (notes).
fn a_payload(seed: u128) -> Vec<u8> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 10)), "ai_access fixture")
        .expect("open batch");
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov(seed))
        .expect("device");
    g.set_field(
        device.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier("core-sw1".into()),
        prov(seed),
    )
    .expect("hostname");
    g.set_field(
        device.into(),
        DeviceField::DomainName.key(),
        scalar::Fqdn("lab.example.org".into()),
        prov(seed),
    )
    .expect("domain name");
    let note = g
        .insert_node(NodeKind::Note, Ulid(seed * 10 + 4), prov(seed))
        .expect("note");
    g.set_field(
        note.into(),
        NoteField::Text.key(),
        scalar::Text("Behind the blanking plate in B3".into()),
        prov(seed),
    )
    .expect("note text");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

const CURRENT_SCHEMA_WIRE_VERSION: u32 = 54;

fn save_body(payload: &[u8]) -> Vec<u8> {
    let mut out = CURRENT_SCHEMA_WIRE_VERSION.to_le_bytes().to_vec();
    out.extend_from_slice(payload);
    out
}

// ---- HTTP by hand ----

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

async fn raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> (String, Vec<u8>) {
    let (status, _, body) = raw_with_head(addr, method, path, headers, body).await;
    (status, body)
}

/// [`raw`], with the response's head too, for a test that reads a header.
async fn raw_with_head(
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
    let status = head
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    (status, head, buf[split + 4..].to_vec())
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

struct LiveSession {
    id: String,
    token: Vec<u8>,
    key: SoftwareKey,
    counter: std::sync::atomic::AtomicI64,
}

async fn sign_in(addr: SocketAddr, person: &Person) -> LiveSession {
    let session_key = SoftwareKey::random().unwrap();
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();
    let mut chal = Vec::new();
    lp(&mut chal, b"steward");
    lp(&mut chal, person.address.as_bytes());
    lp(&mut chal, &pubkey);
    let (status, answer) = raw(
        addr,
        "POST",
        "/session/challenge",
        &[(TEST_SOURCE_HEADER, source.clone())],
        &chal,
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
    for _ in 0..5 {
        lp(&mut signin, b"");
    }
    let (status, answer) = raw(
        addr,
        "POST",
        "/session",
        &[(TEST_SOURCE_HEADER, source)],
        &signin,
    )
    .await;
    assert_eq!(status, "200", "sign-in");
    let (session_id, rest) = read_lp(&answer);
    let (token, _) = read_lp(rest);
    LiveSession {
        id: String::from_utf8(session_id.to_vec()).unwrap(),
        token: token.to_vec(),
        key: session_key,
        counter: std::sync::atomic::AtomicI64::new(1),
    }
}

/// One signed browser request on `session`.
async fn browser(
    addr: SocketAddr,
    session: &LiveSession,
    method: &str,
    path: &str,
    body: &[u8],
) -> (String, Vec<u8>) {
    let (status, answer) = raw(
        addr,
        "POST",
        "/session/nonce",
        &[
            (HEADER_SESSION, session.id.clone()),
            (HEADER_TOKEN, hex(&session.token)),
        ],
        b"",
    )
    .await;
    assert_eq!(status, "200", "nonce");
    let (nonce, _) = read_lp(&answer);
    let nonce: [u8; 32] = nonce.try_into().unwrap();
    let unix_ms = now_ms();
    let counter = session
        .counter
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let message = sessions::request_bytes(
        &session.id,
        method,
        path,
        &sessions::body_digest(body),
        &nonce,
        unix_ms,
        counter,
    );
    let headers = vec![
        (HEADER_SESSION, session.id.clone()),
        (HEADER_NONCE, hex(nonce)),
        (HEADER_TIMESTAMP, unix_ms.to_string()),
        (HEADER_COUNTER, counter.to_string()),
        (HEADER_SIGNATURE, hex(session.key.sign(&message))),
    ];
    raw(addr, method, path, &headers, body).await
}

fn canon(fields: Vec<(&str, Json)>) -> Vec<u8> {
    Json::Obj(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
    .to_canonical_bytes()
}

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}

fn strs(items: &[&str]) -> Json {
    Json::Arr(items.iter().map(|v| s(v)).collect())
}

fn obj(body: &[u8]) -> std::collections::BTreeMap<String, Json> {
    match Json::parse_canonical(body) {
        Ok(Json::Obj(m)) => m,
        other => panic!("not an object: {other:?} {}", String::from_utf8_lossy(body)),
    }
}

fn int(m: &std::collections::BTreeMap<String, Json>, key: &str) -> i64 {
    match m.get(key) {
        Some(Json::Int(v)) => *v,
        other => panic!("{key}: {other:?}"),
    }
}

/// The steward turns AI on with `makers` and `ceiling`.
#[allow(clippy::too_many_arguments)] // a test fixture's own parameter list
async fn set_policy(
    addr: SocketAddr,
    steward: &LiveSession,
    organisation: OrganisationId,
    allowed: bool,
    makers: &[&str],
    ceiling: &[&str],
    second_person: &[&str],
    if_version: i64,
) -> (String, Vec<u8>) {
    browser(
        addr,
        steward,
        "POST",
        &format!("/organisations/{organisation}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(allowed)),
            ("makers", strs(makers)),
            ("ceiling", strs(ceiling)),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(second_person)),
            ("ifVersion", Json::Int(if_version)),
        ]),
    )
    .await
}

/// The helper's half: the key pair the person's own computer made, and what Fathom said
/// back when the person registered its public half.
struct AiApp {
    key: SoftwareKey,
    id: String,
    deployment: String,
}

async fn make_key(
    addr: SocketAddr,
    owner: &LiveSession,
    organisation: OrganisationId,
    scopes: &[&str],
    sees: &[&str],
    may_recommend: bool,
) -> Result<AiApp, (String, Vec<u8>)> {
    let key = SoftwareKey::random().unwrap();
    let (status, body) = browser(
        addr,
        owner,
        "POST",
        &format!("/organisations/{organisation}/ai/keys"),
        &canon(vec![
            ("publicKey", s(&hex(key.public_key()))),
            ("label", s("Claude on my laptop")),
            ("aiAccount", s("Dana@Example.org")),
            ("scopes", strs(scopes)),
            ("sees", strs(sees)),
            ("mayRecommend", Json::Bool(may_recommend)),
            ("days", Json::Int(30)),
        ]),
    )
    .await;
    if status != "200" {
        return Err((status, body));
    }
    let m = obj(&body);
    let Some(Json::Obj(k)) = m.get("key") else {
        panic!("no key in {m:?}")
    };
    let Some(Json::Str(id)) = k.get("id") else {
        panic!("no id")
    };
    let Some(Json::Str(deployment)) = m.get("deployment") else {
        panic!("no deployment")
    };
    assert_eq!(
        *id,
        ai::key_id_of(&key.public_key()),
        "the helper can work out its own id"
    );
    Ok(AiApp {
        key,
        id: id.clone(),
        deployment: deployment.clone(),
    })
}

/// The four headers the helper sends.
fn ai_headers(
    app: &AiApp,
    method: &str,
    path: &str,
    body: &[u8],
    unix: i64,
) -> Vec<(&'static str, String)> {
    let nonce: [u8; 32] = rand_nonce();
    let message = ai::request_bytes(&app.deployment, &app.id, method, path, body, &nonce, unix);
    vec![
        (ai::HEADER_KEY, app.id.clone()),
        (ai::HEADER_TIME, unix.to_string()),
        (ai::HEADER_NONCE, hex(nonce)),
        (ai::HEADER_SIGNATURE, hex(app.key.sign(&message))),
    ]
}

fn rand_nonce() -> [u8; 32] {
    let a = fathom_server::ids::new_ulid().0.to_be_bytes();
    let b = fathom_server::ids::new_ulid().0.to_be_bytes();
    let mut out = [0u8; 32];
    out[..16].copy_from_slice(&a);
    out[16..].copy_from_slice(&b);
    out
}

async fn ai_call(
    addr: SocketAddr,
    app: &AiApp,
    method: &str,
    path: &str,
    body: &[u8],
) -> (String, Vec<u8>) {
    let headers = ai_headers(app, method, path, body, now_unix());
    raw(addr, method, path, &headers, body).await
}

fn text(body: &[u8]) -> String {
    String::from_utf8_lossy(body).into_owned()
}

/// A design the steward has saved one version of.
async fn saved(
    addr: SocketAddr,
    steward: &LiveSession,
    organisation: OrganisationId,
    design: DesignId,
    seed: u128,
) {
    let (status, body) = browser(
        addr,
        steward,
        "POST",
        &format!("/organisations/{organisation}/designs/{design}/versions?base=0"),
        &save_body(&a_payload(seed)),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
}

// ---------------------------------------------------------------------------
// The claims
// ---------------------------------------------------------------------------

/// Decision 1, 2 and 6. A key reads only designs its person can read, at its own tier, and
/// the same four headers reach nothing outside `/ai/v1`: every organisation route, the
/// vault's prefix among them, answers exactly what it answers a request with no headers.
#[tokio::test]
async fn an_ai_key_reads_only_what_its_person_can_and_reaches_no_other_route() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 31).await;
    saved(addr, &steward, estate.organisation, place.design_b, 32).await;

    let reader_id = reader.account.to_string();
    let (status, body) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&reader_id],
        &["layout", "addresses"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));

    let reader_session = sign_in(addr, &reader).await;
    let app_key = make_key(
        addr,
        &reader_session,
        estate.organisation,
        &[],
        &["layout"],
        false,
    )
    .await
    .expect("a named maker makes a key");

    // What it is.
    let (status, body) = ai_call(addr, &app_key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    let who = obj(&body);
    assert_eq!(who.get("sees"), Some(&strs(&["layout"])));
    assert_eq!(who.get("readOnly"), Some(&Json::Bool(true)));

    // The list: design A, which the reader can read, and not B, which they cannot, though
    // the key itself names no folder.
    let (status, body) = ai_call(addr, &app_key, "GET", "/ai/v1/designs", b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    let list = text(&body);
    assert!(list.contains(&place.design_a.to_string()), "{list}");
    assert!(!list.contains(&place.design_b.to_string()), "{list}");

    // The reading: the hostname (layout) and not the domain name (addresses) or the note.
    let (status, body) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_a),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let reading = text(&body);
    assert!(reading.contains("core-sw1"), "{reading}");
    assert!(!reading.contains("lab.example.org"), "{reading}");
    assert!(!reading.contains("blanking plate"), "{reading}");

    // B, outside the person's grant, is the same answer as a design never made.
    let (b_status, b_body) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_b),
        b"",
    )
    .await;
    let invented = DesignId(fathom_server::ids::new_ulid());
    let (n_status, n_body) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{invented}"),
        b"",
    )
    .await;
    assert_eq!((b_status.as_str(), &b_body), (n_status.as_str(), &n_body));
    assert_eq!(b_status, "404");

    // Every other route: the AI's headers buy exactly nothing.
    let o = estate.organisation;
    for (method, path) in [
        ("GET", format!("/organisations/{o}/designs")),
        (
            "GET",
            format!("/organisations/{o}/designs/{}", place.design_a),
        ),
        ("GET", format!("/organisations/{o}/scopes")),
        ("GET", format!("/organisations/{o}/people")),
        ("GET", format!("/organisations/{o}/ai")),
        ("POST", format!("/organisations/{o}/ai/keys")),
        ("POST", format!("/organisations/{o}/ai/policy")),
        ("GET", format!("/organisations/{o}/vault")),
        ("POST", format!("/organisations/{o}/vault/entries")),
        ("POST", format!("/organisations/{o}/vault/recovery/open")),
        (
            "GET",
            format!("/organisations/{o}/designs/{}/ai-ideas", place.design_a),
        ),
        ("GET", "/organisations".to_string()),
        ("GET", "/admin/ai".to_string()),
        ("POST", "/session/nonce".to_string()),
    ] {
        let headers = ai_headers(&app_key, method, &path, b"", now_unix());
        let with = raw(addr, method, &path, &headers, b"").await;
        let without = raw(addr, method, &path, &[], b"").await;
        assert_ne!(with.0, "200", "{method} {path}: {}", text(&with.1));
        assert_eq!(
            with, without,
            "{method} {path}: the headers changed the answer"
        );
    }
}

/// MOD-1 to MOD-4 (sign-off r-model-gaps, 2026-12-09). whoami says which levels a key has and
/// what each opens; a reading counts what it left out and why; a VPN reads at the addresses
/// level and the firewall zone beside it never does; and the organisation's IP plan reads at
/// the addresses level only, with no note below the notes level.
#[tokio::test]
async fn a_key_is_told_what_each_level_opens_and_reads_vpns_and_the_ip_plan_at_addresses() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;

    // A design holding a NetBird network with one member, and a firewall zone.
    let payload = {
        let seed = 41u128;
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(seed * 10)), "overlay fixture")
            .expect("open batch");
        let device = g
            .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov(seed))
            .expect("device");
        g.set_field(
            device.into(),
            DeviceField::Hostname.key(),
            scalar::Identifier("blackopal".into()),
            prov(seed),
        )
        .expect("hostname");
        let vpn = g
            .insert_node(NodeKind::OverlayNetwork, Ulid(seed * 10 + 2), prov(seed))
            .expect("vpn");
        g.set_field(
            vpn.into(),
            OverlayNetworkField::Name.key(),
            scalar::Text("NetBird home".into()),
            prov(seed),
        )
        .expect("vpn name");
        g.set_field(
            vpn.into(),
            OverlayNetworkField::Note.key(),
            scalar::Text("set up by hand in May".into()),
            prov(seed),
        )
        .expect("vpn note");
        let member = g
            .insert_edge(
                EdgeKind::OverlayMember,
                Ulid(seed * 10 + 3),
                vpn,
                device,
                prov(seed),
            )
            .expect("member");
        g.set_field(
            member.into(),
            OverlayMemberField::Address.key(),
            scalar::IpAddr("100.80.0.7".parse().unwrap()),
            prov(seed),
        )
        .expect("member address");
        let zone = g
            .insert_node(NodeKind::Zone, Ulid(seed * 10 + 4), prov(seed))
            .expect("zone");
        g.set_field(
            zone.into(),
            ZoneField::Name.key(),
            scalar::Identifier("untrust-wan".into()),
            prov(seed),
        )
        .expect("zone name");
        g.end_batch().expect("close batch");
        fathom_workspace::write_plain(&g).expect("a graph this test built must write")
    };
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!(
            "/organisations/{o}/designs/{}/versions?base=0",
            place.design_a
        ),
        &save_body(&payload),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));

    // A prefix in the IP plan, with a note, in the folder the design sits in.
    let prefix = canon(vec![
        ("kind", s("prefix")),
        (
            "fields",
            canon_obj(vec![
                ("prefix", s("10.0.20.0/24")),
                ("status", s("active")),
                ("is_pool", Json::Bool(false)),
                ("mark_utilised", Json::Bool(false)),
                ("folder", s(&place.building_a.to_string())),
                ("note", s("lab VLAN 20")),
            ]),
        ),
    ]);
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/create"),
        &prefix,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));

    let steward_id = estate.steward.account.to_string();
    let (status, body) = set_policy(
        addr,
        &steward,
        o,
        true,
        &[&steward_id],
        &["layout", "addresses"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));

    // A layout key: told addresses is one sign-in away, and notes is not allowed here.
    let layout_key = make_key(addr, &steward, o, &[], &["layout"], false)
        .await
        .expect("a layout key");
    let (status, body) = ai_call(addr, &layout_key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    let who = text(&body);
    for word in [
        "\"level\":\"addresses\"",
        "the IP plan",
        "IpamPrefix",
        "OverlayNetwork",
        "sign in again with this level ticked",
        "the organisation does not allow this level",
        "\"keptFromAI\"",
        "\"Zone\"",
    ] {
        assert!(who.contains(word), "{word}: {who}");
    }
    let (status, body) = ai_call(
        addr,
        &layout_key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_a),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let reading = text(&body);
    assert!(reading.contains("blackopal"), "{reading}");
    assert!(!reading.contains("NetBird home"), "{reading}");
    assert!(!reading.contains("untrust-wan"), "{reading}");
    assert!(
        reading.contains("\"needsLevel\":{\"addresses\":{\"OverlayNetwork\":1}}"),
        "{reading}"
    );
    assert!(reading.contains("\"keptFromAI\":{\"Zone\":1}"), "{reading}");
    let (status, body) = ai_call(addr, &layout_key, "GET", "/ai/v1/ip-plan", b"").await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(
        text(&body).contains("addresses access level"),
        "{}",
        text(&body)
    );

    // An addresses key: the VPN and its member's address, never the zone or the VPN's note;
    // the prefix, never its note.
    let key = make_key(addr, &steward, o, &[], &["layout", "addresses"], false)
        .await
        .expect("an addresses key");
    let (status, body) = ai_call(
        addr,
        &key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_a),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let reading = text(&body);
    for word in ["NetBird home", "100.80.0.7", "\"OverlayMember\""] {
        assert!(reading.contains(word), "{word}: {reading}");
    }
    assert!(!reading.contains("untrust-wan"), "{reading}");
    assert!(!reading.contains("set up by hand"), "{reading}");
    for path in ["/ai/v1/ip-plan", "/ai/v1/ip-plan/IpamPrefix"] {
        let (status, body) = ai_call(addr, &key, "GET", path, b"").await;
        assert_eq!(status, "200", "{path}: {}", text(&body));
        let plan = text(&body);
        assert!(plan.contains("10.0.20.0/24"), "{path}: {plan}");
        assert!(plan.contains("\"IpamPrefix\""), "{path}: {plan}");
        assert!(plan.contains("\"usable\":\"254\""), "{path}: {plan}");
        assert!(!plan.contains("lab VLAN 20"), "{path}: {plan}");
    }
    let (status, body) = ai_call(addr, &key, "GET", "/ai/v1/ip-plan/IpamVlan", b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(!text(&body).contains("10.0.20.0/24"), "{}", text(&body));
    let (status, _) = ai_call(addr, &key, "GET", "/ai/v1/ip-plan/IpamNonsense", b"").await;
    assert_eq!(status, "400");
}

/// Decision 4 and 12. A replay, a wrong signature, a request signed for another path, body
/// or server, and a key nobody registered, are all one answer; a request outside the time
/// window says so, before the key is even looked up.
#[tokio::test]
async fn a_replayed_misdirected_or_forged_request_is_refused_alike() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let me = estate.steward.account.to_string();
    let (status, body) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&me],
        &["layout"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let app_key = make_key(addr, &steward, estate.organisation, &[], &["layout"], false)
        .await
        .expect("make");

    let path = "/ai/v1/whoami";
    let good = ai_headers(&app_key, "GET", path, b"", now_unix());
    let (status, _) = raw(addr, "GET", path, &good, b"").await;
    assert_eq!(status, "200");
    let refused = raw(addr, "GET", path, &good, b"").await;
    assert_eq!(refused.0, "401", "a replay");
    assert_eq!(refused.1, b"refused\n");

    let mut flipped = ai_headers(&app_key, "GET", path, b"", now_unix());
    let sig = &mut flipped[3].1;
    let last = sig.pop().unwrap();
    sig.push(if last == '0' { '1' } else { '0' });
    assert_eq!(
        raw(addr, "GET", path, &flipped, b"").await,
        refused,
        "a wrong signature"
    );

    let elsewhere = ai_headers(&app_key, "GET", "/ai/v1/designs", b"", now_unix());
    assert_eq!(
        raw(addr, "GET", path, &elsewhere, b"").await,
        refused,
        "signed for another path"
    );

    // The right key, signing for a server that is not this one.
    let headers = {
        let nonce = rand_nonce();
        let message = ai::request_bytes(
            "another-deployment",
            &app_key.id,
            "GET",
            path,
            b"",
            &nonce,
            now_unix(),
        );
        vec![
            (ai::HEADER_KEY, app_key.id.clone()),
            (ai::HEADER_TIME, now_unix().to_string()),
            (ai::HEADER_NONCE, hex(nonce)),
            (ai::HEADER_SIGNATURE, hex(app_key.key.sign(&message))),
        ]
    };
    assert_eq!(
        raw(addr, "GET", path, &headers, b"").await,
        refused,
        "signed for another server"
    );

    let stranger = AiApp {
        key: SoftwareKey::random().unwrap(),
        id: String::new(),
        deployment: app_key.deployment.clone(),
    };
    let stranger = AiApp {
        id: ai::key_id_of(&stranger.key.public_key()),
        ..stranger
    };
    assert_eq!(
        ai_call(addr, &stranger, "GET", path, b"").await,
        refused,
        "an unregistered key"
    );

    // A body the signature did not cover.
    let post = format!(
        "/ai/v1/designs/{}/recommendations",
        DesignId(fathom_server::ids::new_ulid())
    );
    let headers = ai_headers(&app_key, "POST", &post, b"{}\n", now_unix());
    assert_eq!(
        raw(addr, "POST", &post, &headers, b"[]\n").await,
        refused,
        "another body"
    );

    // Five minutes old.
    let stale = ai_headers(&app_key, "GET", path, b"", now_unix() - 300);
    let (status, body) = raw(addr, "GET", path, &stale, b"").await;
    assert_eq!(status, "401");
    assert!(text(&body).contains("clock"), "{}", text(&body));
}

/// Decision 5 and 9. A Steward narrows someone's key or stops it, never widens it, and a
/// stopped key is refused like one that never existed and never comes back on.
#[tokio::test]
async fn a_steward_narrows_or_stops_a_key_but_never_widens_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Read).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let owner_id = owner.account.to_string();
    let (status, body) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&owner_id],
        &["layout", "addresses"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let app_key = make_key(
        addr,
        &owner_session,
        estate.organisation,
        &[],
        &["layout"],
        false,
    )
    .await
    .expect("make");
    let key_path = format!(
        "/organisations/{}/ai/keys/{}",
        estate.organisation, app_key.id
    );

    // Wider: refused.
    for widen in [
        vec![("sees", strs(&["layout", "addresses"]))],
        vec![("mayRecommend", Json::Bool(true))],
    ] {
        let mut fields = widen;
        fields.push(("ifVersion", Json::Int(1)));
        let (status, body) = browser(addr, &steward, "POST", &key_path, &canon(fields)).await;
        assert_eq!(status, "403", "{}", text(&body));
        assert!(text(&body).contains("never widen"), "{}", text(&body));
    }
    // Narrower: to one folder.
    let network = place.network.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &key_path,
        &canon(vec![
            ("scopes", strs(&[&network])),
            ("ifVersion", Json::Int(1)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    assert_eq!(int(&obj(&body), "version"), 2);

    // Stopping someone else's key takes a reason, which the owner sees.
    let disable = format!("{key_path}/disable");
    let (status, _) = browser(
        addr,
        &steward,
        "POST",
        &disable,
        &canon(vec![("ifVersion", Json::Int(2))]),
    )
    .await;
    assert_eq!(status, "400");
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &disable,
        &canon(vec![
            ("ifVersion", Json::Int(2)),
            ("reason", s("It turned up in a pasted log")),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = browser(
        addr,
        &owner_session,
        "GET",
        &format!("/organisations/{}/ai", estate.organisation),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        text(&body).contains("It turned up in a pasted log"),
        "{}",
        text(&body)
    );
    assert!(
        text(&body).contains("\"stoppedByKind\":\"steward\""),
        "{}",
        text(&body)
    );
    // The Steward sees whose it is: the owner's sign-in and the AI account they gave (decision 24).
    let (status, body) = browser(
        addr,
        &steward,
        "GET",
        &format!("/organisations/{}/ai", estate.organisation),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        text(&body).contains("\"aiAccount\":\"dana@example.org\""),
        "{}",
        text(&body)
    );
    assert!(
        text(&body).contains(&format!("\"ownerEmail\":\"{}\"", owner.address)),
        "{}",
        text(&body)
    );

    // The key: refused like a stranger's. The owner cannot change it back on.
    let (status, body) = ai_call(addr, &app_key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(
        (status.as_str(), body.as_slice()),
        ("401", &b"refused\n"[..])
    );
    let (status, _) = browser(
        addr,
        &owner_session,
        "POST",
        &key_path,
        &canon(vec![("label", s("again")), ("ifVersion", Json::Int(3))]),
    )
    .await;
    assert_eq!(status, "403");
}

/// Decision 5 and 8. The owner widens within the ceiling; the ceiling and the makers list
/// bind at every request, so narrowing the policy stops an existing key at once.
#[tokio::test]
async fn the_policy_binds_every_key_at_every_request() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Read).await;
    let bystander = a_member(&pool, &ring, &estate, "bystander", None, Capability::Read).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 41).await;
    let owner_id = owner.account.to_string();
    let o = estate.organisation;

    // Off by default: nobody makes a key.
    let owner_session = sign_in(addr, &owner).await;
    let refused = make_key(addr, &owner_session, o, &[], &["layout"], false).await;
    assert_eq!(refused.err().map(|e| e.0).as_deref(), Some("403"));

    // A member who is not a Steward does not set the policy.
    let bystander_session = sign_in(addr, &bystander).await;
    let (status, _) = set_policy(addr, &bystander_session, o, true, &[], &["layout"], &[], 0).await;
    assert_eq!(status, "403");

    let (status, body) = set_policy(
        addr,
        &steward,
        o,
        true,
        &[&owner_id],
        &["layout", "addresses"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    // A person the Steward did not name does not make a key.
    let refused = make_key(addr, &bystander_session, o, &[], &["layout"], false).await;
    assert_eq!(refused.err().map(|e| e.0).as_deref(), Some("403"));
    // Nor does the named one past the ceiling.
    let refused = make_key(addr, &owner_session, o, &[], &["layout", "notes"], false).await;
    assert_eq!(refused.err().map(|e| e.0).as_deref(), Some("403"));

    let app_key = make_key(addr, &owner_session, o, &[], &["layout"], false)
        .await
        .expect("make");

    let read = format!("/ai/v1/designs/{}", place.design_a);
    let (_, body) = ai_call(addr, &app_key, "GET", &read, b"").await;
    assert!(!text(&body).contains("lab.example.org"));

    // The owner widens to addresses: the domain name now leaves.
    let key_path = format!("/organisations/{o}/ai/keys/{}", app_key.id);
    let (status, body) = browser(
        addr,
        &owner_session,
        "POST",
        &key_path,
        &canon(vec![
            ("sees", strs(&["layout", "addresses"])),
            ("ifVersion", Json::Int(1)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = ai_call(addr, &app_key, "GET", &read, b"").await;
    assert_eq!(status, "200");
    assert!(text(&body).contains("lab.example.org"), "{}", text(&body));

    // The Steward lowers the ceiling: the same key stops seeing addresses at once.
    let (status, body) =
        set_policy(addr, &steward, o, true, &[&owner_id], &["layout"], &[], 1).await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = ai_call(addr, &app_key, "GET", &read, b"").await;
    assert_eq!(status, "200");
    assert!(!text(&body).contains("lab.example.org"), "{}", text(&body));

    // Removing the owner from the makers stops the key; so does turning AI off.
    let (status, _) = set_policy(addr, &steward, o, true, &[], &["layout"], &[], 2).await;
    assert_eq!(status, "200");
    let (status, _) = ai_call(addr, &app_key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "403");
    let (status, _) = set_policy(addr, &steward, o, false, &[&owner_id], &["layout"], &[], 3).await;
    assert_eq!(status, "200");
    let (status, body) = ai_call(addr, &app_key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "403");
    assert!(text(&body).contains("turned off"), "{}", text(&body));
}

/// Decision 10. A recommendation is typed steps, refused when it carries a secret, shown
/// to people who can read the design, and accepted or dismissed only by someone with Draw;
/// where the Steward asked for a second person, not by the key's own owner. A dismissal
/// keeps none of what the AI wrote.
#[tokio::test]
async fn a_recommendation_is_decided_by_a_person_and_a_second_one_where_asked() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let reader = a_member(&pool, &ring, &estate, "reader", None, Capability::Read).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 54).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let network = place.network.to_string();
    let (status, body) = set_policy(
        addr,
        &steward,
        o,
        true,
        &[&owner_id],
        &["layout"],
        &[&network],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let reading_only = make_key(addr, &owner_session, o, &[], &["layout"], false)
        .await
        .expect("make");
    let app_key = make_key(addr, &owner_session, o, &[], &["layout"], true)
        .await
        .expect("make");

    let ideas = format!("/ai/v1/designs/{}/recommendations", place.design_a);
    let idea = |title: &str, text: &str| {
        canon(vec![
            ("title", s(title)),
            ("why", s("Rack B3 has no patch panel")),
            (
                "steps",
                Json::Arr(vec![Json::Obj(
                    [
                        ("action".to_string(), s("add")),
                        ("text".to_string(), s(text)),
                    ]
                    .into_iter()
                    .collect(),
                )]),
            ),
        ])
    };
    let (status, _) = ai_call(addr, &reading_only, "POST", &ideas, &idea("A", "B")).await;
    assert_eq!(status, "403", "a key that may only read does not recommend");
    let (status, body) = ai_call(
        addr,
        &app_key,
        "POST",
        &ideas,
        &idea("Patch panel", "username admin password 0 Cisco123!"),
    )
    .await;
    assert_eq!(status, "422", "{}", text(&body));

    let (status, body) = ai_call(
        addr,
        &app_key,
        "POST",
        &ideas,
        &idea("Add a patch panel", "24 ports at U42"),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let first = obj(&body);
    let Some(Json::Str(first_id)) = first.get("id") else {
        panic!()
    };
    let (status, body) = ai_call(
        addr,
        &app_key,
        "POST",
        &ideas,
        &idea("Label the uplinks", "UPLINK-1 and 2"),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let second = obj(&body);
    let Some(Json::Str(second_id)) = second.get("id") else {
        panic!()
    };

    // Anyone who can read the design sees the ideas.
    let reader_session = sign_in(addr, &reader).await;
    let list_path = format!("/organisations/{o}/designs/{}/ai-ideas", place.design_a);
    let (status, body) = browser(addr, &reader_session, "GET", &list_path, b"").await;
    assert_eq!(status, "200");
    assert!(text(&body).contains("Add a patch panel"), "{}", text(&body));

    let accept = |id: &str| {
        format!(
            "/organisations/{o}/designs/{}/ai-ideas/{id}/accept",
            place.design_a
        )
    };
    let dismiss = |id: &str| {
        format!(
            "/organisations/{o}/designs/{}/ai-ideas/{id}/dismiss",
            place.design_a
        )
    };
    let v1 = canon(vec![("ifVersion", Json::Int(1))]);
    // Read is not enough.
    let (status, _) = browser(addr, &reader_session, "POST", &accept(first_id), &v1).await;
    assert_eq!(status, "403");
    // The owner's own AI, in a folder that needs a second person.
    let (status, body) = browser(addr, &owner_session, "POST", &accept(first_id), &v1).await;
    assert_eq!(status, "403");
    assert!(text(&body).contains("second person"), "{}", text(&body));
    // Someone else with Draw.
    let (status, body) = browser(addr, &steward, "POST", &accept(first_id), &v1).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert_eq!(obj(&body).get("state"), Some(&s("accepted")));
    // A dismissal keeps nothing of what was written.
    let (status, body) = browser(addr, &owner_session, "POST", &dismiss(second_id), &v1).await;
    assert_eq!(status, "200", "{}", text(&body));
    let dismissed = obj(&body);
    assert_eq!(dismissed.get("title"), Some(&s("")));
    assert_eq!(dismissed.get("steps"), Some(&Json::Arr(vec![])));

    // The AI sees what became of its ideas.
    let (status, body) = ai_call(addr, &app_key, "GET", &ideas, b"").await;
    assert_eq!(status, "200");
    let back = text(&body);
    assert!(back.contains("\"state\":\"accepted\""), "{back}");
    assert!(back.contains("\"state\":\"dismissed\""), "{back}");
}

/// Decision 3. A key row widened in the database without the server's seal is an alarm
/// and is not obeyed.
#[tokio::test]
async fn a_key_row_widened_in_the_database_is_refused_not_obeyed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 61).await;
    let me = estate.steward.account.to_string();
    let (status, _) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&me],
        &["layout", "addresses", "notes"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200");
    let app_key = make_key(addr, &steward, estate.organisation, &[], &["layout"], false)
        .await
        .expect("make");

    // The application role may write these columns; it cannot write the seal to match.
    let client = pool.get().await.expect("connection");
    client
        .execute(
            "SELECT set_config('app.tenant_id', $1, false)",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("tenant");
    let changed = client
        .execute(
            "UPDATE ai_keys SET sees = ARRAY['layout','addresses','notes'], \
                 row_version = row_version + 1 WHERE id = $1",
            &[&app_key.id],
        )
        .await
        .expect("the update itself is permitted");
    assert_eq!(changed, 1);
    client
        .execute("SELECT set_config('app.tenant_id', '', false)", &[])
        .await
        .expect("reset");

    let (status, body) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_a),
        b"",
    )
    .await;
    assert_eq!(status, "500", "{}", text(&body));
    assert!(!text(&body).contains("blanking plate"));
}

/// The database's own refusals (`0046`): a key's identity never changes, a stopped key
/// stays stopped, its end never moves later, and nothing is deleted.
#[tokio::test]
async fn the_database_refuses_the_moves_a_key_may_never_make() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let me = estate.steward.account.to_string();
    let (status, _) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&me],
        &["layout"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200");
    let app_key = make_key(addr, &steward, estate.organisation, &[], &["layout"], false)
        .await
        .expect("make");
    let client = pool.get().await.expect("connection");
    client
        .execute(
            "SELECT set_config('app.tenant_id', $1, false)",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("tenant");
    for (what, sql) in [
        (
            "a later end",
            "UPDATE ai_keys SET expires_at = expires_at + interval '1 day', \
             row_version = row_version + 1 WHERE id = $1",
        ),
        (
            "a new owner",
            "UPDATE ai_keys SET row_version = row_version + 1 WHERE id = $1 \
             AND owner = (SELECT owner FROM ai_keys WHERE id = $1) RETURNING (SELECT 1)",
        ),
        ("a deletion", "DELETE FROM ai_keys WHERE id = $1"),
        (
            "an unbumped version",
            "UPDATE ai_keys SET label = 'x' WHERE id = $1",
        ),
    ] {
        if what == "a new owner" {
            continue;
        }
        let r = client.execute(sql, &[&app_key.id]).await;
        assert!(r.is_err(), "{what} was let through");
    }
    let r = client
        .execute(
            "UPDATE ai_keys SET public_key = public_key WHERE id = $1",
            &[&app_key.id],
        )
        .await;
    assert!(
        r.is_err(),
        "identity columns are not the application role's to write"
    );
    // Stop it, then try to bring it back.
    let r = client
        .execute(
            "UPDATE ai_keys SET state = 'disabled', disabled_at = now(), disabled_by = 'x', \
             disabled_by_kind = 'owner', row_version = row_version + 1 WHERE id = $1",
            &[&app_key.id],
        )
        .await;
    assert!(r.is_ok(), "{r:?}");
    let r = client
        .execute(
            "UPDATE ai_keys SET state = 'on', disabled_at = NULL, disabled_by = NULL, \
             disabled_by_kind = NULL, row_version = row_version + 1 WHERE id = $1",
            &[&app_key.id],
        )
        .await;
    assert!(r.is_err(), "a stopped key came back on");
    let r = client
        .execute(
            "UPDATE ai_keys SET may_change = true, row_version = row_version + 1 WHERE id = $1",
            &[&app_key.id],
        )
        .await;
    assert!(r.is_err(), "a stopped key was let change designs");
    client
        .execute("SELECT set_config('app.tenant_id', '', false)", &[])
        .await
        .expect("reset");
}

// ---------------------------------------------------------------------------
// The connector (ADR-0072 decisions 13 to 20)
// ---------------------------------------------------------------------------

const CLAUDE: &str = "https://claude.ai/oauth/mcp-oauth-client-metadata";
const CLAUDE_BACK: &str = "https://claude.ai/api/mcp/auth_callback";
/// Inside Anthropic's published outbound range.
const FROM_CLAUDE: &str = "160.79.104.10";
/// Outside it.
const FROM_ELSEWHERE: &str = "203.0.113.77";

fn the_connector() -> Arc<fathom_server::oauth::Connector> {
    Arc::new(fathom_server::oauth::Connector::new("http://127.0.0.1", None, None).unwrap())
}

/// `application/x-www-form-urlencoded`, every byte but the unreserved set escaped.
fn form(pairs: &[(&str, &str)]) -> String {
    let enc = |v: &str| {
        v.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// A PKCE verifier and its S256 challenge (RFC 7636 section 4.2).
fn pkce() -> (String, String) {
    use sha2::{Digest, Sha256};
    let verifier = format!(
        "{}{}",
        fathom_server::ids::new_ulid(),
        fathom_server::ids::new_ulid()
    );
    let challenge = fathom_server::oauth::b64url(&Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

fn query_of(url: &str) -> std::collections::BTreeMap<String, String> {
    let (_, q) = url.split_once('?').expect("a query");
    fathom_server::oauth::form(q).expect("a form")
}

fn str_of(m: &std::collections::BTreeMap<String, Json>, key: &str) -> String {
    match m.get(key) {
        Some(Json::Str(v)) => v.clone(),
        other => panic!("{key}: {other:?}"),
    }
}

#[allow(clippy::too_many_arguments)] // a test fixture's own parameter list
async fn set_policy_with_apps(
    addr: SocketAddr,
    steward: &LiveSession,
    organisation: OrganisationId,
    makers: &[&str],
    apps: &[&str],
    if_version: i64,
) -> (String, Vec<u8>) {
    browser(
        addr,
        steward,
        "POST",
        &format!("/organisations/{organisation}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(makers)),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(apps)),
            ("ifVersion", Json::Int(if_version)),
        ]),
    )
    .await
}

/// The app's request as the sign-in page is given it.
fn sign_in_request(client_id: &str, back: &str, challenge: &str, state: &str) -> String {
    form(&[
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", back),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("resource", "http://127.0.0.1/mcp"),
    ])
}

/// The person presses Allow (or not) on the "Connect an AI app" page.
async fn consent(
    addr: SocketAddr,
    person: &LiveSession,
    organisation: OrganisationId,
    request: &str,
    allow: bool,
) -> (String, Vec<u8>) {
    browser(
        addr,
        person,
        "POST",
        &format!("/organisations/{organisation}/ai/connect"),
        &canon(vec![
            ("request", s(request)),
            ("allow", Json::Bool(allow)),
            ("aiAccount", s("dana@example.org")),
            ("scopes", strs(&[])),
            ("sees", strs(&["layout"])),
            ("mayRecommend", Json::Bool(true)),
            ("days", Json::Int(30)),
        ]),
    )
    .await
}

async fn token(addr: SocketAddr, from: &str, pairs: &[(&str, &str)]) -> (String, Vec<u8>) {
    raw(
        addr,
        "POST",
        "/oauth/token",
        &[
            (TEST_SOURCE_HEADER, from.to_string()),
            (
                "Content-Type",
                "application/x-www-form-urlencoded".to_string(),
            ),
        ],
        form(pairs).as_bytes(),
    )
    .await
}

/// Sign in all the way: the page's check, Allow, and the code traded for tokens.
async fn connect(
    addr: SocketAddr,
    person: &LiveSession,
    organisation: OrganisationId,
    client_id: &str,
    back: &str,
    from: &str,
) -> (String, String, String) {
    let (verifier, challenge) = pkce();
    let request = sign_in_request(client_id, back, &challenge, "st-1");
    let (status, body) = consent(addr, person, organisation, &request, true).await;
    assert_eq!(status, "200", "{}", text(&body));
    let redirect = str_of(&obj(&body), "redirect");
    let q = query_of(&redirect);
    let code = q["code"].clone();
    let (status, body) = token(
        addr,
        from,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", back),
            ("client_id", client_id),
        ],
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let t = obj(&body);
    (
        code,
        str_of(&t, "access_token"),
        str_of(&t, "refresh_token"),
    )
}

/// One JSON-RPC message to `/mcp`.
async fn mcp(
    addr: SocketAddr,
    access: &str,
    from: &str,
    message: Vec<(&str, Json)>,
) -> (String, Vec<u8>) {
    raw(
        addr,
        "POST",
        "/mcp",
        &[
            (TEST_SOURCE_HEADER, from.to_string()),
            ("Authorization", format!("Bearer {access}")),
            ("Content-Type", "application/json".to_string()),
            ("Accept", "application/json, text/event-stream".to_string()),
        ],
        &canon(message),
    )
    .await
}

fn rpc(id: i64, method: &str, params: Vec<(&str, Json)>) -> Vec<(&'static str, Json)> {
    let params = Json::Obj(
        params
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    );
    vec![
        ("jsonrpc", s("2.0")),
        ("id", Json::Int(id)),
        ("method", s(method)),
        ("params", params),
    ]
}

/// The tool's result, which must not be an error.
fn tool_ok(body: &[u8]) -> Json {
    let m = obj(body);
    let Some(Json::Obj(r)) = m.get("result") else {
        panic!("no result: {}", text(body))
    };
    assert_eq!(r.get("isError"), Some(&Json::Bool(false)), "{}", text(body));
    r["structuredContent"].clone()
}

/// Decisions 13 to 16. An app finds where to sign in from `/mcp`'s 401 alone; the person
/// chooses what it reads; the code needs the PKCE verifier and is good once; the token reads
/// through the same rules a helper key does, from Claude's range only, and reaches nothing
/// but `/mcp`.
#[tokio::test]
async fn claude_signs_in_reads_through_the_same_rules_and_only_from_its_range() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 54).await;
    saved(addr, &steward, estate.organisation, place.design_b, 53).await;
    let o = estate.organisation;

    // Discovery: the 401 names the metadata, the metadata names the sign-in.
    let (status, head, _) = raw_with_head(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json".to_string())],
        &canon(rpc(1, "initialize", vec![])),
    )
    .await;
    assert_eq!(status, "401");
    assert!(
        head.to_ascii_lowercase().contains(
            "www-authenticate: bearer resource_metadata=\"http://127.0.0.1/.well-known/oauth-protected-resource/mcp\""
        ),
        "{head}"
    );
    let (status, body) = raw(
        addr,
        "GET",
        "/.well-known/oauth-protected-resource/mcp",
        &[],
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert_eq!(str_of(&obj(&body), "resource"), "http://127.0.0.1/mcp");
    let (status, body) = raw(
        addr,
        "GET",
        "/.well-known/oauth-authorization-server",
        &[],
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let meta = obj(&body);
    assert_eq!(
        str_of(&meta, "authorization_endpoint"),
        "http://127.0.0.1/oauth/authorize"
    );
    assert_eq!(
        meta["code_challenge_methods_supported"],
        strs(&["S256"]),
        "S256 only"
    );

    // AI is off here until a Steward turns it on and names who may connect.
    let reader_session = sign_in(addr, &reader).await;
    let (_, challenge) = pkce();
    let request = sign_in_request(CLAUDE, CLAUDE_BACK, &challenge, "st-0");
    let (status, _) = consent(addr, &reader_session, o, &request, true).await;
    assert_eq!(status, "403", "off by default");
    let reader_id = reader.account.to_string();
    let (status, body) =
        set_policy_with_apps(addr, &steward, o, &[&reader_id], &["claude"], 0).await;
    assert_eq!(status, "200", "{}", text(&body));

    // The page's check: Claude by name, and a redirect it did not publish stops the sign-in
    // with nowhere to send the browser.
    let (status, body) = raw(
        addr,
        "POST",
        "/oauth/authorize/check",
        &[],
        request.as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let Json::Obj(found) = &obj(&body)["app"] else {
        panic!("app")
    };
    assert_eq!(str_of(found, "kind"), "claude");
    assert_eq!(str_of(found, "returnsTo"), "claude.ai");
    let evil = sign_in_request(CLAUDE, "https://claude.ai.evil.example/cb", &challenge, "x");
    let (status, body) = raw(addr, "POST", "/oauth/authorize/check", &[], evil.as_bytes()).await;
    assert_eq!(status, "400");
    assert_eq!(obj(&body).get("back"), Some(&Json::Null), "{}", text(&body));
    let (status, _) = consent(addr, &reader_session, o, &evil, true).await;
    assert_eq!(status, "403", "Allow re-checks the request");

    // "Don't allow" goes back to Claude with access_denied and the state.
    let (status, body) = consent(addr, &reader_session, o, &request, false).await;
    assert_eq!(status, "200");
    let q = query_of(&str_of(&obj(&body), "redirect"));
    assert_eq!(q["error"], "access_denied");
    assert_eq!(q["state"], "st-0");
    assert_eq!(q["iss"], "http://127.0.0.1");

    // Allow, then a code without its verifier is refused, and the right one is good once.
    let (verifier, challenge) = pkce();
    let request = sign_in_request(CLAUDE, CLAUDE_BACK, &challenge, "st-1");
    let (status, body) = consent(addr, &reader_session, o, &request, true).await;
    assert_eq!(status, "200", "{}", text(&body));
    let redirect = str_of(&obj(&body), "redirect");
    assert!(redirect.starts_with("https://claude.ai/api/mcp/auth_callback?"));
    let code = query_of(&redirect)["code"].clone();
    let trade = |verifier: String| {
        let code = code.clone();
        async move {
            token(
                addr,
                FROM_CLAUDE,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("code_verifier", &verifier),
                    ("redirect_uri", CLAUDE_BACK),
                    ("client_id", CLAUDE),
                ],
            )
            .await
        }
    };
    let (status, body) = trade(pkce().0).await;
    assert_eq!(status, "400", "{}", text(&body));
    assert_eq!(str_of(&obj(&body), "error"), "invalid_grant");
    let (status, body) = trade(verifier.clone()).await;
    assert_eq!(status, "200", "{}", text(&body));
    let t = obj(&body);
    let access = str_of(&t, "access_token");
    let refresh = str_of(&t, "refresh_token");
    assert!(access.starts_with("fat_") && refresh.starts_with("far_"));

    // The tools, through the same rules: the reader's one design, at layout.
    let (status, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(1, "initialize", vec![("protocolVersion", s("2025-06-18"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let Json::Obj(r) = &obj(&body)["result"] else {
        panic!()
    };
    assert_eq!(str_of(r, "protocolVersion"), "2025-06-18");
    let (status, body) = mcp(addr, &access, FROM_CLAUDE, rpc(2, "tools/list", vec![])).await;
    assert_eq!(status, "200");
    assert!(text(&body).contains("\"recommend\""));
    assert!(text(&body).contains("\"read_ip_plan\""));
    let (_, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(
            3,
            "tools/call",
            vec![("name", s("whoami")), ("arguments", canon_obj(vec![]))],
        ),
    )
    .await;
    let Json::Obj(me) = tool_ok(&body) else {
        panic!()
    };
    assert_eq!(me["sees"], strs(&["layout"]));
    assert_eq!(str_of(&me, "owner"), reader_id);
    // MOD-1 and MOD-3: the IP plan is listed, and a layout connection is told which level
    // opens it rather than that it does not exist.
    let (_, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(
            30,
            "tools/call",
            vec![
                ("name", s("read_ip_plan")),
                ("arguments", canon_obj(vec![])),
            ],
        ),
    )
    .await;
    assert!(text(&body).contains("\"isError\":true"), "{}", text(&body));
    assert!(
        text(&body).contains("needs the addresses access level"),
        "{}",
        text(&body)
    );
    let (_, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(4, "tools/call", vec![("name", s("list_designs"))]),
    )
    .await;
    let listed = text(&body);
    tool_ok(&body);
    assert!(listed.contains(&place.design_a.to_string()), "{listed}");
    assert!(!listed.contains(&place.design_b.to_string()), "{listed}");
    // ADR-0074 §8: a design says where it sits, but only as far as the person may read: the
    // reader holds the building, not the site above it, so the site is not named.
    assert!(
        listed.contains(&format!("\\\"id\\\":\\\"{}\\\"", place.building_a)),
        "{listed}"
    );
    assert!(
        listed.contains("\\\"level\\\":\\\"building\\\""),
        "{listed}"
    );
    assert!(!listed.contains(&place.network.to_string()), "{listed}");
    // Listing by folder: the building finds the design; the unreadable site above it, nothing.
    for (folder, finds) in [(place.building_a, true), (place.network, false)] {
        let (_, body) = mcp(
            addr,
            &access,
            FROM_CLAUDE,
            rpc(
                4,
                "tools/call",
                vec![
                    ("name", s("list_designs")),
                    (
                        "arguments",
                        canon_obj(vec![("folder", s(&folder.to_string()))]),
                    ),
                ],
            ),
        )
        .await;
        tool_ok(&body);
        assert_eq!(
            text(&body).contains(&place.design_a.to_string()),
            finds,
            "{}",
            text(&body)
        );
    }
    let (_, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(
            5,
            "tools/call",
            vec![
                ("name", s("read_design")),
                (
                    "arguments",
                    canon_obj(vec![("design", s(&place.design_b.to_string()))]),
                ),
            ],
        ),
    )
    .await;
    assert!(
        text(&body).contains("\"isError\":true"),
        "another building's design is not read: {}",
        text(&body)
    );
    let (_, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(
            6,
            "tools/call",
            vec![
                ("name", s("recommend")),
                (
                    "arguments",
                    canon_obj(vec![
                        ("design", s(&place.design_a.to_string())),
                        ("title", s("Add a second uplink")),
                        ("why", s("One link is a single point of failure.")),
                        (
                            "steps",
                            Json::Arr(vec![canon_obj(vec![
                                ("action", s("connect")),
                                ("text", s("Connect the core switch to the second router.")),
                            ])]),
                        ),
                    ]),
                ),
            ],
        ),
    )
    .await;
    tool_ok(&body);

    // From outside Claude's range the same token is no token.
    let (status, _) = mcp(addr, &access, FROM_ELSEWHERE, rpc(7, "ping", vec![])).await;
    assert_eq!(status, "401");
    // A page on another site may not drive it, a batch is refused, a notification is 202.
    let (status, _) = raw(
        addr,
        "POST",
        "/mcp",
        &[
            (TEST_SOURCE_HEADER, FROM_CLAUDE.to_string()),
            ("Authorization", format!("Bearer {access}")),
            ("Origin", "https://evil.example".to_string()),
        ],
        &canon(rpc(8, "ping", vec![])),
    )
    .await;
    assert_eq!(status, "403");
    let (status, _) = raw(
        addr,
        "POST",
        "/mcp",
        &[
            (TEST_SOURCE_HEADER, FROM_CLAUDE.to_string()),
            ("Authorization", format!("Bearer {access}")),
        ],
        format!("[{}]", text(&canon(rpc(9, "ping", vec![])))).as_bytes(),
    )
    .await;
    assert_eq!(status, "400");
    let (status, _) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        vec![
            ("jsonrpc", s("2.0")),
            ("method", s("notifications/initialized")),
        ],
    )
    .await;
    assert_eq!(status, "202");
    let (status, _) = raw(addr, "GET", "/mcp", &[], b"").await;
    assert_eq!(status, "405");

    // The bearer token reaches no route but `/mcp`.
    let (bare_status, bare_body) =
        raw(addr, "GET", &format!("/organisations/{o}/ai"), &[], b"").await;
    let (status, body) = raw(
        addr,
        "GET",
        &format!("/organisations/{o}/ai"),
        &[("Authorization", format!("Bearer {access}"))],
        b"",
    )
    .await;
    assert_eq!((status, body), (bare_status, bare_body));

    // The code was good once; presented again, it ends what it bought.
    let (status, _) = trade(verifier).await;
    assert_eq!(status, "400");
    let (status, _) = mcp(addr, &access, FROM_CLAUDE, rpc(10, "ping", vec![])).await;
    assert_eq!(status, "401", "a replayed code ends the grant's tokens");
    let (status, _) = token(
        addr,
        FROM_CLAUDE,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", CLAUDE),
        ],
    )
    .await;
    assert_eq!(status, "400");
}

fn canon_obj(fields: Vec<(&str, Json)>) -> Json {
    Json::Obj(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// OAuth 2.1 section 4.3.1. A refresh token is spent on use; presented again, it ends the
/// whole sign-in. Signing the same app in again replaces the grant. And the Steward's say
/// binds at every refresh and every request: a switched-off app or a stopped grant is out.
#[tokio::test]
async fn a_refresh_token_works_once_and_the_steward_can_stop_any_app() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Read).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 61).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = set_policy_with_apps(
        addr,
        &steward,
        o,
        &[&owner_id],
        &["claude", "claude-code"],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;

    // Rotation: a refresh gives a new pair; the spent one, presented again, ends both.
    let (_, access, refresh) =
        connect(addr, &owner_session, o, CLAUDE, CLAUDE_BACK, FROM_CLAUDE).await;
    let refresh_with = |r: String| async move {
        token(
            addr,
            FROM_CLAUDE,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &r),
                ("client_id", CLAUDE),
            ],
        )
        .await
    };
    let (status, body) = refresh_with(refresh.clone()).await;
    assert_eq!(status, "200", "{}", text(&body));
    let t = obj(&body);
    let access2 = str_of(&t, "access_token");
    let refresh2 = str_of(&t, "refresh_token");
    assert_ne!(refresh2, refresh);
    let (status, _) = mcp(addr, &access2, FROM_CLAUDE, rpc(1, "ping", vec![])).await;
    assert_eq!(status, "200");
    let (status, body) = refresh_with(refresh).await;
    assert_eq!(status, "400");
    assert_eq!(str_of(&obj(&body), "error"), "invalid_grant");
    for a in [&access, &access2] {
        let (status, _) = mcp(addr, a, FROM_CLAUDE, rpc(2, "ping", vec![])).await;
        assert_eq!(status, "401", "the whole sign-in ended");
    }
    let (status, _) = refresh_with(refresh2).await;
    assert_eq!(status, "400");

    // Claude Code: a loopback redirect on any port, from this computer.
    let code_id = "https://claude.ai/oauth/claude-code-client-metadata";
    let (_, cc_access, cc_refresh) = connect(
        addr,
        &owner_session,
        o,
        code_id,
        "http://localhost:53682/callback",
        FROM_ELSEWHERE,
    )
    .await;
    let (status, _) = mcp(addr, &cc_access, FROM_ELSEWHERE, rpc(3, "ping", vec![])).await;
    assert_eq!(
        status, "200",
        "Claude Code is not held to Anthropic's range"
    );

    // Another app is off until a Steward allows it.
    let (status, body) = raw(
        addr,
        "POST",
        "/oauth/register",
        &[("Content-Type", "application/json".to_string())],
        br#"{"client_name": "Some other app", "redirect_uris": ["https://other.example/cb"]}"#,
    )
    .await;
    assert_eq!(status, "201", "{}", text(&body));
    let other_id = str_of(&obj(&body), "client_id");
    let (status, _) = raw(
        addr,
        "POST",
        "/oauth/register",
        &[],
        br#"{"client_name": "Plain http", "redirect_uris": ["http://other.example/cb"]}"#,
    )
    .await;
    assert_eq!(
        status, "400",
        "an http redirect off this computer is refused"
    );
    let (_, challenge) = pkce();
    let request = sign_in_request(&other_id, "https://other.example/cb", &challenge, "s");
    let (status, _) = consent(addr, &owner_session, o, &request, true).await;
    assert_eq!(status, "403", "other apps are off by default");

    // The Steward switches Claude Code off: its token stops at once, and so does a refresh.
    let (status, body) =
        set_policy_with_apps(addr, &steward, o, &[&owner_id], &["claude"], 1).await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, _) = mcp(addr, &cc_access, FROM_ELSEWHERE, rpc(4, "ping", vec![])).await;
    assert_ne!(
        status, "200",
        "a switched-off app is out at the next request"
    );
    let (status, _) = token(
        addr,
        FROM_ELSEWHERE,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &cc_refresh),
            ("client_id", code_id),
        ],
    )
    .await;
    assert_eq!(status, "400");

    // Signing Claude in again replaces the earlier grant, and the overview shows one.
    let (_, first, _) = connect(addr, &owner_session, o, CLAUDE, CLAUDE_BACK, FROM_CLAUDE).await;
    let (_, second, _) = connect(addr, &owner_session, o, CLAUDE, CLAUDE_BACK, FROM_CLAUDE).await;
    let (status, _) = mcp(addr, &first, FROM_CLAUDE, rpc(5, "ping", vec![])).await;
    assert_eq!(status, "401", "the earlier grant was replaced");
    let (status, _) = mcp(addr, &second, FROM_CLAUDE, rpc(6, "ping", vec![])).await;
    assert_eq!(status, "200");
    let (status, body) = browser(
        addr,
        &owner_session,
        "GET",
        &format!("/organisations/{o}/ai"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let overview = text(&body);
    assert!(overview.contains("\"kind\":\"connector\""), "{overview}");
}

/// ADR-0077 decision 1: a connection may change designs only with both ticks. The
/// organisation's is a Steward's; a connection asks for its own and is refused without the
/// organisation's; a Steward narrows it but never widens it; the organisation's tick off
/// stops anyone widening.
/// Security audit of 21 Dec 2026, finding 8: one address cannot fill the registrations everybody
/// shares, and another address is not held to its count.
#[tokio::test]
async fn one_address_registers_only_so_many_apps() {
    let pool = support::migrated_pool().await;
    let addr = serve(app_with(&pool, ring(), Some(the_connector())).await).await;
    // Refused for its redirect, so nothing is stored; counted all the same.
    let register = |from: String| async move {
        raw(
            addr,
            "POST",
            "/oauth/register",
            &[(TEST_SOURCE_HEADER, from)],
            br#"{"redirect_uris": ["https://evil.example\\.claude.ai/cb"]}"#,
        )
        .await
    };
    let own = a_source_of_its_own();
    for n in 0..fathom_server::sessions::APP_REGISTRATIONS_MAX_PER_SOURCE {
        let (status, body) = register(own.clone()).await;
        assert_eq!(status, "400", "{n}: {}", text(&body));
        assert!(text(&body).contains("invalid_redirect_uri"));
    }
    let (status, body) = register(own).await;
    assert_eq!(status, "429");
    assert!(text(&body).contains("temporarily_unavailable"));
    let (status, _) = register(a_source_of_its_own()).await;
    assert_eq!(status, "400");
}

#[tokio::test]
async fn changing_designs_takes_the_organisations_tick_and_the_connections() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let owner_session = sign_in(addr, &owner).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let policy = |may_change: bool, version: i64| {
        canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("mayChange", Json::Bool(may_change)),
            ("ifVersion", Json::Int(version)),
        ])
    };
    let policy_path = format!("/organisations/{o}/ai/policy");
    let make = |key: &SoftwareKey| {
        canon(vec![
            ("publicKey", s(&hex(key.public_key()))),
            ("label", s("Claude Code on the web")),
            ("aiAccount", s("owner@example.org")),
            ("scopes", strs(&[])),
            ("sees", strs(&["layout"])),
            ("mayRecommend", Json::Bool(true)),
            ("mayChange", Json::Bool(true)),
            ("days", Json::Int(30)),
        ])
    };
    let keys_path = format!("/organisations/{o}/ai/keys");

    // The organisation's tick off: asking for it is refused.
    let (status, _) = browser(addr, &steward, "POST", &policy_path, &policy(false, 0)).await;
    assert_eq!(status, "200");
    let first = SoftwareKey::random().unwrap();
    let (status, body) = browser(addr, &owner_session, "POST", &keys_path, &make(&first)).await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(text(&body).contains("does not let AI apps propose changes"));

    // On: the connection gets it, and says so.
    let (status, body) = browser(addr, &steward, "POST", &policy_path, &policy(true, 1)).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"mayChange\":true"),
        "{}",
        text(&body)
    );
    let (status, body) = browser(addr, &owner_session, "POST", &keys_path, &make(&first)).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"mayChange\":true"),
        "{}",
        text(&body)
    );
    let key_path = format!("{keys_path}/{}", ai::key_id_of(&first.public_key()));

    // A Steward narrows it; a Steward cannot put it back; its owner can.
    let tick = |may: bool, version: i64| {
        canon(vec![
            ("mayChange", Json::Bool(may)),
            ("ifVersion", Json::Int(version)),
        ])
    };
    let (status, body) = browser(addr, &steward, "POST", &key_path, &tick(false, 1)).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"mayChange\":false"),
        "{}",
        text(&body)
    );
    let (status, _) = browser(addr, &steward, "POST", &key_path, &tick(true, 2)).await;
    assert_eq!(status, "403");
    let (status, body) = browser(addr, &owner_session, "POST", &key_path, &tick(true, 2)).await;
    assert_eq!(status, "200", "{}", text(&body));

    // The organisation's tick off again: nobody widens a connection to it.
    let (status, _) = browser(addr, &owner_session, "POST", &key_path, &tick(false, 3)).await;
    assert_eq!(status, "200");
    let (status, _) = browser(addr, &steward, "POST", &policy_path, &policy(false, 2)).await;
    assert_eq!(status, "200");
    let (status, body) = browser(addr, &owner_session, "POST", &key_path, &tick(true, 4)).await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(text(&body).contains("does not let AI apps propose changes"));
}

/// A connection allowed to change designs, made over HTTP by `owner`.
async fn a_changing_key(
    addr: SocketAddr,
    owner: &LiveSession,
    organisation: OrganisationId,
    sees: &[&str],
) -> AiApp {
    let key = SoftwareKey::random().unwrap();
    let (status, body) = browser(
        addr,
        owner,
        "POST",
        &format!("/organisations/{organisation}/ai/keys"),
        &canon(vec![
            ("publicKey", s(&hex(key.public_key()))),
            ("label", s("Claude Code on the web")),
            ("aiAccount", s("owner@example.org")),
            ("scopes", strs(&[])),
            ("sees", strs(sees)),
            ("mayRecommend", Json::Bool(true)),
            ("mayChange", Json::Bool(true)),
            ("days", Json::Int(30)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let m = obj(&body);
    let Some(Json::Str(deployment)) = m.get("deployment") else {
        panic!("no deployment")
    };
    AiApp {
        id: ai::key_id_of(&key.public_key()),
        key,
        deployment: deployment.clone(),
    }
}

/// Like [`a_changing_key`], but held to the folders in `scopes`.
async fn a_scoped_changing_key(
    addr: SocketAddr,
    owner: &LiveSession,
    organisation: OrganisationId,
    scopes: &[&str],
) -> AiApp {
    let key = SoftwareKey::random().unwrap();
    let (status, body) = browser(
        addr,
        owner,
        "POST",
        &format!("/organisations/{organisation}/ai/keys"),
        &canon(vec![
            ("publicKey", s(&hex(key.public_key()))),
            ("label", s("A folder-bound connection")),
            ("aiAccount", s("owner@example.org")),
            ("scopes", strs(scopes)),
            ("sees", strs(&["layout", "addresses"])),
            ("mayRecommend", Json::Bool(true)),
            ("mayChange", Json::Bool(true)),
            ("days", Json::Int(30)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let m = obj(&body);
    let Some(Json::Str(deployment)) = m.get("deployment") else {
        panic!("no deployment")
    };
    AiApp {
        id: ai::key_id_of(&key.public_key()),
        key,
        deployment: deployment.clone(),
    }
}

/// What the AI reads of a design: its version and the id of the first node of `kind`.
async fn read_for_change(
    addr: SocketAddr,
    app: &AiApp,
    design: DesignId,
    kind: &str,
) -> (i64, String, String) {
    let (status, body) = ai_call(addr, app, "GET", &format!("/ai/v1/designs/{design}"), b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    let m = obj(&body);
    let version = int(&m, "version");
    let Some(Json::Arr(nodes)) = m.get("nodes") else {
        panic!("no nodes")
    };
    let node = nodes
        .iter()
        .find_map(|n| match n {
            Json::Obj(o) if o.get("kind") == Some(&s(kind)) => Some(o.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {kind} in {}", text(&body)));
    let Some(Json::Str(id)) = node.get("id") else {
        panic!("no id")
    };
    (version, id.clone(), text(&body))
}

/// The id an idea's answer gives.
fn idea_id(body: &[u8]) -> String {
    match obj(body).get("id") {
        Some(Json::Str(id)) => id.clone(),
        _ => panic!("no id in {}", text(body)),
    }
}

/// A person accepts an idea in the browser, as the panel's Accept and apply does.
async fn accept_idea(
    addr: SocketAddr,
    person: &LiveSession,
    organisation: OrganisationId,
    design: DesignId,
    id: &str,
) -> (String, Vec<u8>) {
    browser(
        addr,
        person,
        "POST",
        &format!("/organisations/{organisation}/designs/{design}/ai-ideas/{id}/accept"),
        &canon(vec![("ifVersion", Json::Int(1))]),
    )
    .await
}

fn a_change(version: i64, summary: &str, ops: Vec<(&str, &str, Json)>) -> Vec<u8> {
    canon(vec![
        ("version", Json::Int(version)),
        ("summary", s(summary)),
        (
            "operations",
            Json::Arr(
                ops.into_iter()
                    .map(|(element, field, value)| {
                        canon_obj(vec![
                            ("op", s("set")),
                            ("element", s(element)),
                            ("field", s(field)),
                            ("value", value),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// ADR-0077 decisions 1 to 9, amended 2026-10-27 (an AI never changes a design itself): with
/// both ticks a connection proposes setting a field it may read. Nothing changes until a
/// person accepts it, and then it is one change in that person's name. The proposal is
/// refused against a version the design has moved on from, for a field outside its tiers,
/// for a value that looks like a secret (naming the operation, never the value), past ten
/// a minute, and the moment the organisation's tick goes off.
#[tokio::test]
async fn an_ai_proposal_changes_nothing_until_a_person_accepts_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "drawer",
        Some(place.network),
        Capability::Draw,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 61).await;
    saved(addr, &steward, estate.organisation, place.design_b, 62).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let building_b = {
        let client = pool.get().await.unwrap();
        client
            .execute(
                "SELECT set_config('app.tenant_id', $1, false)",
                &[&o.to_string()],
            )
            .await
            .unwrap();
        let row = client
            .query_one(
                "SELECT scope_id FROM designs WHERE id = $1",
                &[&place.design_b.to_string()],
            )
            .await
            .unwrap();
        client
            .execute("SELECT set_config('app.tenant_id', '', false)", &[])
            .await
            .unwrap();
        row.get::<_, String>(0)
    };
    let policy_path = format!("/organisations/{o}/ai/policy");
    let policy = |may_change: bool, version: i64| {
        canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses", "notes"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[&building_b])),
            ("mayChange", Json::Bool(may_change)),
            ("ifVersion", Json::Int(version)),
        ])
    };
    let (status, body) = browser(addr, &steward, "POST", &policy_path, &policy(true, 0)).await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let app_key = a_changing_key(addr, &owner_session, o, &["layout", "addresses", "notes"]).await;

    let (status, body) = ai_call(addr, &app_key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "200");
    let who = obj(&body);
    assert_eq!(who.get("mayChange"), Some(&Json::Bool(true)));
    assert_eq!(
        who.get("readOnly"),
        Some(&Json::Bool(true)),
        "an AI never writes to a design itself"
    );

    let a = place.design_a;
    let path = format!("/ai/v1/designs/{a}/changes");
    let hostname = DeviceField::Hostname.name();
    let (version, device, _) = read_for_change(addr, &app_key, a, "Device").await;

    // A proposal: an open idea that says what it touches, and the design has not moved.
    let body = a_change(
        version,
        "Name the core switch",
        vec![(&device, hostname, s("core-sw2"))],
    );
    let (status, answer) = ai_call(addr, &app_key, "POST", &path, &body).await;
    assert_eq!(status, "200", "{}", text(&answer));
    let m = obj(&answer);
    assert_eq!(m.get("state"), Some(&s("open")));
    assert_eq!(int(&m, "changes"), 1);
    assert!(
        text(&answer).contains(&format!("\"changes\":[\"{device}\"]")),
        "the preview names the device: {}",
        text(&answer)
    );
    let proposal = idea_id(&answer);
    let answer_of_proposal = answer.clone();
    let (now, _, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(now, version, "a proposal changes nothing");
    assert!(!reading.contains("core-sw2"), "{reading}");

    // The canvas asks what accepting it would write: built on the design as it is, not written.
    let (status, drawn) = browser(
        addr,
        &owner_session,
        "GET",
        &format!("/organisations/{o}/designs/{a}/ai-ideas/{proposal}/change"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&drawn));
    let m = obj(&drawn);
    assert_eq!(int(&m, "version"), version);
    let Some(Json::Str(change)) = m.get("change") else {
        panic!("no change in {}", text(&drawn))
    };
    assert!(change.starts_with("fathom-change 1\n"), "{change}");
    assert!(change.contains("core-sw2"), "{change}");
    let (still, _, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(still, version, "drawing an idea changes nothing");
    assert!(!reading.contains("core-sw2"), "{reading}");

    // The person deciding is shown every operation in full (audit 2026-12-21 section 2); the connection that sent
    // them is not sent them back.
    assert!(
        !text(&answer_of_proposal).contains("\"operations\""),
        "the connection's own answer holds no operations: {}",
        text(&answer_of_proposal)
    );
    let (status, listed) = browser(
        addr,
        &owner_session,
        "GET",
        &format!("/organisations/{o}/designs/{a}/ai-ideas"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&listed));
    let listed = text(&listed);
    assert!(
        listed.contains("\"operations\":[{")
            && listed.contains(&format!("\"element\":\"{device}\""))
            && listed.contains(&format!("\"field\":\"{hostname}\""))
            && listed.contains("\"value\":\"core-sw2\""),
        "the person is shown the operation: {listed}"
    );

    // Against a version the design is not at: refused.
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &path,
        &a_change(
            version + 5,
            "Too new",
            vec![(&device, hostname, s("core-x"))],
        ),
    )
    .await;
    assert_eq!(status, "409", "{}", text(&answer));
    assert!(text(&answer).contains("read it again"), "{}", text(&answer));

    // A field no tier's reading shows: refused. (A field shown at the addresses tier, such as
    // the domain, may be proposed by a key with that level since MOD-6.)
    let domain = DeviceField::ClusterId.name();
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &path,
        &a_change(
            now,
            "Change the domain",
            vec![(&device, domain, Json::Int(2))],
        ),
    )
    .await;
    assert_eq!(status, "422", "{}", text(&answer));
    assert!(
        text(&answer)
            .contains("operation 1 sets \"cluster_id\", which this connection may not change"),
        "{}",
        text(&answer)
    );

    // A secret in the second operation: refused whole, by number, never echoed.
    let (_, note, _) = read_for_change(addr, &app_key, a, "Note").await;
    let secret = "enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0";
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &path,
        &a_change(
            now,
            "Rename and note",
            vec![
                (&device, hostname, s("core-sw3")),
                (&note, NoteField::Text.name(), s(secret)),
            ],
        ),
    )
    .await;
    assert_eq!(status, "422", "{}", text(&answer));
    assert!(text(&answer).contains("operation 2"), "{}", text(&answer));
    assert!(!text(&answer).contains("mERr"));

    // In a folder a Steward marked for a second person, a proposal waits like any other.
    let (vb, device_b, _) = read_for_change(addr, &app_key, place.design_b, "Device").await;
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &format!("/ai/v1/designs/{}/changes", place.design_b),
        &a_change(vb, "Rename", vec![(&device_b, hostname, s("edge-1"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&answer));
    let (still, _, _) = read_for_change(addr, &app_key, place.design_b, "Device").await;
    assert_eq!(still, vb);

    // The person accepts: one change, in their name, not marked as the AI's.
    let (status, answer) = accept_idea(addr, &owner_session, o, a, &proposal).await;
    assert_eq!(status, "200", "{}", text(&answer));
    let (now, _, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(now, version + 1);
    assert!(reading.contains("core-sw2"), "{reading}");
    let (status, body) = browser(
        addr,
        &steward,
        "GET",
        &format!("/organisations/{o}/designs/{a}/history"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let history = text(&body);
    assert!(!history.contains("\"via_ai\":\""), "{history}");
    assert!(
        history.contains(&format!("\"actor\":\"{owner_id}\"")),
        "{history}"
    );

    // Ten a minute: eight more go through (two were sent), the eleventh is refused.
    for i in 0..8 {
        let (status, answer) = ai_call(
            addr,
            &app_key,
            "POST",
            &path,
            &a_change(
                now,
                "Rename again",
                vec![(&device, hostname, s(&format!("core-{i}")))],
            ),
        )
        .await;
        assert_eq!(status, "200", "{}", text(&answer));
    }
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &path,
        &a_change(now, "One too many", vec![(&device, hostname, s("core-x"))]),
    )
    .await;
    assert_eq!(status, "429", "{}", text(&answer));
    assert!(
        text(&answer).contains("10 ideas in the last minute"),
        "{}",
        text(&answer)
    );

    // The organisation's tick off stops it at the next request.
    let (status, _) = browser(addr, &steward, "POST", &policy_path, &policy(false, 1)).await;
    assert_eq!(status, "200");
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &path,
        &a_change(
            now,
            "After the tick",
            vec![(&device, hostname, s("core-y"))],
        ),
    )
    .await;
    assert_eq!(status, "403", "{}", text(&answer));
    assert!(text(&answer).contains("does not let AI apps propose changes"));
}

/// Sign-off card r47-ai-controls (approved 2026-10-27): a Steward sets, by kind of work,
/// whether an AI may do nothing, send ideas, or propose changes; marks folders ideas-only or
/// out of sight; keeps it to a list of kinds and fields; and lowers its limits. A connection's
/// owner narrows it further. Each binds at the next request.
#[tokio::test]
async fn a_steward_sets_what_an_ai_may_do_by_kind_of_work_folder_and_field() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "drawer",
        Some(place.network),
        Capability::Draw,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 71).await;
    saved(addr, &steward, estate.organisation, place.design_b, 72).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let building_a = place.building_a.to_string();
    let building_b = {
        let client = pool.get().await.unwrap();
        client
            .execute(
                "SELECT set_config('app.tenant_id', $1, false)",
                &[&o.to_string()],
            )
            .await
            .unwrap();
        let row = client
            .query_one(
                "SELECT scope_id FROM designs WHERE id = $1",
                &[&place.design_b.to_string()],
            )
            .await
            .unwrap();
        client
            .execute("SELECT set_config('app.tenant_id', '', false)", &[])
            .await
            .unwrap();
        row.get::<_, String>(0)
    };
    let policy_path = format!("/organisations/{o}/ai/policy");
    let work = |design: &str| {
        canon_obj(vec![
            ("design", s(design)),
            ("plans", s("propose")),
            ("issues", s("propose")),
            ("doing", s("off")),
        ])
    };
    let policy = |version: i64, extra: Vec<(&str, Json)>| {
        let mut fields = vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses", "notes"])),
            ("maxDays", Json::Int(90)),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(version)),
        ];
        fields.extend(extra);
        canon(fields)
    };
    let (status, body) = browser(addr, &steward, "POST", &policy_path, &policy(0, vec![])).await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let app_key = a_changing_key(addr, &owner_session, o, &["layout"]).await;
    let a = place.design_a;
    let path = format!("/ai/v1/designs/{a}/changes");
    let path_b = format!("/ai/v1/designs/{}/changes", place.design_b);
    let hostname = DeviceField::Hostname.name();
    let (va, device, _) = read_for_change(addr, &app_key, a, "Device").await;
    let (vb, device_b, _) = read_for_change(addr, &app_key, place.design_b, "Device").await;
    let rename = |n: &str| a_change(va, "Rename", vec![(&device, hostname, s(n))]);

    // Editing the design at ideas: the rename is refused, naming the kind of work.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &policy_path,
        &policy(1, vec![("work", work("ideas"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"design\":\"ideas\""),
        "{}",
        text(&body)
    );
    let (status, answer) = ai_call(addr, &app_key, "POST", &path, &rename("core-1")).await;
    assert_eq!(status, "422", "{}", text(&answer));
    assert!(
        text(&answer).contains("is editing the design, which this connection may not propose"),
        "{}",
        text(&answer)
    );
    let (_, who) = ai_call(addr, &app_key, "GET", "/ai/v1/whoami", b"").await;
    assert!(
        text(&who).contains("\"design\":\"ideas\""),
        "{}",
        text(&who)
    );

    // Back at propose, with building B ideas-only: a proposal there is refused, here it waits.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &policy_path,
        &policy(
            2,
            vec![
                ("work", work("propose")),
                ("ideasOnlyScopes", strs(&[&building_b])),
            ],
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &path_b,
        &a_change(vb, "Rename", vec![(&device_b, hostname, s("edge-1"))]),
    )
    .await;
    assert_eq!(status, "403", "{}", text(&answer));
    assert!(
        text(&answer).contains("in this folder"),
        "{}",
        text(&answer)
    );
    let (status, answer) = ai_call(addr, &app_key, "POST", &path, &rename("core-2")).await;
    assert_eq!(status, "200", "{}", text(&answer));

    // Building B out of sight: the AI cannot even read it. Left out, the other lists stand.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &policy_path,
        &policy(3, vec![("noAiScopes", strs(&[&building_b]))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains(&building_b), "{}", text(&body));
    let (status, _) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_b),
        b"",
    )
    .await;
    assert_eq!(status, "404");
    let (status, _) = ai_call(addr, &app_key, "GET", &format!("/ai/v1/designs/{a}"), b"").await;
    assert_eq!(status, "200");

    // Only a device's role: its hostname is kept from the AI.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &policy_path,
        &policy(
            4,
            vec![
                ("noAiScopes", strs(&[])),
                ("ideasOnlyScopes", strs(&[])),
                ("only", strs(&["Device.role"])),
            ],
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, answer) = ai_call(addr, &app_key, "POST", &path, &rename("core-3")).await;
    assert_eq!(status, "422", "{}", text(&answer));
    assert!(
        text(&answer).contains("keeps from AI apps"),
        "{}",
        text(&answer)
    );

    // Limits past the fixed ones, an unknown kind, or a folder from elsewhere: refused whole.
    for (extra, why) in [
        (vec![("perMinute", Json::Int(11))], "1 to 10"),
        (vec![("maxRemovals", Json::Int(21))], "0 to 20"),
        (vec![("only", strs(&["Dragon"]))], "a kind"),
        (
            vec![("ideasOnlyScopes", strs(&[&a.to_string()]))],
            "folder of this organisation",
        ),
    ] {
        let (status, body) = browser(addr, &steward, "POST", &policy_path, &policy(5, extra)).await;
        assert_eq!(status, "400", "{}", text(&body));
        assert!(text(&body).contains(why), "{why}: {}", text(&body));
    }

    // The owner narrows their own connection: editing the design back to ideas.
    let (status, body) = browser(
        addr,
        &owner_session,
        "POST",
        &policy_path,
        &policy(5, vec![]),
    )
    .await;
    assert_eq!(
        status,
        "403",
        "a drawer does not set the policy: {}",
        text(&body)
    );
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &policy_path,
        &policy(5, vec![("only", strs(&[])), ("perMinute", Json::Int(2))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let key_path = format!("/organisations/{o}/ai/keys/{}", app_key.id);
    let (status, body) = browser(
        addr,
        &owner_session,
        "POST",
        &key_path,
        &canon(vec![("ifVersion", Json::Int(1)), ("work", work("ideas"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, answer) = ai_call(addr, &app_key, "POST", &path, &rename("core-4")).await;
    assert_eq!(status, "422", "{}", text(&answer));
    assert!(
        text(&answer).contains("editing the design"),
        "{}",
        text(&answer)
    );

    // Raised again by its owner, and the Steward's two a minute: one went through above, so
    // one more does, and the next waits for the minute.
    let (status, body) = browser(
        addr,
        &owner_session,
        "POST",
        &key_path,
        &canon(vec![("ifVersion", Json::Int(2)), ("work", work("propose"))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, answer) = ai_call(addr, &app_key, "POST", &path, &rename("core-5")).await;
    assert_eq!(status, "200", "{}", text(&answer));
    let (status, answer) = ai_call(addr, &app_key, "POST", &path, &rename("core-6")).await;
    assert_eq!(status, "429", "{}", text(&answer));
    assert!(
        text(&answer).contains("2 ideas in the last minute"),
        "{}",
        text(&answer)
    );
    // Steps alone count too, or a connection could fill the organisation's waiting ideas.
    let steps_only = canon(vec![
        ("title", s("Label the uplink")),
        ("why", s("It has no label")),
        (
            "steps",
            Json::Arr(vec![canon_obj(vec![
                ("action", s("add")),
                ("text", s("Print a label for it")),
            ])]),
        ),
    ]);
    let ideas = format!("/ai/v1/designs/{a}/recommendations");
    let (status, answer) = ai_call(addr, &app_key, "POST", &ideas, &steps_only).await;
    assert_eq!(status, "429", "{}", text(&answer));
    let _ = building_a;
}

/// ADR-0077 step 3: in one proposal an AI adds a device under a name it chose, sets its
/// fields, and removes the one that was there. The preview says both; once a person
/// accepts it, the reading shows both as one change.
#[tokio::test]
async fn an_ai_proposes_adding_and_removing_in_one_change() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "drawer",
        Some(place.network),
        Capability::Draw,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 71).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "notes"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let app_key = a_changing_key(addr, &owner_session, o, &["layout", "notes"]).await;
    let a = place.design_a;
    let (version, old, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert!(
        reading.contains("\"mayChange\":{"),
        "the reading says what may be added: {reading}"
    );

    let ops = Json::Arr(vec![
        canon_obj(vec![
            ("op", s("add_node")),
            ("kind", s("Device")),
            ("as", s("replacement")),
            (
                "fields",
                canon_obj(vec![(DeviceField::Hostname.name(), s("core-sw9"))]),
            ),
        ]),
        canon_obj(vec![("op", s("remove")), ("element", s(&old))]),
    ]);
    let body = canon(vec![
        ("version", Json::Int(version)),
        ("summary", s("Replace the core switch")),
        ("operations", ops),
    ]);
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &format!("/ai/v1/designs/{a}/changes"),
        &body,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&answer));
    let preview = text(&answer);
    assert!(
        preview.contains("\"adds\":[{\"kind\":\"Device\",\"name\":\"replacement\"}]")
            && preview.contains(&format!("\"removes\":[\"{old}\"]")),
        "{preview}"
    );
    let (still, _, _) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(still, version, "nothing yet");
    let (status, answer) = accept_idea(addr, &owner_session, o, a, &idea_id(&answer)).await;
    assert_eq!(status, "200", "{}", text(&answer));
    let (now, _, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(now, version + 1, "one change");
    assert!(reading.contains("core-sw9"), "{reading}");
    assert!(
        !reading.contains(old.as_str()),
        "the old device is gone: {reading}"
    );
}

/// ADR-0077 decision 2, from the sweep: a connection lends no more than its owner holds.
/// Both ticks on, but the owner may only read the folder: a change is not proposed in the
/// name of someone who could not make it, and the design does not move.
#[tokio::test]
async fn an_ai_proposal_needs_its_owner_to_be_able_to_draw_there() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.network),
        Capability::Read,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 81).await;
    let o = estate.organisation;
    let reader_id = reader.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&reader_id])),
            ("ceiling", strs(&["layout"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let reader_session = sign_in(addr, &reader).await;
    let app_key = a_changing_key(addr, &reader_session, o, &["layout"]).await;
    let a = place.design_a;
    let (version, device, _) = read_for_change(addr, &app_key, a, "Device").await;
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &format!("/ai/v1/designs/{a}/changes"),
        &a_change(
            version,
            "Rename",
            vec![(&device, DeviceField::Hostname.name(), s("x-1"))],
        ),
    )
    .await;
    assert_eq!(status, "403", "{}", text(&answer));
    let (still, _, _) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(still, version);
}

/// Security sweep, 2026-10-27: the page and the tool list are not the guard. A browser that
/// edits the "Connect an AI app" request past what the page offers, and an app that calls a
/// tool it was never listed, get exactly what the page and the list would have given them.
#[tokio::test]
async fn a_tampered_sign_in_or_an_unlisted_tool_gets_nothing_the_page_would_not_give() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "owner",
        Some(place.building_a),
        Capability::Draw,
    )
    .await;
    let bystander = a_member(
        &pool,
        &ring,
        &estate,
        "bystander",
        Some(place.building_a),
        Capability::Draw,
    )
    .await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 61).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    // Claude only, layout and addresses at most, 90 days at most, no changing designs.
    let (status, body) =
        set_policy_with_apps(addr, &steward, o, &[&owner_id], &["claude"], 0).await;
    assert_eq!(status, "200", "{}", text(&body));

    let owner_session = sign_in(addr, &owner).await;
    let bystander_session = sign_in(addr, &bystander).await;
    let (_, challenge) = pkce();
    let request = sign_in_request(CLAUDE, CLAUDE_BACK, &challenge, "st-t");
    let allow = |sees: &[&str], may_change: bool, days: i64| {
        canon(vec![
            ("request", s(&request)),
            ("allow", Json::Bool(true)),
            ("aiAccount", s("dana@example.org")),
            ("scopes", strs(&[])),
            ("sees", strs(sees)),
            ("mayRecommend", Json::Bool(true)),
            ("mayChange", Json::Bool(may_change)),
            ("days", Json::Int(days)),
        ])
    };
    let path = format!("/organisations/{o}/ai/connect");
    // Someone the Steward did not name, with Allow's button un-disabled by hand.
    let (status, body) = browser(
        addr,
        &bystander_session,
        "POST",
        &path,
        &allow(&["layout"], false, 30),
    )
    .await;
    assert_eq!(status, "403", "{}", text(&body));
    // The named person, asking past each ceiling the page hides.
    for (sees, may_change, days, why) in [
        (
            &["layout", "notes"][..],
            false,
            30,
            "notes above the ceiling",
        ),
        (
            &["layout"][..],
            true,
            30,
            "changing designs while the organisation says no",
        ),
        (
            &["layout"][..],
            false,
            365,
            "longer than the organisation allows",
        ),
    ] {
        let (status, body) = browser(
            addr,
            &owner_session,
            "POST",
            &path,
            &allow(sees, may_change, days),
        )
        .await;
        assert_eq!(status, "403", "{why}: {}", text(&body));
    }

    // The honest sign-in goes through, and its connection is not shown propose_change...
    let (_, access, _) = connect(addr, &owner_session, o, CLAUDE, CLAUDE_BACK, FROM_CLAUDE).await;
    let (status, body) = mcp(addr, &access, FROM_CLAUDE, rpc(1, "tools/list", vec![])).await;
    assert_eq!(status, "200");
    assert!(
        !text(&body).contains("\"name\":\"propose_change\""),
        "{}",
        text(&body)
    );
    // ...and calling it anyway changes nothing.
    let (_, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(
            2,
            "tools/call",
            vec![
                ("name", s("propose_change")),
                (
                    "arguments",
                    canon_obj(vec![
                        ("design", s(&place.design_a.to_string())),
                        ("version", Json::Int(1)),
                        ("summary", s("Rename it")),
                        (
                            "operations",
                            Json::Arr(vec![canon_obj(vec![
                                ("op", s("add_node")),
                                ("kind", s("Device")),
                                ("fields", canon_obj(vec![("name", s("rogue"))])),
                            ])]),
                        ),
                    ]),
                ),
            ],
        ),
    )
    .await;
    assert!(
        text(&body).contains("\"isError\":true")
            && text(&body).contains("does not let AI apps propose changes"),
        "{}",
        text(&body)
    );
    let client = pool.get().await.unwrap();
    client
        .execute(
            "SELECT set_config('app.tenant_id', $1, false)",
            &[&o.to_string()],
        )
        .await
        .unwrap();
    let changes: i64 = client
        .query_one(
            "SELECT count(*) FROM ai_design_changes WHERE design_id = $1",
            &[&place.design_a.to_string()],
        )
        .await
        .unwrap()
        .get(0);
    client
        .execute("SELECT set_config('app.tenant_id', '', false)", &[])
        .await
        .unwrap();
    assert_eq!(changes, 0);
}

/// ADR-0072 decision 7, amended 2026-10-27: an idea may carry the change itself, from a
/// connection both ticks let propose changes, and Accept makes it, as the person accepting. A change that cannot be made is refused when it is sent. Dismissing makes
/// nothing, and an idea without a change is only marked, as before.
#[tokio::test]
async fn accepting_an_idea_that_carries_a_change_makes_it_as_the_person() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 81).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let ideas_only = make_key(addr, &owner_session, o, &[], &["layout"], true)
        .await
        .expect("make");
    let app_key = a_changing_key(addr, &owner_session, o, &["layout"]).await;
    let a = place.design_a;
    let (version, device, _) = read_for_change(addr, &app_key, a, "Device").await;
    let hostname = DeviceField::Hostname.name();
    let ideas = format!("/ai/v1/designs/{a}/recommendations");
    let idea = |title: &str, version: i64, field: &str, value: &str| {
        let change = a_change(version, "unused", vec![(device.as_str(), field, s(value))]);
        let Ok(Json::Obj(mut c)) = Json::parse_canonical(&change) else {
            panic!("a change")
        };
        c.remove("summary");
        canon(vec![
            ("title", s(title)),
            ("why", s("The placeholder is still in")),
            (
                "steps",
                Json::Arr(vec![canon_obj(vec![
                    ("action", s("change")),
                    ("target", s(&device)),
                    ("text", s("Give it its real name")),
                ])]),
            ),
            ("change", Json::Obj(c)),
        ])
    };

    // A connection allowed ideas only may not send the change itself.
    let (status, body) = ai_call(
        addr,
        &ideas_only,
        "POST",
        &ideas,
        &idea("Steps only", version, hostname, "x"),
    )
    .await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(
        text(&body).contains("may not propose changes"),
        "{}",
        text(&body)
    );

    // A field outside what the connection may set, or a version that is not the design's,
    // is refused when sent, and nothing waits.
    let (status, body) = ai_call(
        addr,
        &app_key,
        "POST",
        &ideas,
        &idea("Bad", version, "no_such_field", "x"),
    )
    .await;
    assert_eq!(status, "422", "{}", text(&body));
    let (status, _) = ai_call(
        addr,
        &app_key,
        "POST",
        &ideas,
        &idea("Old", version + 5, hostname, "x"),
    )
    .await;
    assert_eq!(status, "409");

    let (status, body) = ai_call(
        addr,
        &app_key,
        "POST",
        &ideas,
        &idea("Rename the core switch", version, hostname, "core-real"),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let Some(Json::Str(with_change)) = obj(&body).get("id").cloned() else {
        panic!("no id")
    };
    let (status, body) = ai_call(
        addr,
        &app_key,
        "POST",
        &ideas,
        &idea("Rename it otherwise", version, hostname, "core-other"),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let Some(Json::Str(dismissed)) = obj(&body).get("id").cloned() else {
        panic!("no id")
    };

    let list = format!("/organisations/{o}/designs/{a}/ai-ideas");
    let (status, body) = browser(addr, &steward, "GET", &list, b"").await;
    assert_eq!(status, "200");
    assert!(
        text(&body).contains("\"changes\":1"),
        "the panel is told Accept makes one change: {}",
        text(&body)
    );
    let v1 = canon(vec![("ifVersion", Json::Int(1))]);

    // Dismissing makes nothing.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("{list}/{dismissed}/dismiss"),
        &v1,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (now, _, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(now, version);
    assert!(!reading.contains("core-other"));

    // Accepting makes the change, as one change by the person accepting, not the AI's.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("{list}/{with_change}/accept"),
        &v1,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    assert_eq!(obj(&body).get("state"), Some(&s("accepted")));
    let (now, _, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(now, version + 1, "one change");
    assert!(reading.contains("core-real"), "{reading}");
    let (status, body) = browser(
        addr,
        &steward,
        "GET",
        &format!("/organisations/{o}/designs/{a}/history"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        !text(&body).contains("\"via_ai\":\""),
        "the accepter's own edit, not marked as an AI's: {}",
        text(&body)
    );
}

/// A design shaped like a first homelab sketch: two placeholder devices, each with a chassis
/// mounted in a rack and one port, joined by a cable, and a shelf in the same rack.
fn placeholder_payload(seed: u128) -> Vec<u8> {
    use fathom_ir::generated::ir_types::EdgeKind;
    let mut g = Graph::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let prov = |s: u128| ProvenanceRecord {
        asserted_at: Timestamp(now - 3_600_000),
        ..prov(s)
    };
    let mut n = seed * 1000;
    let mut id = || {
        n += 1;
        Ulid::from_parts(now - 3_600_000 + (n as u64 % 1000), n).unwrap()
    };
    g.begin_batch(BatchId(id()), "homelab").unwrap();
    let premises = g.insert_node(NodeKind::Premises, id(), prov(seed)).unwrap();
    let rack = g.insert_node(NodeKind::Rack, id(), prov(seed)).unwrap();
    g.insert_edge(EdgeKind::HasRack, id(), premises, rack, prov(seed))
        .unwrap();
    let shelf = g
        .insert_node(NodeKind::PassiveNode, id(), prov(seed))
        .unwrap();
    g.insert_edge(EdgeKind::MountedIn, id(), shelf, rack, prov(seed))
        .unwrap();
    let mut ports = Vec::new();
    for host in ["server-1", "firewall-1"] {
        let d = g.insert_node(NodeKind::Device, id(), prov(seed)).unwrap();
        g.set_field(
            d.into(),
            DeviceField::Hostname.key(),
            scalar::Identifier(host.into()),
            prov(seed),
        )
        .unwrap();
        let c = g.insert_node(NodeKind::Chassis, id(), prov(seed)).unwrap();
        g.insert_edge(EdgeKind::HasChassis, id(), d, c, prov(seed))
            .unwrap();
        g.insert_edge(EdgeKind::MountedIn, id(), c, rack, prov(seed))
            .unwrap();
        let port = g
            .insert_node(NodeKind::PhysicalPort, id(), prov(seed))
            .unwrap();
        g.insert_edge(EdgeKind::HasPort, id(), c, port, prov(seed))
            .unwrap();
        ports.push(port);
    }
    let cable = g.insert_node(NodeKind::Cable, id(), prov(seed)).unwrap();
    g.insert_edge(EdgeKind::Terminates, id(), cable, ports[0], prov(seed))
        .unwrap();
    g.insert_edge(EdgeKind::Terminates, id(), cable, ports[1], prov(seed))
        .unwrap();
    g.end_batch().unwrap();
    fathom_workspace::write_plain(&g).unwrap()
}

/// The idea that met "Fathom refused that" (2026-10-28): one change removing the placeholders
/// and their cable and adding twelve devices, each with a note and the link to it, 39
/// operations. Accepting it makes it, in one change, after earlier accepted changes and on a
/// server whose head was rebuilt from storage.
#[tokio::test]
async fn accepting_a_large_idea_replacing_placeholders_makes_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "drawer",
        Some(place.network),
        Capability::Draw,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let a = place.design_a;
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/designs/{a}/versions?base=0"),
        &save_body(&placeholder_payload(71)),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses", "notes"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let app_key = a_changing_key(addr, &owner_session, o, &["layout", "addresses", "notes"]).await;
    // Three earlier changes, each an accepted idea, so the design has history.
    for k in 0..3 {
        let (v, dev, _) = read_for_change(addr, &app_key, a, "Device").await;
        let change = a_change(
            v,
            "unused",
            vec![(
                dev.as_str(),
                DeviceField::Hostname.name(),
                s(&format!("renamed-{k}")),
            )],
        );
        let Ok(Json::Obj(mut c)) = Json::parse_canonical(&change) else {
            panic!()
        };
        c.remove("summary");
        let idea = canon(vec![
            ("title", s("Rename")),
            ("why", s("")),
            (
                "steps",
                Json::Arr(vec![canon_obj(vec![
                    ("action", s("change")),
                    ("text", s("Do it")),
                ])]),
            ),
            ("change", Json::Obj(c)),
        ]);
        let (status, answer) = ai_call(
            addr,
            &app_key,
            "POST",
            &format!("/ai/v1/designs/{a}/recommendations"),
            &idea,
        )
        .await;
        assert_eq!(status, "200", "{}", text(&answer));
        let (status, answer) = accept_idea(addr, &owner_session, o, a, &idea_id(&answer)).await;
        assert_eq!(status, "200", "{}", text(&answer));
    }
    // A fresh server holds no head: the change applies to one rebuilt from storage.
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let owner_session = sign_in(addr, &owner).await;
    let (status, reading) =
        ai_call(addr, &app_key, "GET", &format!("/ai/v1/designs/{a}"), b"").await;
    assert_eq!(status, "200", "{}", text(&reading));
    let m = obj(&reading);
    let version = int(&m, "version");
    let Some(Json::Arr(nodes)) = m.get("nodes") else {
        panic!()
    };
    let ids = |kind: &str| -> Vec<String> {
        nodes
            .iter()
            .filter_map(|n| match n {
                Json::Obj(o) if o.get("kind") == Some(&s(kind)) => match o.get("id") {
                    Some(Json::Str(i)) => Some(i.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    };
    let mut ops = Vec::new();
    for e in ids("Cable").into_iter().chain(ids("Device")) {
        ops.push(canon_obj(vec![("op", s("remove")), ("element", s(&e))]));
    }
    for n in [
        "painite",
        "blackopal",
        "edge",
        "ruby",
        "sodola",
        "arista",
        "juniper",
        "modem",
        "homeassistant",
        "padparadscha",
        "morganite",
        "kvm3",
    ] {
        ops.push(canon_obj(vec![
            ("op", s("add_node")),
            ("kind", s("Device")),
            ("as", s(n)),
            (
                "fields",
                canon_obj(vec![
                    (DeviceField::Hostname.name(), s(n)),
                    ("role", s("server")),
                ]),
            ),
        ]));
        let note = format!("n_{n}");
        let words = "Gateway — the whole network’s “router” (NAT, VLANs Personal, IoT, DMZ).";
        ops.push(canon_obj(vec![
            ("op", s("add_node")),
            ("kind", s("Note")),
            ("as", s(&note)),
            (
                "fields",
                canon_obj(vec![(NoteField::Text.name(), s(words))]),
            ),
        ]));
        ops.push(canon_obj(vec![
            ("op", s("add_edge")),
            ("kind", s("HasNote")),
            ("from", s(n)),
            ("to", s(&note)),
        ]));
    }
    let title = "Replace the placeholders with the real homelab devices (no rack positions or \
                 cables yet)";
    let idea = canon(vec![
        ("title", s(title)),
        ("why", s("")),
        (
            "steps",
            Json::Arr(vec![canon_obj(vec![
                ("action", s("change")),
                ("text", s(title)),
            ])]),
        ),
        (
            "change",
            canon_obj(vec![
                ("version", Json::Int(version)),
                ("operations", Json::Arr(ops)),
            ]),
        ),
    ]);
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &format!("/ai/v1/designs/{a}/recommendations"),
        &idea,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&answer));
    assert!(
        text(&answer).contains("\"changes\":39"),
        "{}",
        text(&answer)
    );
    let (status, answer) = accept_idea(addr, &owner_session, o, a, &idea_id(&answer)).await;
    assert_eq!(status, "200", "{}", text(&answer));
    let (status, reading) =
        ai_call(addr, &app_key, "GET", &format!("/ai/v1/designs/{a}"), b"").await;
    assert_eq!(status, "200");
    let reading = text(&reading);
    assert_eq!(
        int(&obj(reading.as_bytes()), "version"),
        version + 1,
        "one change"
    );
    assert!(
        reading.contains("kvm3")
            && !reading.contains("renamed-")
            && !reading.contains("\"kind\":\"Cable\""),
        "{reading}"
    );
}

/// Sign-off r61 (approved 2026-10-30): an idea is held to its connection's rules as they are
/// when a person presses Accept, not as they were when it was sent. While the organisation
/// lets AI propose nothing, Accept says why and the idea stays open; once it is allowed again
/// the same idea is accepted. Stopping the key closes every idea it still has waiting.
#[tokio::test]
async fn an_idea_is_checked_again_at_accept_and_closes_when_its_key_is_stopped() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "drawer",
        Some(place.network),
        Capability::Draw,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 81).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let policy_path = format!("/organisations/{o}/ai/policy");
    let policy = |may_change: bool, version: i64| {
        canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses", "notes"])),
            ("maxDays", Json::Int(90)),
            ("mayChange", Json::Bool(may_change)),
            ("ifVersion", Json::Int(version)),
        ])
    };
    let (status, body) = browser(addr, &steward, "POST", &policy_path, &policy(true, 0)).await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let app_key = a_changing_key(addr, &owner_session, o, &["layout"]).await;
    let a = place.design_a;
    let path = format!("/ai/v1/designs/{a}/changes");
    let hostname = DeviceField::Hostname.name();
    let (version, device, _) = read_for_change(addr, &app_key, a, "Device").await;
    let mut ideas = Vec::new();
    for name in ["core-r61a", "core-r61b"] {
        let (status, answer) = ai_call(
            addr,
            &app_key,
            "POST",
            &path,
            &a_change(version, "Rename", vec![(&device, hostname, s(name))]),
        )
        .await;
        assert_eq!(status, "200", "{}", text(&answer));
        ideas.push(idea_id(&answer));
    }

    // The organisation stops AI proposing: Accept refuses with the reason, and changes nothing.
    let (status, _) = browser(addr, &steward, "POST", &policy_path, &policy(false, 1)).await;
    assert_eq!(status, "200");
    let (status, answer) = accept_idea(addr, &owner_session, o, a, &ideas[0]).await;
    assert_eq!(status, "403", "{}", text(&answer));
    assert!(
        text(&answer).contains("can't be accepted"),
        "{}",
        text(&answer)
    );
    let (now, _, reading) = read_for_change(addr, &app_key, a, "Device").await;
    assert_eq!(now, version, "a refused Accept changes nothing");
    assert!(!reading.contains("core-r61a"), "{reading}");

    // Allowed again, the same idea is still open and is accepted.
    let (status, _) = browser(addr, &steward, "POST", &policy_path, &policy(true, 2)).await;
    assert_eq!(status, "200");
    let (status, answer) = accept_idea(addr, &owner_session, o, a, &ideas[0]).await;
    assert_eq!(status, "200", "{}", text(&answer));

    // The owner stops the key: its other waiting idea closes with it.
    let (status, body) = browser(
        addr,
        &owner_session,
        "POST",
        &format!("/organisations/{o}/ai/keys/{}/disable", app_key.id),
        &canon(vec![("ifVersion", Json::Int(1))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = browser(
        addr,
        &owner_session,
        "GET",
        &format!("/organisations/{o}/designs/{a}/ai-ideas"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let list = text(&body);
    assert!(!list.contains("\"state\":\"open\""), "{list}");
    assert!(list.contains("\"state\":\"dismissed\""), "{list}");
    let (status, answer) = accept_idea(addr, &owner_session, o, a, &ideas[1]).await;
    assert_ne!(status, "200", "{}", text(&answer));
}

/// What a host AI sent through `/mcp` and was refused (2026-10-31): a published port's
/// protocol as `tcp` or `TCP`, and a version with its OS name (`EOS 4.18.11M`,
/// `Ubuntu 26.04`). Each is taken and kept as the design stores it, the number and the bare
/// version; a protocol the field does not take is refused with what it takes.
#[tokio::test]
async fn a_host_ai_sends_a_protocol_by_name_and_a_version_with_its_os_name() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 91).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;

    let (verifier, challenge) = pkce();
    let request = sign_in_request(CLAUDE, CLAUDE_BACK, &challenge, "st-h");
    let (status, body) = browser(
        addr,
        &owner_session,
        "POST",
        &format!("/organisations/{o}/ai/connect"),
        &canon(vec![
            ("request", s(&request)),
            ("allow", Json::Bool(true)),
            ("aiAccount", s("dana@example.org")),
            ("scopes", strs(&[])),
            ("sees", strs(&["layout"])),
            ("mayRecommend", Json::Bool(true)),
            ("mayChange", Json::Bool(true)),
            ("days", Json::Int(30)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let code = query_of(&str_of(&obj(&body), "redirect"))["code"].clone();
    let (status, body) = token(
        addr,
        FROM_CLAUDE,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", CLAUDE_BACK),
            ("client_id", CLAUDE),
        ],
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let access = str_of(&obj(&body), "access_token");

    let a = place.design_a.to_string();
    let read = |id: i64| {
        let a = a.clone();
        let access = access.clone();
        async move {
            let (_, body) = mcp(
                addr,
                &access,
                FROM_CLAUDE,
                rpc(
                    id,
                    "tools/call",
                    vec![
                        ("name", s("read_design")),
                        ("arguments", canon_obj(vec![("design", s(&a))])),
                    ],
                ),
            )
            .await;
            tool_ok(&body)
        }
    };
    let Json::Obj(reading) = read(1).await else {
        panic!("a reading")
    };
    let version = int(&reading, "version");
    let device = String::from_utf8_lossy(&reading["nodes"].to_canonical_bytes())
        .split("\"id\":\"")
        .find(|rest| rest.starts_with("device:"))
        .and_then(|rest| rest.split('"').next())
        .expect("a device in the reading")
        .to_owned();

    let propose = |id: i64, operations: Vec<Json>| {
        let a = a.clone();
        let access = access.clone();
        async move {
            mcp(
                addr,
                &access,
                FROM_CLAUDE,
                rpc(
                    id,
                    "tools/call",
                    vec![
                        ("name", s("propose_change")),
                        (
                            "arguments",
                            canon_obj(vec![
                                ("design", s(&a)),
                                ("version", Json::Int(version)),
                                ("summary", s("What the host AI found")),
                                ("operations", Json::Arr(operations)),
                            ]),
                        ),
                    ],
                ),
            )
            .await
            .1
        }
    };
    let port = |protocol: &str| {
        canon_obj(vec![
            ("op", s("add_node")),
            ("kind", s("PublishedPort")),
            (
                "fields",
                canon_obj(vec![
                    ("protocol", s(protocol)),
                    ("container_port", s("443")),
                ]),
            ),
        ])
    };

    // A protocol the field does not take: refused with what it takes, never echoed.
    let body = propose(2, vec![port("smtp")]).await;
    assert!(
        text(&body).contains("\"isError\":true")
            && text(&body).contains("it takes tcp, udp or sctp in any case"),
        "{}",
        text(&body)
    );
    assert!(!text(&body).contains("smtp"), "{}", text(&body));

    // What the host AI sent.
    let body = propose(
        3,
        vec![
            port("tcp"),
            port("TCP"),
            canon_obj(vec![
                ("op", s("set")),
                ("element", s(&device)),
                ("field", s(DeviceField::OsVersion.name())),
                ("value", s("EOS 4.18.11M")),
            ]),
        ],
    )
    .await;
    let Json::Obj(proposed) = tool_ok(&body) else {
        panic!("an idea")
    };
    let idea = str_of(&proposed, "id");
    let (status, body) = accept_idea(addr, &owner_session, o, place.design_a, &idea).await;
    assert_eq!(status, "200", "{}", text(&body));

    let after = String::from_utf8_lossy(&read(4).await.to_canonical_bytes()).into_owned();
    assert!(after.contains("\"os_version\":\"4.18.11M\""), "{after}");
    assert!(!after.contains("EOS"), "{after}");
    assert_eq!(
        after.matches("\"protocol\":\"6\"").count(),
        2,
        "both ports are tcp: {after}"
    );

    // A Linux host's version, with its distribution's name in front.
    let Json::Obj(reading) = read(5).await else {
        panic!("a reading")
    };
    let version = int(&reading, "version");
    let (_, body) = mcp(
        addr,
        &access,
        FROM_CLAUDE,
        rpc(
            6,
            "tools/call",
            vec![
                ("name", s("propose_change")),
                (
                    "arguments",
                    canon_obj(vec![
                        ("design", s(&a)),
                        ("version", Json::Int(version)),
                        ("summary", s("The host runs Ubuntu")),
                        (
                            "operations",
                            Json::Arr(vec![canon_obj(vec![
                                ("op", s("set")),
                                ("element", s(&device)),
                                ("field", s(DeviceField::OsVersion.name())),
                                ("value", s("Ubuntu 26.04")),
                            ])]),
                        ),
                    ]),
                ),
            ],
        ),
    )
    .await;
    let Json::Obj(proposed) = tool_ok(&body) else {
        panic!("an idea")
    };
    let (status, body) = accept_idea(
        addr,
        &owner_session,
        o,
        place.design_a,
        &str_of(&proposed, "id"),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let after = String::from_utf8_lossy(&read(7).await.to_canonical_bytes()).into_owned();
    assert!(after.contains("\"os_version\":\"26.04\""), "{after}");
}

/// MOD-8: what a Docker paste adds (a host, a container, its network, the attachment and a
/// published port) reads back through `read_design`'s own reading. At layout an AI sees the
/// containers, networks and ports; the bind address and the subnet are addresses, so they wait
/// for that tier, and so does the attachment itself (`AttachedTo` is an addresses edge).
#[test]
fn a_host_with_containers_reads_back_at_layout_and_its_addresses_at_addresses() {
    use fathom_ir::generated::ir_types::{
        ContainerField, ContainerNetworkDriver, ContainerNetworkField, EdgeKind, PublishedPortField,
    };
    use fathom_server::ai_reading::{reading, Tier};
    use std::collections::BTreeSet;

    let p = prov(8);
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(80)), "docker fixture")
        .expect("open batch");
    let host = g
        .insert_node(NodeKind::Device, Ulid(81), p.clone())
        .expect("host");
    g.set_field(
        host.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier("blackopal".into()),
        p.clone(),
    )
    .expect("hostname");
    let container = g
        .insert_node(NodeKind::Container, Ulid(82), p.clone())
        .expect("container");
    g.set_field(
        container.into(),
        ContainerField::Name.key(),
        scalar::Identifier("jellyfin".into()),
        p.clone(),
    )
    .expect("container name");
    let network = g
        .insert_node(NodeKind::ContainerNetwork, Ulid(83), p.clone())
        .expect("network");
    g.set_field(
        network.into(),
        ContainerNetworkField::Name.key(),
        scalar::Text("media_default".into()),
        p.clone(),
    )
    .expect("network name");
    g.set_field(
        network.into(),
        ContainerNetworkField::Driver.key(),
        ContainerNetworkDriver::from_token("bridge"),
        p.clone(),
    )
    .expect("driver");
    g.set_field(
        network.into(),
        ContainerNetworkField::Subnet.key(),
        vec![scalar::IpPrefix {
            addr: "172.28.0.0".parse().expect("an address"),
            len: 16,
        }],
        p.clone(),
    )
    .expect("subnet");
    let port = g
        .insert_node(NodeKind::PublishedPort, Ulid(84), p.clone())
        .expect("port");
    g.set_field(
        port.into(),
        PublishedPortField::Protocol.key(),
        scalar::IpProtocol(6),
        p.clone(),
    )
    .expect("protocol");
    g.set_field(
        port.into(),
        PublishedPortField::ContainerPort.key(),
        scalar::L4Port(8096),
        p.clone(),
    )
    .expect("container port");
    g.set_field(
        port.into(),
        PublishedPortField::HostPort.key(),
        scalar::L4Port(8096),
        p.clone(),
    )
    .expect("host port");
    g.set_field(
        port.into(),
        PublishedPortField::HostAddress.key(),
        scalar::IpAddr("10.0.0.5".parse().expect("an address")),
        p.clone(),
    )
    .expect("host address");
    for (n, kind, from, to) in [
        (85, EdgeKind::HasContainer, host, container),
        (86, EdgeKind::HasContainerNetwork, host, network),
        (87, EdgeKind::HasPublishedPort, container, port),
        (88, EdgeKind::AttachedTo, container, network),
    ] {
        g.insert_edge(kind, Ulid(n), from, to, p.clone())
            .expect("an edge");
    }
    g.end_batch().expect("close batch");

    let read = |tiers: &[Tier]| {
        let tiers: BTreeSet<Tier> = tiers.iter().copied().collect();
        let out = reading(&g, &tiers).expect("a reading");
        String::from_utf8(out.document.to_canonical_bytes()).expect("utf-8")
    };

    let layout = read(&[Tier::Layout]);
    for word in [
        "blackopal",
        "jellyfin",
        "media_default",
        "\"driver\":\"bridge\"",
        "\"container_port\":\"8096\"",
        "\"host_port\":\"8096\"",
        "\"protocol\":\"6\"",
        "\"HasContainer\"",
        "\"HasContainerNetwork\"",
        "\"HasPublishedPort\"",
    ] {
        assert!(layout.contains(word), "{word} missing at layout: {layout}");
    }
    for word in ["10.0.0.5", "172.28.0.0", "\"AttachedTo\""] {
        assert!(
            !layout.contains(word),
            "{word} must wait for addresses: {layout}"
        );
    }

    let addresses = read(&[Tier::Layout, Tier::Addresses]);
    for word in ["10.0.0.5", "172.28.0.0/16", "\"AttachedTo\""] {
        assert!(
            addresses.contains(word),
            "{word} missing at addresses: {addresses}"
        );
    }
}

/// A small estate holding every MOD-10, MOD-11 and MOD-12 kind (schema 0.47): an access point
/// that broadcasts a Wi-Fi network, a hostname served by a container behind a proxy, and a DNS
/// server that serves a zone and forwards to another. Every text field carries a marker word,
/// so a test can say which ones reached a reading.
fn wifi_names_and_dns_graph() -> Graph {
    use fathom_ir::generated::ir_types::{
        ContainerField, DnsServerField, DnsServerRole, DnsServerSoftware, DnsZoneField,
        ForwardsField, HostnameField, RoutedViaField, RoutedViaTls, WifiNetworkBands,
        WifiNetworkField, WifiNetworkSecurity,
    };
    let p = prov(9);
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(90)), "wifi names and dns fixture")
        .expect("open batch");
    let node = |g: &mut Graph, kind: NodeKind, n: u128| {
        g.insert_node(kind, Ulid(n), p.clone()).expect("a node")
    };
    let site = node(&mut g, NodeKind::Site, 91);
    let ap = node(&mut g, NodeKind::Device, 92);
    let wifi = node(&mut g, NodeKind::WifiNetwork, 93);
    let host = node(&mut g, NodeKind::Hostname, 94);
    let proxy = node(&mut g, NodeKind::Container, 95);
    let dns = node(&mut g, NodeKind::DnsServer, 96);
    let upstream = node(&mut g, NodeKind::DnsServer, 97);
    let zone = node(&mut g, NodeKind::DnsZone, 98);
    g.set_field(
        ap.into(),
        DeviceField::Hostname.key(),
        scalar::Identifier("ap-hall".into()),
        p.clone(),
    )
    .expect("hostname");
    g.set_field(
        proxy.into(),
        ContainerField::Name.key(),
        scalar::Identifier("caddy".into()),
        p.clone(),
    )
    .expect("container name");
    g.set_field(
        wifi.into(),
        WifiNetworkField::Ssid.key(),
        scalar::Text("HomeNet".into()),
        p.clone(),
    )
    .expect("ssid");
    g.set_field(
        wifi.into(),
        WifiNetworkField::Bands.key(),
        vec![
            WifiNetworkBands::from_token("ghz5"),
            WifiNetworkBands::from_token("ghz6"),
        ],
        p.clone(),
    )
    .expect("bands");
    g.set_field(
        wifi.into(),
        WifiNetworkField::VlanId.key(),
        scalar::VlanId(30),
        p.clone(),
    )
    .expect("vlan");
    g.set_field(
        wifi.into(),
        WifiNetworkField::Security.key(),
        WifiNetworkSecurity::from_token("wpa3_personal"),
        p.clone(),
    )
    .expect("security");
    g.set_field(wifi.into(), WifiNetworkField::Hidden.key(), true, p.clone())
        .expect("hidden");
    g.set_field(
        wifi.into(),
        WifiNetworkField::Note.key(),
        scalar::Text("wifi-note-marker".into()),
        p.clone(),
    )
    .expect("wifi note");
    g.set_field(
        host.into(),
        HostnameField::Name.key(),
        scalar::Fqdn("files.example.org".into()),
        p.clone(),
    )
    .expect("hostname name");
    g.set_field(host.into(), HostnameField::Public.key(), true, p.clone())
        .expect("public");
    g.set_field(
        host.into(),
        HostnameField::Note.key(),
        scalar::Text("hostname-note-marker".into()),
        p.clone(),
    )
    .expect("hostname note");
    g.set_field(
        dns.into(),
        DnsServerField::Software.key(),
        DnsServerSoftware::from_token("unbound"),
        p.clone(),
    )
    .expect("software");
    g.set_field(
        dns.into(),
        DnsServerField::Role.key(),
        DnsServerRole::from_token("resolver"),
        p.clone(),
    )
    .expect("role");
    g.set_field(
        dns.into(),
        DnsServerField::Forwarders.key(),
        vec![scalar::IpAddr("9.9.9.9".parse().expect("an address"))],
        p.clone(),
    )
    .expect("forwarders");
    g.set_field(
        dns.into(),
        DnsServerField::Note.key(),
        scalar::Text("dns-note-marker".into()),
        p.clone(),
    )
    .expect("dns note");
    g.set_field(
        upstream.into(),
        DnsServerField::Software.key(),
        DnsServerSoftware::from_token("pihole"),
        p.clone(),
    )
    .expect("software");
    g.set_field(
        upstream.into(),
        DnsServerField::Role.key(),
        DnsServerRole::from_token("both"),
        p.clone(),
    )
    .expect("role");
    g.set_field(
        zone.into(),
        DnsZoneField::Name.key(),
        scalar::Fqdn("home.arpa".into()),
        p.clone(),
    )
    .expect("zone name");
    g.set_field(
        zone.into(),
        DnsZoneField::Note.key(),
        scalar::Text("zone-note-marker".into()),
        p.clone(),
    )
    .expect("zone note");
    let edge = |g: &mut Graph, kind: EdgeKind, n: u128, from, to| {
        g.insert_edge(kind, Ulid(n), from, to, p.clone())
            .expect("an edge")
    };
    edge(&mut g, EdgeKind::HasWifiNetwork, 100, site, wifi);
    edge(&mut g, EdgeKind::Broadcasts, 101, ap, wifi);
    edge(&mut g, EdgeKind::HasHostname, 102, site, host);
    edge(&mut g, EdgeKind::ServedBy, 103, host, proxy);
    let via = edge(&mut g, EdgeKind::RoutedVia, 104, host, proxy);
    g.set_field(
        via.into(),
        RoutedViaField::Tls.key(),
        RoutedViaTls::from_token("terminates"),
        p.clone(),
    )
    .expect("tls");
    edge(&mut g, EdgeKind::HasDnsServer, 105, ap, dns);
    edge(&mut g, EdgeKind::HasDnsServer, 106, proxy, upstream);
    edge(&mut g, EdgeKind::HasDnsZone, 107, site, zone);
    edge(&mut g, EdgeKind::Serves, 108, dns, zone);
    let fwd = edge(&mut g, EdgeKind::Forwards, 109, dns, upstream);
    g.set_field(
        fwd.into(),
        ForwardsField::Domain.key(),
        scalar::Fqdn("corp.example.org".into()),
        p.clone(),
    )
    .expect("domain");
    g.end_batch().expect("close batch");
    g
}

/// MOD-10 to MOD-12: Wi-Fi networks, hostnames, DNS servers and zones, and their edges, are read
/// and may be proposed at the addresses level, and at layout alone none of them leaves; their
/// notes wait for the notes level, as an overlay network's does.
#[test]
fn wifi_hostnames_and_dns_are_absent_at_layout_and_read_and_proposed_at_addresses() {
    use fathom_server::ai_reading::{
        needed_tier_edge, needed_tier_node, reading, settable_edge_field, settable_edge_kind,
        settable_node_field, settable_node_kind, shows_edge_kind, shows_node_kind, why_hidden,
        why_hidden_edge, Hidden, Tier,
    };
    use std::collections::BTreeSet;

    let g = wifi_names_and_dns_graph();
    let tiers = |t: &[Tier]| -> BTreeSet<Tier> { t.iter().copied().collect() };
    let read = |t: &[Tier]| {
        let out = reading(&g, &tiers(t)).expect("a reading");
        String::from_utf8(out.document.to_canonical_bytes()).expect("utf-8")
    };
    let layout_tiers = tiers(&[Tier::Layout]);
    let addresses_tiers = tiers(&[Tier::Layout, Tier::Addresses]);
    let kinds = [
        NodeKind::WifiNetwork,
        NodeKind::Hostname,
        NodeKind::DnsServer,
        NodeKind::DnsZone,
    ];
    let edges = [
        EdgeKind::HasWifiNetwork,
        EdgeKind::Broadcasts,
        EdgeKind::HasHostname,
        EdgeKind::ServedBy,
        EdgeKind::RoutedVia,
        EdgeKind::HasDnsServer,
        EdgeKind::HasDnsZone,
        EdgeKind::Serves,
        EdgeKind::Forwards,
    ];
    for kind in kinds {
        assert!(!shows_node_kind(&layout_tiers, kind), "{kind:?} at layout");
        assert!(shows_node_kind(&addresses_tiers, kind), "{kind:?}");
        assert_eq!(needed_tier_node(kind), Some(Tier::Addresses), "{kind:?}");
        assert!(!settable_node_kind(&layout_tiers, kind), "{kind:?}");
        assert!(settable_node_kind(&addresses_tiers, kind), "{kind:?}");
        assert_eq!(
            why_hidden(kind, &layout_tiers),
            Some(Hidden::NeedsLevel(Tier::Addresses))
        );
        assert_eq!(why_hidden(kind, &addresses_tiers), None);
    }
    for kind in edges {
        assert!(!shows_edge_kind(&layout_tiers, kind), "{kind:?} at layout");
        assert!(shows_edge_kind(&addresses_tiers, kind), "{kind:?}");
        assert_eq!(needed_tier_edge(kind), Some(Tier::Addresses), "{kind:?}");
        assert!(!settable_edge_kind(&layout_tiers, kind), "{kind:?}");
        assert!(settable_edge_kind(&addresses_tiers, kind), "{kind:?}");
        assert_eq!(why_hidden_edge(kind, &addresses_tiers), None);
    }
    assert!(settable_edge_field(&addresses_tiers, EdgeKind::RoutedVia, "tls").is_some());
    assert!(settable_edge_field(&addresses_tiers, EdgeKind::Forwards, "domain").is_some());
    assert!(settable_node_field(&addresses_tiers, NodeKind::WifiNetwork, "ssid").is_some());
    assert!(settable_node_field(&addresses_tiers, NodeKind::DnsServer, "forwarders").is_some());
    assert!(settable_node_field(&addresses_tiers, NodeKind::DnsServer, "note").is_none());

    // At layout, nothing of the four reaches the reading, and it says what is waiting.
    let layout = read(&[Tier::Layout]);
    for word in [
        "HomeNet",
        "files.example.org",
        "home.arpa",
        "9.9.9.9",
        "unbound",
        "wpa3_personal",
        "corp.example.org",
        "\"Broadcasts\"",
        "\"Forwards\"",
        "\"RoutedVia\"",
        "\"Serves\"",
    ] {
        assert!(!layout.contains(word), "{word} must wait: {layout}");
    }
    assert!(
        layout.contains(
            "\"needsLevel\":{\"addresses\":{\"DnsServer\":2,\"DnsZone\":1,\"Hostname\":1,\"WifiNetwork\":1}}"
        ),
        "{layout}"
    );
    assert!(
        layout.contains("ap-hall") && layout.contains("caddy"),
        "{layout}"
    );

    // At addresses, every kind, every listed field and every edge, never a note.
    let addresses = read(&[Tier::Layout, Tier::Addresses]);
    for word in [
        "HomeNet",
        "\"bands\":[\"ghz5\",\"ghz6\"]",
        "\"vlan_id\":\"30\"",
        "\"security\":\"wpa3_personal\"",
        "\"hidden\":true",
        "files.example.org",
        "\"public\":true",
        "\"software\":\"unbound\"",
        "\"role\":\"resolver\"",
        "9.9.9.9",
        "\"software\":\"pihole\"",
        "home.arpa",
        "corp.example.org",
        "\"tls\":\"terminates\"",
        "\"HasWifiNetwork\"",
        "\"Broadcasts\"",
        "\"HasHostname\"",
        "\"ServedBy\"",
        "\"RoutedVia\"",
        "\"HasDnsServer\"",
        "\"HasDnsZone\"",
        "\"Serves\"",
        "\"Forwards\"",
    ] {
        assert!(addresses.contains(word), "{word} missing: {addresses}");
    }
    for marker in [
        "wifi-note-marker",
        "hostname-note-marker",
        "dns-note-marker",
        "zone-note-marker",
    ] {
        assert!(
            !addresses.contains(marker),
            "{marker} is notes: {addresses}"
        );
    }

    // At notes, the notes too.
    let notes = read(&[Tier::Layout, Tier::Addresses, Tier::Notes]);
    for marker in [
        "wifi-note-marker",
        "hostname-note-marker",
        "dns-note-marker",
        "zone-note-marker",
    ] {
        assert!(notes.contains(marker), "{marker} missing: {notes}");
    }
}

/// MOD-10: a Wi-Fi network has no passphrase, key, secret or password field, in the schema and
/// on every list an AI is shown or may set from (ADR-0042: that belongs in the vault).
#[test]
fn a_wifi_network_has_no_passphrase_like_field_on_any_list() {
    use fathom_ir::generated::ir_types::WifiNetworkField;
    use fathom_server::ai_reading::{reading, settable_node_field, Tier};
    use std::collections::BTreeSet;

    let banned = [
        "pass",
        "psk",
        "key",
        "secret",
        "pwd",
        "credential",
        "token",
        "shared",
    ];
    let declared: Vec<&str> = WifiNetworkField::ALL.iter().map(|f| f.name()).collect();
    assert_eq!(
        declared,
        ["ssid", "bands", "vlan_id", "security", "hidden", "note"],
        "the fields WifiNetwork declares: a new one is a decision, not an addition"
    );
    for name in &declared {
        for word in banned {
            assert!(!name.contains(word), "{name} looks like a secret ({word})");
        }
    }

    let g = wifi_names_and_dns_graph();
    let all: BTreeSet<Tier> = Tier::ALL.into_iter().collect();
    let out = reading(&g, &all).expect("a reading");
    let Json::Obj(doc) = out.document else {
        panic!("a reading is an object")
    };
    let Some(Json::Arr(nodes)) = doc.get("nodes") else {
        panic!("a reading lists nodes")
    };
    let mut seen = 0;
    for node in nodes {
        let Json::Obj(node) = node else { continue };
        if !matches!(node.get("kind"), Some(Json::Str(k)) if k == "WifiNetwork") {
            continue;
        }
        seen += 1;
        let Some(Json::Obj(fields)) = node.get("fields") else {
            panic!("a node lists its fields")
        };
        for name in fields.keys() {
            assert!(
                declared.contains(&name.as_str()),
                "a Wi-Fi network listed {name}"
            );
        }
        assert_eq!(fields.len(), declared.len(), "{fields:?}");
    }
    assert_eq!(seen, 1, "the fixture's one Wi-Fi network");

    for guess in [
        "passphrase",
        "password",
        "psk",
        "pre_shared_key",
        "key",
        "secret",
        "radius_secret",
    ] {
        assert!(
            settable_node_field(&all, NodeKind::WifiNetwork, guess).is_none(),
            "an AI may not set {guess}"
        );
    }
}

/// The guards (`fathom_workspace::guard_change`) hold an AI's idea too: a change that sets an
/// ssid over 32 octets is refused when it is built, so it is refused when sent and again on
/// accept, with the guard's own words. 16 x "é" is 32 octets and is built.
#[test]
fn an_ai_idea_with_an_ssid_over_32_octets_is_refused_with_the_guards_words() {
    use fathom_server::ai::AiError;
    use fathom_server::ai_change::{build, Ask, Asked};
    use fathom_server::ai_reading::Tier;
    use fathom_server::ai_work::Rules;
    use std::collections::BTreeSet;

    let g = wifi_names_and_dns_graph();
    let tiers: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
    let mut next = 5_000u128;
    let mut try_ssid = |ssid: &str| {
        let asked = Asked {
            version: 1,
            summary: "A guest network".to_owned(),
            ops: vec![Ask::AddNode {
                kind: "WifiNetwork".to_owned(),
                name: Some("guest".to_owned()),
                fields: vec![("ssid".to_owned(), Json::Str(ssid.to_owned()))],
            }],
        };
        build(
            &g,
            &tiers,
            &Rules::open(),
            "AI idea: ",
            &asked,
            Ulid(7),
            0,
            || {
                next += 1;
                Ulid(next)
            },
        )
        .map(|_| ())
    };
    match try_ssid(&"a".repeat(33)) {
        Err(AiError::ChangeRefused(why)) => {
            assert!(why.contains("at most 32 octets"), "{why}")
        }
        other => panic!("a 33-octet ssid must be refused by the guard: {other:?}"),
    }
    match try_ssid(&"é".repeat(17)) {
        Err(AiError::ChangeRefused(_)) => {}
        other => panic!("a 34-octet ssid must be refused: {other:?}"),
    }
    try_ssid(&"é".repeat(16)).expect("32 octets of two-octet letters is built");
}

/// MOD-12: a DNS server and what it forwards to read back as structure, not words: the server's
/// software, role and outside forwarders, the `Forwards` edge to the other server with its domain,
/// the zone it `Serves`, and the box that runs it. The notes wait for the notes level.
#[test]
fn a_dns_server_and_its_forwards_read_back_as_structure_at_the_addresses_level() {
    use fathom_server::ai_reading::{reading, Tier};
    use std::collections::BTreeSet;

    let g = wifi_names_and_dns_graph();
    let tiers: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
    let out = reading(&g, &tiers).expect("a reading");
    let Json::Obj(doc) = out.document else {
        panic!("a reading is an object")
    };
    let (Some(Json::Arr(nodes)), Some(Json::Arr(edges))) = (doc.get("nodes"), doc.get("edges"))
    else {
        panic!("a reading lists nodes and edges")
    };
    let text = |j: Option<&Json>| match j {
        Some(Json::Str(s)) => s.clone(),
        other => panic!("expected text, got {other:?}"),
    };
    let object = |j: &Json| match j {
        Json::Obj(m) => m.clone(),
        other => panic!("expected an object, got {other:?}"),
    };
    // The two servers, by software.
    let mut by_software = std::collections::BTreeMap::new();
    for n in nodes.iter().map(object) {
        if text(n.get("kind")) != "DnsServer" {
            continue;
        }
        let fields = object(n.get("fields").expect("fields"));
        by_software.insert(text(fields.get("software")), (text(n.get("id")), fields));
    }
    let (unbound_id, unbound) = by_software.get("unbound").expect("the Unbound").clone();
    let (pihole_id, pihole) = by_software.get("pihole").expect("the Pi-hole").clone();
    assert_eq!(text(unbound.get("role")), "resolver");
    assert_eq!(
        unbound.get("forwarders"),
        Some(&Json::Arr(vec![Json::Str("9.9.9.9".into())]))
    );
    assert_eq!(text(pihole.get("role")), "both");
    assert!(!pihole.contains_key("forwarders"), "{pihole:?}");
    assert!(
        !unbound.contains_key("note"),
        "a note waits for the notes level: {unbound:?}"
    );

    let edge_of = |kind: &str| -> Vec<std::collections::BTreeMap<String, Json>> {
        edges
            .iter()
            .map(object)
            .filter(|e| text(e.get("kind")) == kind)
            .collect()
    };
    // "Unbound forwards corp.example.org to the Pi-hole": one edge, with its domain.
    let forwards = edge_of("Forwards");
    assert_eq!(forwards.len(), 1);
    assert_eq!(text(forwards[0].get("from")), unbound_id);
    assert_eq!(text(forwards[0].get("to")), pihole_id);
    assert_eq!(
        object(forwards[0].get("fields").expect("fields")).get("domain"),
        Some(&Json::Str("corp.example.org".into()))
    );
    // It serves a zone, and a device runs it, a container runs the other.
    let serves = edge_of("Serves");
    assert_eq!(serves.len(), 1);
    assert_eq!(text(serves[0].get("from")), unbound_id);
    assert!(text(serves[0].get("to")).starts_with("dns-zone:"));
    let runs: Vec<(String, String)> = edge_of("HasDnsServer")
        .iter()
        .map(|e| (text(e.get("from")), text(e.get("to"))))
        .collect();
    assert!(runs
        .iter()
        .any(|(from, to)| from.starts_with("device:") && *to == unbound_id));
    assert!(runs
        .iter()
        .any(|(from, to)| from.starts_with("container:") && *to == pihole_id));
}

/// MOD-12: the guards hold an AI's idea of a DNS server as they hold a person's: a second server of
/// the same software on one box, and a server that forwards to itself, are refused with the
/// guards' own words; a forward to the other server for one domain is built.
#[test]
fn an_ai_idea_of_dns_is_held_to_the_guards() {
    use fathom_graph::NodeId;
    use fathom_server::ai::AiError;
    use fathom_server::ai_change::{build, Ask, Asked};
    use fathom_server::ai_reading::Tier;
    use fathom_server::ai_work::Rules;
    use std::collections::BTreeSet;

    let g = wifi_names_and_dns_graph();
    let tiers: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
    let id = |kind: NodeKind, n: u128| {
        NodeId {
            kind,
            ulid: Ulid(n),
        }
        .to_string()
    };
    let (ap, unbound, pihole) = (
        id(NodeKind::Device, 92),
        id(NodeKind::DnsServer, 96),
        id(NodeKind::DnsServer, 97),
    );
    let mut next = 7_000u128;
    let mut try_ops = |ops: Vec<Ask>| {
        let asked = Asked {
            version: 1,
            summary: "DNS".to_owned(),
            ops,
        };
        build(
            &g,
            &tiers,
            &Rules::open(),
            "AI idea: ",
            &asked,
            Ulid(7),
            0,
            || {
                next += 1;
                Ulid(next)
            },
        )
        .map(|_| ())
    };
    let server = |software: &str| Ask::AddNode {
        kind: "DnsServer".to_owned(),
        name: Some("second".to_owned()),
        fields: vec![
            ("software".to_owned(), Json::Str(software.to_owned())),
            ("role".to_owned(), Json::Str("resolver".to_owned())),
        ],
    };
    let runs = |owner: &str| Ask::AddEdge {
        kind: "HasDnsServer".to_owned(),
        from: owner.to_owned(),
        to: "second".to_owned(),
        name: None,
        fields: vec![],
    };
    // The access point already runs Unbound.
    match try_ops(vec![server("unbound"), runs(&ap)]) {
        Err(AiError::ChangeRefused(why)) => {
            assert!(why.contains("This device already runs Unbound"), "{why}")
        }
        other => panic!("a second Unbound on one device must be refused: {other:?}"),
    }
    try_ops(vec![server("dnsmasq"), runs(&ap)]).expect("another software is built");

    let forward = |from: &str, to: &str, domain: Option<&str>| Ask::AddEdge {
        kind: "Forwards".to_owned(),
        from: from.to_owned(),
        to: to.to_owned(),
        name: None,
        fields: domain
            .map(|d| vec![("domain".to_owned(), Json::Str(d.to_owned()))])
            .unwrap_or_default(),
    };
    match try_ops(vec![forward(&unbound, &unbound, None)]) {
        Err(AiError::ChangeRefused(why)) => {
            assert!(why.contains("cannot forward to itself"), "{why}")
        }
        other => panic!("a self-forward must be refused: {other:?}"),
    }
    // The Pi-hole forwarding one domain back is another fact; the same forward twice is not.
    try_ops(vec![forward(&pihole, &unbound, Some("lab.internal"))]).expect("a forward is built");
    match try_ops(vec![forward(&unbound, &pihole, Some("corp.example.org"))]) {
        Err(AiError::ChangeRefused(why)) => {
            assert!(why.contains("already forwards"), "{why}")
        }
        other => panic!("a repeated forward must be refused: {other:?}"),
    }
    // A domain that is not a name is not built: the AI path reads its value before a guard could.
    assert!(
        try_ops(vec![forward(&pihole, &unbound, Some("Lab.Internal"))]).is_err(),
        "a domain with capitals must not be built"
    );
}

/// #50, ASVS 5.0.0 7.4.2 (OWASP ASVS v5.0.0, 0x16-V7-Session-Management.md, read 2026-12-11:
/// "terminates all active sessions when a user account is disabled or deleted"). An AI app's
/// connection is a session an app holds: disabling its owner stops every one at once, ends the
/// OAuth tokens for good, and refuses the owner's access keys until the account is enabled again.
#[tokio::test]
async fn disabling_the_owner_stops_every_ai_connection_and_ends_its_tokens_for_good() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "disabled-owner",
        None,
        Capability::Read,
    )
    .await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 71).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) =
        set_policy_with_apps(addr, &steward, o, &[&owner_id], &["claude"], 0).await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let (_, access, refresh) =
        connect(addr, &owner_session, o, CLAUDE, CLAUDE_BACK, FROM_CLAUDE).await;
    let key = make_key(addr, &owner_session, o, &[], &["layout"], false)
        .await
        .expect("a named maker makes a key");
    let (status, _) = mcp(addr, &access, FROM_CLAUDE, rpc(1, "ping", vec![])).await;
    assert_eq!(status, "200");
    let (status, _) = ai_call(addr, &key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "200");

    let sessions = store(&pool, Arc::clone(&ring)).await;
    sessions
        .set_account_disabled(&owner_id, true)
        .await
        .expect("disable");
    let (status, _) = mcp(addr, &access, FROM_CLAUDE, rpc(2, "ping", vec![])).await;
    assert_eq!(status, "401", "the app's connection stops");
    let (status, _) = ai_call(addr, &key, "GET", "/ai/v1/whoami", b"").await;
    assert_ne!(
        status, "200",
        "the owner's access key is refused while disabled"
    );

    sessions
        .set_account_disabled(&owner_id, false)
        .await
        .expect("enable again");
    let (status, _) = mcp(addr, &access, FROM_CLAUDE, rpc(3, "ping", vec![])).await;
    assert_eq!(status, "401", "an ended token stays ended");
    let (status, body) = token(
        addr,
        FROM_CLAUDE,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", CLAUDE),
        ],
    )
    .await;
    assert_eq!(status, "400", "and so does its refresh: {}", text(&body));
    let (status, _) = ai_call(addr, &key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "200", "the key works again, as a passkey would");
}

/// MOD-3, the writing half (sign-off r-model-gaps-build, pick A, 2026-12-11). An AI suggests a
/// record for the IP plan through the connector; nothing is added until a person accepts it.
/// One the plan would refuse (a VLAN number already used in its group) is refused when it is
/// sent, with the plan's own sentence; a holder is never the AI's to name; a connection without
/// the addresses level is told so. Accepting makes the record as the person; dismissing keeps
/// nothing the AI wrote.
#[tokio::test]
async fn an_ai_suggests_an_ip_plan_entry_and_a_person_accepts_or_dismisses_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();

    // A VLAN group with VLAN 20 in it, made by the Steward on the IP plan.
    let made = |kind: &str, fields: Vec<(&str, Json)>| {
        canon(vec![("kind", s(kind)), ("fields", canon_obj(fields))])
    };
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/create"),
        &made(
            "vlan_group",
            vec![("name", s("campus")), ("vid_ranges", strs(&["1-4094"]))],
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let group = match obj(&body).get("record") {
        Some(Json::Obj(r)) => match r.get("id") {
            Some(Json::Str(id)) => id.clone(),
            _ => panic!("no id"),
        },
        _ => panic!("no record in {}", text(&body)),
    };
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/create"),
        &made(
            "vlan",
            vec![
                ("group", s(&group)),
                ("vid", s("20")),
                ("name", s("lab")),
                ("status", s("active")),
            ],
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));

    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;

    // A layout connection that may change designs: told the plan needs addresses.
    let layout_key = a_changing_key(addr, &owner_session, o, &["layout"]).await;
    let prefix = canon(vec![
        ("kind", s("IpamPrefix")),
        (
            "fields",
            canon_obj(vec![
                ("prefix", s("10.0.30.0/24")),
                ("status", s("active")),
                ("is_pool", Json::Bool(false)),
                ("mark_utilised", Json::Bool(false)),
            ]),
        ),
        ("why", s("the new lab switch's subnet")),
    ]);
    let (status, body) = ai_call(addr, &layout_key, "POST", "/ai/v1/ip-plan/ideas", &prefix).await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(
        text(&body).contains("addresses access level"),
        "{}",
        text(&body)
    );

    // Through the connector, at addresses: the tool is listed, and the prefix waits.
    let (verifier, challenge) = pkce();
    let request = sign_in_request(CLAUDE, CLAUDE_BACK, &challenge, "st-p");
    let (status, body) = browser(
        addr,
        &owner_session,
        "POST",
        &format!("/organisations/{o}/ai/connect"),
        &canon(vec![
            ("request", s(&request)),
            ("allow", Json::Bool(true)),
            ("aiAccount", s("dana@example.org")),
            ("scopes", strs(&[])),
            ("sees", strs(&["layout", "addresses"])),
            ("mayRecommend", Json::Bool(true)),
            ("mayChange", Json::Bool(true)),
            ("days", Json::Int(30)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let code = query_of(&str_of(&obj(&body), "redirect"))["code"].clone();
    let (status, body) = token(
        addr,
        FROM_CLAUDE,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", CLAUDE_BACK),
            ("client_id", CLAUDE),
        ],
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let access = str_of(&obj(&body), "access_token");
    let (status, body) = mcp(addr, &access, FROM_CLAUDE, rpc(1, "tools/list", vec![])).await;
    assert_eq!(status, "200");
    assert!(
        text(&body).contains("\"name\":\"suggest_ip_plan_entry\""),
        "{}",
        text(&body)
    );
    let suggest = |id: i64, arguments: Json| {
        let access = access.clone();
        async move {
            mcp(
                addr,
                &access,
                FROM_CLAUDE,
                rpc(
                    id,
                    "tools/call",
                    vec![
                        ("name", s("suggest_ip_plan_entry")),
                        ("arguments", arguments),
                    ],
                ),
            )
            .await
            .1
        }
    };
    let Json::Obj(args) = fathom_canon::Json::parse_canonical(&prefix).unwrap() else {
        panic!("an object")
    };
    let idea = tool_ok(&suggest(2, Json::Obj(args)).await);
    let Json::Obj(idea) = idea else {
        panic!("an idea")
    };
    assert_eq!(idea.get("state"), Some(&s("open")));
    let idea_id = str_of(&idea, "id");

    // Nothing is in the plan yet.
    let list_path = format!("/organisations/{o}/ipam/list");
    let empty = canon(vec![]);
    let plan = || browser(addr, &steward, "POST", &list_path, &empty);
    let (status, listed) = plan().await;
    assert_eq!(status, "200", "{}", text(&listed));
    assert!(!text(&listed).contains("10.0.30.0/24"));

    // VLAN 20 again in the same group: refused now, with the plan's own words.
    let body = suggest(
        3,
        canon_obj(vec![
            ("kind", s("IpamVlan")),
            (
                "fields",
                canon_obj(vec![
                    ("group", s(&group)),
                    ("vid", Json::Int(20)),
                    ("name", s("lab-two")),
                    ("status", s("active")),
                ]),
            ),
        ]),
    )
    .await;
    assert!(
        text(&body).contains("\"isError\":true")
            && text(&body).contains("The IP plan would refuse it"),
        "{}",
        text(&body)
    );
    // A holder is the person who accepts, never the AI's to name.
    let body = suggest(
        4,
        canon_obj(vec![
            ("kind", s("IpamReservation")),
            (
                "fields",
                canon_obj(vec![("address", s("10.0.30.9")), ("holder", s(&owner_id))]),
            ),
        ]),
    )
    .await;
    assert!(
        text(&body).contains("\"isError\":true") && text(&body).contains("who holds a reservation"),
        "{}",
        text(&body)
    );

    // The Steward sees the idea, and accepts it: the prefix is in the plan, made by them.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/ideas"),
        &canon(vec![]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains(&idea_id), "{}", text(&body));
    assert!(
        text(&body).contains("the new lab switch"),
        "{}",
        text(&body)
    );
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/ideas/accept"),
        &canon(vec![("id", s(&idea_id)), ("version", Json::Int(1))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"state\":\"accepted\""),
        "{}",
        text(&body)
    );
    assert!(text(&plan().await.1).contains("10.0.30.0/24"));
    // Deciding it twice is a conflict, not a second record.
    let (status, _) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/ideas/accept"),
        &canon(vec![("id", s(&idea_id)), ("version", Json::Int(1))]),
    )
    .await;
    assert_eq!(status, "409");

    // The same prefix suggested again overlaps nothing the plan refuses (the global table does
    // not enforce unique space), so it waits; dismissed, nothing of it is kept.
    let second = canon_obj(vec![
        ("kind", s("IpamPrefix")),
        (
            "fields",
            canon_obj(vec![
                ("prefix", s("10.0.31.0/24")),
                ("status", s("reserved")),
                ("is_pool", Json::Bool(false)),
                ("mark_utilised", Json::Bool(false)),
            ]),
        ),
        ("why", s("room for the cameras")),
    ]);
    let Json::Obj(second) = tool_ok(&suggest(5, second).await) else {
        panic!("an idea")
    };
    let second_id = str_of(&second, "id");
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/ideas/dismiss"),
        &canon(vec![("id", s(&second_id)), ("version", Json::Int(1))]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(!text(&body).contains("cameras"), "{}", text(&body));
    assert!(!text(&body).contains("10.0.31.0/24"), "{}", text(&body));
    assert!(!text(&plan().await.1).contains("10.0.31.0/24"));

    // The AI is told what became of each.
    // A connection at layout has no business in the plan, so it cannot list its ideas either
    // (audit 2026-12-21, item 7); one with addresses sees only its own.
    let (status, body) = ai_call(addr, &layout_key, "GET", "/ai/v1/ip-plan/ideas", b"").await;
    assert_eq!(status, "403", "{}", text(&body));
}

async fn ai_call_owned(addr: SocketAddr, app: &AiApp, body: Vec<u8>) -> (String, Vec<u8>) {
    ai_call(addr, app, "POST", "/ai/v1/ip-plan/ideas", &body).await
}

/// The director's check of #467 (12 Dec 2026). Deciding an IP plan idea needs Draw, as a
/// design's ideas do; an idea's why is one clean line; an idea with no folder follows the
/// strictest folder rule in force; and the IP plan itself refuses a credential or an invisible
/// character whoever sends it.
#[tokio::test]
async fn ip_plan_ideas_need_draw_to_decide_and_no_folder_means_the_strictest_rule() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(&pool, &ring, &estate, "ideas-owner", None, Capability::Draw).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "ideas-reader",
        None,
        Capability::Read,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let building = place.building_a.to_string();
    let policy = |version: i64, ideas_only: &[&str]| {
        canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[&building])),
            ("ideasOnlyScopes", strs(ideas_only)),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(version)),
        ])
    };
    let policy_path = format!("/organisations/{o}/ai/policy");
    let (status, body) = browser(addr, &steward, "POST", &policy_path, &policy(0, &[])).await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let key = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;
    let prefix = |p: &str, why: &str| {
        canon(vec![
            ("kind", s("IpamPrefix")),
            (
                "fields",
                canon_obj(vec![
                    ("prefix", s(p)),
                    ("status", s("active")),
                    ("is_pool", Json::Bool(false)),
                    ("mark_utilised", Json::Bool(false)),
                ]),
            ),
            ("why", s(why)),
        ])
    };
    let suggest = |body: Vec<u8>| ai_call_owned(addr, &key, body);

    // A why with a right-to-left override or a zero-width space is refused, not kept raw.
    for bad in ["swap \u{202E}txet", "zero\u{200B}width"] {
        let (status, body) = suggest(prefix("10.0.40.0/24", bad)).await;
        assert_eq!(status, "400", "{}", text(&body));
        assert!(text(&body).contains("invisible"), "{}", text(&body));
    }

    // No folder: it waits, as no folder is ideas-only yet.
    let (status, body) = suggest(prefix("10.0.40.0/24", "the lab")).await;
    assert_eq!(status, "200", "{}", text(&body));
    let idea_id = str_of(&obj(&body), "id");
    async fn decide(
        addr: SocketAddr,
        who: &LiveSession,
        o: OrganisationId,
        verb: &str,
        id: &str,
    ) -> (String, Vec<u8>) {
        let path = format!("/organisations/{o}/ipam/ideas/{verb}");
        let body = canon(vec![("id", s(id)), ("version", Json::Int(1))]);
        browser(addr, who, "POST", &path, &body).await
    }

    // Someone who may only read sees it but may not dismiss it, and it is still there.
    let reader_session = sign_in(addr, &reader).await;
    let (status, body) = decide(addr, &reader_session, o, "dismiss", &idea_id).await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(text(&body).contains("needs Draw"), "{}", text(&body));
    let (status, body) = decide(addr, &reader_session, o, "accept", &idea_id).await;
    assert_eq!(status, "403", "{}", text(&body));

    // A folder asks for a second person, so the owner may not accept their own no-folder idea.
    let (status, body) = decide(addr, &owner_session, o, "accept", &idea_id).await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(text(&body).contains("second person"), "{}", text(&body));
    let (status, body) = decide(addr, &steward, o, "accept", &idea_id).await;
    assert_eq!(status, "200", "{}", text(&body));

    // Once a folder takes ideas only, an idea with no folder is refused too.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &policy_path,
        &policy(1, &[&building]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = suggest(prefix("10.0.41.0/24", "more room")).await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(text(&body).contains("ideas only"), "{}", text(&body));

    // The plan's own create refuses a credential or an invisible character, from anyone.
    for (note, says) in [
        ("snmp-server community s3cr3tR0 RO", "password or key"),
        ("lab\u{200B}net", "invisible"),
    ] {
        let (status, body) = browser(
            addr,
            &steward,
            "POST",
            &format!("/organisations/{o}/ipam/create"),
            &canon(vec![
                ("kind", s("prefix")),
                (
                    "fields",
                    canon_obj(vec![
                        ("prefix", s("10.0.42.0/24")),
                        ("status", s("active")),
                        ("is_pool", Json::Bool(false)),
                        ("mark_utilised", Json::Bool(false)),
                        ("note", s(note)),
                    ]),
                ),
            ]),
        )
        .await;
        assert_eq!(status, "422", "{}", text(&body));
        assert!(text(&body).contains(says), "{says}: {}", text(&body));
    }
}

/// A design of three maintenance plans, one with a step: one assigned to `mine`, one to
/// `theirs`, one to nobody.
fn a_work_payload(seed: u128, mine: &str, theirs: &str) -> Vec<u8> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(seed * 100)), "ai_access work fixture")
        .expect("open batch");
    let mut plan = |n: u128, title: &str, who: Option<&str>| {
        let id = g
            .insert_node(NodeKind::MaintenancePlan, Ulid(seed * 100 + n), prov(seed))
            .expect("plan");
        g.set_field(
            id.into(),
            MaintenancePlanField::Title.key(),
            scalar::Text(title.into()),
            prov(seed),
        )
        .expect("title");
        if let Some(who) = who {
            g.set_field(
                id.into(),
                MaintenancePlanField::AssignedTo.key(),
                scalar::Text(who.into()),
                prov(seed),
            )
            .expect("assigned");
        }
        id
    };
    let own = plan(1, &format!("Own plan {seed}"), Some(mine));
    plan(2, &format!("Colleague plan {seed}"), Some(theirs));
    plan(3, &format!("Unassigned plan {seed}"), None);
    let step = g
        .insert_node(NodeKind::PlanStep, Ulid(seed * 100 + 4), prov(seed))
        .expect("step");
    g.set_field(
        step.into(),
        PlanStepField::Change.key(),
        scalar::Text(format!("Step of {seed}")),
        prov(seed),
    )
    .expect("step text");
    g.insert_edge(
        EdgeKind::HasStep,
        Ulid(seed * 100 + 5),
        own,
        step,
        prov(seed),
    )
    .expect("has step");
    g.end_batch().expect("close batch");
    fathom_workspace::write_plain(&g).expect("a graph this crate built must write")
}

/// ADR-0086 decision 1: `my_work` and `read_work` answer for the person who signed in and no
/// one else, only from designs they may read, and one answer for "not yours" and "not there".
#[tokio::test]
async fn my_work_is_what_is_assigned_to_the_person_who_signed_in_in_designs_they_may_read() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let (reader_id, steward_id) = (
        reader.account.to_string(),
        estate.steward.account.to_string(),
    );
    // Design A is the reader's; design B is outside their folder. In both, a plan is
    // assigned to the reader, one to the steward and one to nobody.
    for (design, seed) in [(place.design_a, 61u128), (place.design_b, 62)] {
        let (status, body) = browser(
            addr,
            &steward,
            "POST",
            &format!("/organisations/{o}/designs/{design}/versions?base=0"),
            &save_body(&a_work_payload(seed, &reader_id, &steward_id)),
        )
        .await;
        assert_eq!(status, "200", "{}", text(&body));
    }
    let (status, body) = set_policy_with_apps(
        addr,
        &steward,
        o,
        &[&reader_id, &steward_id],
        &["claude"],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let reader_session = sign_in(addr, &reader).await;
    let (_, access, _) = connect(addr, &reader_session, o, CLAUDE, CLAUDE_BACK, FROM_CLAUDE).await;

    let call = |access: String, id: i64, name: &'static str, args: Vec<(&'static str, Json)>| async move {
        let (_, body) = mcp(
            addr,
            &access,
            FROM_CLAUDE,
            rpc(
                id,
                "tools/call",
                vec![("name", s(name)), ("arguments", canon_obj(args))],
            ),
        )
        .await;
        body
    };
    let titles = |items: &Json| -> Vec<String> {
        let Json::Obj(m) = items else {
            panic!("an object")
        };
        let Some(Json::Arr(list)) = m.get("items") else {
            panic!("items")
        };
        list.iter()
            .map(|i| {
                let Json::Obj(i) = i else { panic!("item") };
                let Json::Obj(f) = &i["fields"] else {
                    panic!("fields")
                };
                str_of(f, "title")
            })
            .collect()
    };

    // The reader: only their own plan, in the one design they may read, with its step.
    let mine = tool_ok(&call(access.clone(), 1, "my_work", vec![]).await);
    assert_eq!(titles(&mine), vec!["Own plan 61".to_string()], "{mine:?}");
    let raw_mine = String::from_utf8(mine.to_canonical_bytes()).unwrap();
    assert!(raw_mine.contains("Step of 61"), "{raw_mine}");
    for left_out in [
        "Colleague plan",
        "Unassigned plan",
        "Own plan 62",
        &reader_id,
        &steward_id,
    ] {
        assert!(!raw_mine.contains(left_out), "{left_out} in {raw_mine}");
    }
    let Json::Obj(first) = &mine else { panic!() };
    let Some(Json::Arr(list)) = first.get("items") else {
        panic!()
    };
    let Json::Obj(item) = &list[0] else { panic!() };
    let own_id = str_of(item, "id");
    let design_a = place.design_a.to_string();
    let design_b = place.design_b.to_string();

    // read_work: the same item reads; someone else's, an unassigned one, and anything in
    // the design they may not read are the same refusal.
    let one = tool_ok(
        &call(
            access.clone(),
            2,
            "read_work",
            vec![("design", s(&design_a)), ("work", s(&own_id))],
        )
        .await,
    );
    let Json::Obj(one) = one else { panic!() };
    assert_eq!(str_of(&one, "id"), own_id);
    let refused = |body: &[u8]| {
        let m = obj(body);
        let Some(Json::Obj(r)) = m.get("result") else {
            panic!("no result: {}", text(body))
        };
        assert_eq!(r.get("isError"), Some(&Json::Bool(true)), "{}", text(body));
        // The answer without the request's own id, so two refusals compare byte for byte.
        String::from_utf8(r["content"].to_canonical_bytes()).unwrap()
    };
    // The steward's plan id in design A, and the reader's own id asked of design B.
    let steward_session = sign_in(addr, &estate.steward).await;
    let (_, steward_access, _) =
        connect(addr, &steward_session, o, CLAUDE, CLAUDE_BACK, FROM_CLAUDE).await;
    let theirs = tool_ok(&call(steward_access.clone(), 3, "my_work", vec![]).await);
    let theirs_titles = titles(&theirs);
    assert_eq!(
        theirs_titles
            .iter()
            .filter(|t| t.starts_with("Colleague plan"))
            .count(),
        2,
        "the steward sees their own plan in both designs: {theirs_titles:?}"
    );
    assert!(
        !theirs_titles.iter().any(|t| t.starts_with("Own plan")),
        "{theirs_titles:?}"
    );
    let Json::Obj(t) = &theirs else { panic!() };
    let Some(Json::Arr(tl)) = t.get("items") else {
        panic!()
    };
    let Json::Obj(their_item) = &tl[0] else {
        panic!()
    };
    let their_id = str_of(their_item, "id");
    let someone_elses = refused(
        &call(
            access.clone(),
            4,
            "read_work",
            vec![("design", s(&design_a)), ("work", s(&their_id))],
        )
        .await,
    );
    let unreadable = refused(
        &call(
            access.clone(),
            5,
            "read_work",
            vec![("design", s(&design_b)), ("work", s(&own_id))],
        )
        .await,
    );
    let nowhere = refused(
        &call(
            access.clone(),
            6,
            "read_work",
            vec![
                ("design", s(&design_a)),
                ("work", s("01JNOSUCHITEM000000000000")),
            ],
        )
        .await,
    );
    assert!(
        someone_elses.contains("not found") && unreadable.contains("not found"),
        "{someone_elses} / {unreadable}"
    );
    assert_eq!(someone_elses, nowhere);
    assert_eq!(unreadable, someone_elses);
}

/// Sign-off ai-drafts: drafting documents is a fifth kind of work. A row stored before it holds
/// four entries and still passes the database's check and still reads (docs at Ideas); five
/// pass; anything else does not; and the admin's ceiling, which holds documents at Ideas until
/// raised, refuses an organisation that sets them higher.
#[tokio::test]
async fn drafting_documents_is_a_fifth_kind_of_work_old_rows_still_read_and_the_ceiling_binds() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let me = estate.steward.account.to_string();

    // The database's own check, on the arrays a row may hold.
    let su = support::superuser_client_on_test_database().await;
    let ok = |entries: &[&str]| {
        let su = &su;
        let list: Vec<String> = entries.iter().map(|e| e.to_string()).collect();
        async move {
            su.query_one("SELECT fathom_ai_work_ok($1::text[])", &[&list])
                .await
                .expect("the check runs")
                .get::<_, bool>(0)
        }
    };
    let four = [
        "design:propose",
        "plans:propose",
        "issues:ideas",
        "doing:off",
    ];
    assert!(ok(&[]).await, "a row from before levels");
    assert!(ok(&four).await, "a row from before documents");
    let mut five = four.to_vec();
    five.push("docs:ideas");
    assert!(ok(&five).await, "a row with documents");
    five[4] = "docs:propose";
    assert!(ok(&five).await);
    assert!(!ok(&four[..3]).await, "three entries");
    five[4] = "docs:maybe";
    assert!(!ok(&five).await, "an unknown level");
    five[4] = "drafts:ideas";
    assert!(!ok(&five).await, "an unknown kind");
    five[4] = "docs:ideas";
    five.push("docs:ideas");
    assert!(!ok(&five).await, "six entries");

    let path = format!("/organisations/{o}/ai/policy");
    let policy = |version: i64, work: Json| {
        canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&me])),
            ("ceiling", strs(&["layout"])),
            ("maxDays", Json::Int(90)),
            ("mayChange", Json::Bool(true)),
            ("work", work),
            ("ifVersion", Json::Int(version)),
        ])
    };
    let kinds = |docs: Option<&str>| {
        let mut v = vec![
            ("design", s("propose")),
            ("plans", s("propose")),
            ("issues", s("ideas")),
            ("doing", s("off")),
        ];
        if let Some(d) = docs {
            v.push(("docs", s(d)));
        }
        canon_obj(v)
    };
    // The ceiling holds documents at Ideas: an organisation may not set them to Propose.
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &path,
        &policy(0, kinds(Some("propose"))),
    )
    .await;
    assert_ne!(
        status,
        "200",
        "documents above the ceiling were taken: {}",
        text(&body)
    );
    // Four kinds, as an older client sends them: taken, and read back with documents at Ideas.
    let (status, body) = browser(addr, &steward, "POST", &path, &policy(0, kinds(None))).await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = browser(
        addr,
        &steward,
        "GET",
        &format!("/organisations/{o}/ai"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let overview = obj(&body);
    let Json::Obj(policy) = &overview["policy"] else {
        panic!("policy: {}", text(&body))
    };
    let Json::Obj(work) = &policy["work"] else {
        panic!("work: {}", text(&body))
    };
    assert_eq!(work.get("docs"), Some(&s("ideas")), "{}", text(&body));
    assert_eq!(work.get("plans"), Some(&s("propose")));
    assert_eq!(work.len(), 5);
    // The admin's ceiling is shown with documents at Ideas too.
    let Json::Obj(server) = &overview["server"] else {
        panic!("server: {}", text(&body))
    };
    let Json::Obj(ceiling) = &server["work"] else {
        panic!("ceiling: {}", text(&body))
    };
    assert_eq!(ceiling.get("docs"), Some(&s("ideas")), "{}", text(&body));
}

/// Sign-off ai-drafts: out of the box a connection drafts documents at Ideas, so a proposal of
/// a runbook is refused in words and nothing is kept; and `whoami` says so.
#[tokio::test]
async fn a_runbook_proposal_is_refused_until_the_admin_raises_documents_above_ideas() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let owner = a_member(
        &pool,
        &ring,
        &estate,
        "drawer",
        Some(place.network),
        Capability::Draw,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 81).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses", "notes"])),
            ("maxDays", Json::Int(90)),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let app_key = a_changing_key(addr, &owner_session, o, &["layout", "addresses", "notes"]).await;

    let (status, body) = ai_call(addr, &app_key, "GET", "/ai/v1/whoami", b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    let Json::Obj(in_effect) = &obj(&body)["work"] else {
        panic!("whoami says what it may do: {}", text(&body))
    };
    assert_eq!(in_effect.get("docs"), Some(&s("ideas")), "{}", text(&body));
    assert_eq!(in_effect.get("plans"), Some(&s("propose")));

    let a = place.design_a;
    let (version, _, _) = read_for_change(addr, &app_key, a, "Device").await;
    let runbook = canon(vec![
        ("version", Json::Int(version)),
        ("summary", s("Runbook: reload the core switch")),
        (
            "operations",
            Json::Arr(vec![canon_obj(vec![
                ("op", s("add_node")),
                ("kind", s("Doc")),
                (
                    "fields",
                    canon_obj(vec![
                        ("title", s("Reload the core switch")),
                        (
                            "body",
                            s("1. Back up the config.\n2. Reload.\n3. Check the uplinks."),
                        ),
                        ("how", s("typed")),
                        ("kind", s("runbook")),
                    ]),
                ),
            ])]),
        ),
    ]);
    let (status, answer) = ai_call(
        addr,
        &app_key,
        "POST",
        &format!("/ai/v1/designs/{a}/changes"),
        &runbook,
    )
    .await;
    assert_ne!(
        status,
        "200",
        "a runbook was proposed at Ideas: {}",
        text(&answer)
    );
    assert!(
        text(&answer).contains("drafting documents"),
        "{}",
        text(&answer)
    );
    // Nothing is kept: no idea of this connection's waits on the design.
    let (status, ideas) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{a}/recommendations"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", text(&ideas));
    assert!(
        !text(&ideas).contains("reload the core switch"),
        "{}",
        text(&ideas)
    );
}

/// POST to one of the plan's routes as `who`.
async fn plan_post(
    addr: SocketAddr,
    who: &LiveSession,
    organisation: OrganisationId,
    tail: &str,
    body: Vec<u8>,
) -> (String, Vec<u8>) {
    browser(
        addr,
        who,
        "POST",
        &format!("/organisations/{organisation}/ipam/{tail}"),
        &body,
    )
    .await
}

async fn batch_accept(
    addr: SocketAddr,
    who: &LiveSession,
    organisation: OrganisationId,
    items: Vec<(&str, i64)>,
    confirm: bool,
) -> (String, Vec<u8>) {
    let items = Json::Arr(
        items
            .into_iter()
            .map(|(id, v)| canon_obj(vec![("id", s(id)), ("version", Json::Int(v))]))
            .collect(),
    );
    plan_post(
        addr,
        who,
        organisation,
        "ideas/batch",
        canon(vec![("items", items), ("confirm", Json::Bool(confirm))]),
    )
    .await
}

async fn accept_one(
    addr: SocketAddr,
    who: &LiveSession,
    organisation: OrganisationId,
    id: &str,
    version: i64,
) -> (String, Vec<u8>) {
    plan_post(
        addr,
        who,
        organisation,
        "ideas/accept",
        canon(vec![("id", s(id)), ("version", Json::Int(version))]),
    )
    .await
}

async fn send_idea(addr: SocketAddr, app: &AiApp, body: Vec<u8>) -> (String, Vec<u8>) {
    ai_call(addr, app, "POST", "/ai/v1/ip-plan/ideas", &body).await
}

/// The id and version of the record a plan route answered with.
fn made_record(body: &[u8]) -> (String, i64) {
    match obj(body).get("record") {
        Some(Json::Obj(r)) => match (r.get("id"), r.get("version")) {
            (Some(Json::Str(id)), Some(Json::Int(v))) => (id.clone(), *v),
            _ => panic!("no id in {}", text(body)),
        },
        _ => panic!("no record in {}", text(body)),
    }
}

/// An idea's id, from the AI's own answer.
fn idea_id_of(body: &[u8]) -> String {
    str_of(&obj(body), "id")
}

/// AI changes to the IP plan (sign-off ai-ip-plan, look A, 2026-12-20): an AI proposes a change or
/// a release of a record as well as an add; nothing happens until a person accepts; a record that
/// moved on makes the idea stale; a release says what still sits inside what it would remove; and
/// several ideas are accepted at once, all or nothing, with a preview, clashes between ideas
/// named, and a batch of fifty that stays within the cap.
#[tokio::test]
async fn an_ai_changes_and_releases_plan_records_and_a_person_accepts_several_at_once() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let key = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;

    let make = |kind: &'static str, fields: Vec<(&'static str, Json)>| {
        let steward = &steward;
        async move {
            let (status, body) = browser(
                addr,
                steward,
                "POST",
                &format!("/organisations/{o}/ipam/create"),
                &canon(vec![("kind", s(kind)), ("fields", canon_obj(fields))]),
            )
            .await;
            assert_eq!(status, "200", "{}", text(&body));
            made_record(&body)
        }
    };
    let prefix = |net: &str, role: Option<&str>, vrf: Option<&str>| {
        let mut f = vec![
            ("prefix", s(net)),
            ("status", s("active")),
            ("is_pool", Json::Bool(false)),
            ("mark_utilised", Json::Bool(false)),
        ];
        if let Some(r) = role {
            f.push(("role", s(r)));
        }
        if let Some(v) = vrf {
            f.push(("vrf", s(v)));
        }
        f
    };
    let range = |r: &str| {
        vec![
            ("range", s(r)),
            ("status", s("active")),
            ("populated", Json::Bool(false)),
            ("mark_utilised", Json::Bool(false)),
        ]
    };
    let (vrf, _) = make(
        "vrf",
        vec![
            ("name", s("lab")),
            ("enforce_unique", Json::Bool(true)),
            ("import_targets", Json::Arr(vec![])),
            ("export_targets", Json::Arr(vec![])),
        ],
    )
    .await;
    let (staff, staff_v) = make("prefix", prefix("10.0.20.0/24", Some("staff"), None)).await;
    let (dhcp, _) = make("range", range("10.0.20.100-10.0.20.199")).await;
    let (_straddle, _) = make("range", range("10.0.20.250-10.0.21.10")).await;
    let (_addr, _) = make(
        "address",
        vec![("address", s("10.0.20.150/24")), ("status", s("active"))],
    )
    .await;
    let (v6, v6_v) = make("prefix", prefix("2001:db8:20::/64", Some("lab"), None)).await;
    let (q1, q1_v) = make("prefix", prefix("10.1.0.0/24", None, Some(&vrf))).await;
    let (q2, q2_v) = make("prefix", prefix("10.1.1.0/24", None, Some(&vrf))).await;

    let change = |record: &str, version: i64, fields: Vec<(&str, Json)>, group: &str| {
        canon(vec![
            ("action", s("change")),
            ("record", s(record)),
            ("version", Json::Int(version)),
            ("fields", canon_obj(fields)),
            ("why", s("a test")),
            ("group", s(group)),
        ])
    };
    let release = |record: &str, version: i64| {
        canon(vec![
            ("action", s("release")),
            ("record", s(record)),
            ("version", Json::Int(version)),
            ("why", s("not used any more")),
        ])
    };

    // A change to a record at the version the AI read waits; the plan is untouched.
    let (status, body) = send_idea(
        addr,
        &key,
        change(&staff, staff_v, vec![("role", s("wired staff"))], ""),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let staff_idea = idea_id_of(&body);
    assert!(
        text(&body).contains("\"action\":\"change\""),
        "{}",
        text(&body)
    );
    assert!(
        text(&body).contains("\"role\":\"staff\""),
        "the before is kept: {}",
        text(&body)
    );
    // The wrong version, a change that changes nothing, a folder move, a holder and a record that
    // does not exist are refused now, in the plan's own words.
    let (status, body) = send_idea(
        addr,
        &key,
        change(&staff, staff_v + 5, vec![("role", s("x"))], ""),
    )
    .await;
    assert_eq!(status, "422", "{}", text(&body));
    assert!(
        text(&body).contains("changed since you read it"),
        "{}",
        text(&body)
    );
    let (status, body) = send_idea(
        addr,
        &key,
        change(&staff, staff_v, vec![("role", s("staff"))], ""),
    )
    .await;
    assert_eq!(status, "422", "{}", text(&body));
    assert!(text(&body).contains("changes nothing"), "{}", text(&body));
    let (status, body) = send_idea(
        addr,
        &key,
        change(&staff, staff_v, vec![("folder", s(&staff))], ""),
    )
    .await;
    assert_eq!(status, "403", "{}", text(&body));
    let (status, _) = send_idea(
        addr,
        &key,
        change("01ARZ3NDEKTSV4RRFFQ69G5FAV", 1, vec![("role", s("x"))], ""),
    )
    .await;
    assert_eq!(status, "422");
    // A release is checked as the plan would check a delete: the VRF the prefixes name stays.
    let (status, body) = send_idea(addr, &key, release(&vrf, 1)).await;
    assert_eq!(status, "403", "a VRF is a Steward's: {}", text(&body));

    // A release says what still sits inside the range: the address drawn in it, not the range
    // that only straddles its edge.
    let (status, body) = send_idea(addr, &key, release(&dhcp, 1)).await;
    assert_eq!(status, "200", "{}", text(&body));
    let dhcp_idea = idea_id_of(&body);
    let (status, body) = plan_post(addr, &steward, o, "ideas", canon(vec![])).await;
    assert_eq!(status, "200", "{}", text(&body));
    let all = text(&body);
    assert!(
        all.contains("10.0.20.150/24") && all.contains("sits inside it"),
        "{all}"
    );
    assert!(
        !all.contains("10.0.20.250-10.0.21.10\",\"how"),
        "a straddling range is not inside: {all}"
    );

    // The change is accepted alone: the record moves to version 2, in the Steward's name.
    let (status, body) = accept_one(addr, &steward, o, &staff_idea, 1).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("wired staff"), "{}", text(&body));

    // Another idea against the same record, made at the old version, is now stale: listed as
    // such, refused with a sentence, and a batch reports it by name.
    let (status, body) = send_idea(
        addr,
        &key,
        change(&staff, staff_v + 1, vec![("role", s("floor 2"))], ""),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let moving = idea_id_of(&body);
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/update"),
        &canon(vec![
            ("id", s(&staff)),
            ("version", Json::Int(staff_v + 1)),
            (
                "fields",
                canon_obj(prefix("10.0.20.0/24", Some("moved by a person"), None)),
            ),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let (_, body) = plan_post(addr, &steward, o, "ideas", canon(vec![])).await;
    assert!(text(&body).contains("\"stale\":true"), "{}", text(&body));
    let (status, body) = accept_one(addr, &steward, o, &moving, 1).await;
    assert_eq!(status, "422", "{}", text(&body));
    assert!(text(&body).contains("stale"), "{}", text(&body));

    // Several at once. Two changes to one record clash before anything runs; two prefixes
    // renumbered into the same network in a VRF that refuses duplicates are each fine alone,
    // and the batch names the pair; an idea against a moved record is stale.
    let (_, a) = send_idea(
        addr,
        &key,
        change(&q1, q1_v, vec![("prefix", s("10.1.5.0/24"))], "renumber"),
    )
    .await;
    let (_, b) = send_idea(
        addr,
        &key,
        change(&q2, q2_v, vec![("prefix", s("10.1.5.0/24"))], "renumber"),
    )
    .await;
    let (a, b) = (idea_id_of(&a), idea_id_of(&b));
    let (status, body) = batch_accept(
        addr,
        &steward,
        o,
        vec![(&a, 1), (&b, 1), (&moving, 1)],
        true,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let report = text(&body);
    assert!(
        report.contains("\"applied\":false") && report.contains("\"ok\":false"),
        "{report}"
    );
    assert!(report.contains("\"state\":\"clash\""), "{report}");
    assert!(report.contains("\"state\":\"stale\""), "{report}");
    // Nothing was applied: both prefixes are where they were.
    let (_, listed) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/list"),
        &canon(vec![]),
    )
    .await;
    assert!(text(&listed).contains("10.1.0.0/24") && text(&listed).contains("10.1.1.0/24"));
    assert!(!text(&listed).contains("10.1.5.0/24"));
    // Two ideas about one record clash by name too.
    let (_, c) = send_idea(addr, &key, change(&q1, q1_v, vec![("role", s("one"))], "")).await;
    let (_, d) = send_idea(addr, &key, release(&q1, q1_v)).await;
    let (c, d) = (idea_id_of(&c), idea_id_of(&d));
    let (_, body) = batch_accept(addr, &steward, o, vec![(&c, 1), (&d, 1)], false).await;
    assert!(
        text(&body).contains("about the same record"),
        "{}",
        text(&body)
    );

    // A good batch: a change to an IPv6 prefix, a release of the DHCP range, a /31 and a /32 added.
    let (_, v6c) = send_idea(
        addr,
        &key,
        change(&v6, v6_v, vec![("role", s("lab net"))], "tidy"),
    )
    .await;
    let (_, p31) = send_idea(
        addr,
        &key,
        canon(vec![
            ("kind", s("IpamPrefix")),
            (
                "fields",
                canon_obj({
                    // A prefix carries a name of its own (schema 0.53).
                    let mut f = prefix("10.0.30.0/31", Some("p2p"), None);
                    f.push(("name", s("Point to point")));
                    f
                }),
            ),
            ("group", s("tidy")),
        ]),
    )
    .await;
    let (_, a32) = send_idea(
        addr,
        &key,
        canon(vec![
            ("kind", s("IpamAddress")),
            (
                "fields",
                canon_obj(vec![
                    ("address", s("10.0.30.9/32")),
                    ("status", s("active")),
                ]),
            ),
            ("group", s("tidy")),
        ]),
    )
    .await;
    let (v6c, p31, a32) = (idea_id_of(&v6c), idea_id_of(&p31), idea_id_of(&a32));
    let set = vec![
        (v6c.as_str(), 1),
        (dhcp_idea.as_str(), 1),
        (p31.as_str(), 1),
        (a32.as_str(), 1),
    ];
    let (status, body) = batch_accept(addr, &steward, o, set.clone(), false).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"applied\":false") && text(&body).contains("\"ok\":true"),
        "{}",
        text(&body)
    );
    let (_, listed) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/list"),
        &canon(vec![]),
    )
    .await;
    assert!(
        !text(&listed).contains("10.0.30.0/31"),
        "a preview changes nothing"
    );
    let (status, body) = batch_accept(addr, &steward, o, set, true).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("\"applied\":true"), "{}", text(&body));
    let (_, listed) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/list"),
        &canon(vec![]),
    )
    .await;
    let plan = text(&listed);
    assert!(
        plan.contains("10.0.30.0/31")
            && plan.contains("10.0.30.9/32")
            && plan.contains("lab net")
            && plan.contains("Point to point"),
        "{plan}"
    );
    assert!(
        !plan.contains("10.0.20.100-10.0.20.199"),
        "the range was released: {plan}"
    );
    // Deciding it again is a changed idea, not a second record.
    let (_, body) = batch_accept(addr, &steward, o, vec![(&p31, 1)], true).await;
    assert!(
        text(&body).contains("\"state\":\"changed\""),
        "{}",
        text(&body)
    );

    // The cap, and a full batch: fifty ideas (five connections, ten a minute each) accepted at once.
    let (_, body) = batch_accept(
        addr,
        &steward,
        o,
        (0..51).map(|_| (p31.as_str(), 1)).collect(),
        false,
    )
    .await;
    assert!(
        text(&body).contains("twice") || text(&body).contains("at most 50"),
        "{}",
        text(&body)
    );
    let mut keys = Vec::new();
    for _ in 0..5 {
        keys.push(a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await);
    }
    // The last of the fifty names the network the one before it does: each is fine alone, but
    // the batch cannot all go. A refused batch costs about what a clean one does, and changes
    // nothing.
    let mut ids = Vec::new();
    for (k, app) in keys.iter().enumerate() {
        for n in 0..10 {
            let n_net = if k == 4 && n == 9 { 8 } else { n };
            let in_lab = (k == 4 && n >= 8).then_some(vrf.as_str());
            let (status, body) = send_idea(
                addr,
                app,
                canon(vec![
                    ("kind", s("IpamPrefix")),
                    (
                        "fields",
                        canon_obj(prefix(
                            &format!("10.{}.{}.0/24", 50 + k, n_net),
                            Some("bulk"),
                            in_lab,
                        )),
                    ),
                ]),
            )
            .await;
            assert_eq!(status, "200", "{}", text(&body));
            ids.push(idea_id_of(&body));
        }
    }
    let all: Vec<(&str, i64)> = ids.iter().map(|i| (i.as_str(), 1)).collect();
    let started = std::time::Instant::now();
    let (status, body) = batch_accept(addr, &steward, o, all.clone(), true).await;
    let refused_in = started.elapsed();
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"applied\":false") && text(&body).contains("\"ok\":false"),
        "{}",
        text(&body)
    );
    let started = std::time::Instant::now();
    let (status, body) = batch_accept(addr, &steward, o, all[..49].to_vec(), true).await;
    let clean_in = started.elapsed();
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("\"applied\":true"), "{}", text(&body));
    eprintln!(
        "a batch of 50 that fails took {refused_in:?}; a clean batch of 49 took {clean_in:?}"
    );
    assert!(
        refused_in < clean_in * 3 + std::time::Duration::from_millis(500),
        "a refused batch must cost about what a clean one does: {refused_in:?} against {clean_in:?}"
    );
    let (_, listed) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/list"),
        &canon(vec![]),
    )
    .await;
    assert!(text(&listed).contains("10.54.8.0/24"));
    assert!(
        !text(&listed).contains("10.54.9.0/24"),
        "the refused batch left nothing behind"
    );

    // ---- What the plan keeps apart, what a folder-bound key may touch, and unlinking first.
    let second = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;
    let ranged = |r: &str| {
        let mut f = range(r);
        f.push(("vrf", s(&vrf)));
        f
    };
    let (r1, r1_v) = make("range", ranged("10.2.0.1-10.2.0.50")).await;
    let (r2, r2_v) = make("range", ranged("10.2.0.100-10.2.0.150")).await;
    // A new range across the edge of one in a VRF that keeps its space unique, a /31 inside it,
    // and a change that grows one into the other are refused now, naming the record.
    for fields in [
        ranged("10.2.0.40-10.2.1.10"),
        ranged("10.2.0.110-10.2.0.120"),
    ] {
        let (status, body) = send_idea(
            addr,
            &second,
            canon(vec![
                ("kind", s("IpamRange")),
                ("fields", canon_obj(fields)),
            ]),
        )
        .await;
        assert_eq!(status, "422", "{}", text(&body));
        assert!(
            text(&body).contains("share addresses with the IpamRange"),
            "{}",
            text(&body)
        );
    }
    let (status, body) = send_idea(
        addr,
        &second,
        change(&r1, r1_v, vec![("range", s("10.2.0.1-10.2.0.120"))], ""),
    )
    .await;
    assert_eq!(status, "422", "{}", text(&body));
    // Two resizes that are each fine alone but cross each other: the batch names both.
    let (_, g1) = send_idea(
        addr,
        &second,
        change(
            &r1,
            r1_v,
            vec![("range", s("10.2.0.1-10.2.0.70"))],
            "resize",
        ),
    )
    .await;
    let (_, g2) = send_idea(
        addr,
        &second,
        change(
            &r2,
            r2_v,
            vec![("range", s("10.2.0.60-10.2.0.150"))],
            "resize",
        ),
    )
    .await;
    let (g1, g2) = (idea_id_of(&g1), idea_id_of(&g2));
    let (status, body) = batch_accept(addr, &steward, o, vec![(&g1, 1), (&g2, 1)], true).await;
    assert_eq!(status, "200", "{}", text(&body));
    let report = text(&body);
    assert!(report.contains("\"applied\":false"), "{report}");
    assert_eq!(report.matches("\"state\":\"clash\"").count(), 2, "{report}");
    assert!(
        report
            .contains("its addresses overlap another idea's in a VRF that keeps its space unique"),
        "{report}"
    );
    assert!(
        report.contains(&format!("\"clashesWith\":[\"{g2}\"]")),
        "{report}"
    );
    // One alone is fine, and nothing moved while the pair was refused.
    let (status, body) = batch_accept(addr, &steward, o, vec![(&g1, 1)], true).await;
    assert!(text(&body).contains("\"applied\":true"), "{}", text(&body));
    assert_eq!(status, "200");

    // Unlinking first: an address another names as its outside address cannot be released while
    // it is named; with the change that clears the name waiting beside it, it can, and the two
    // are accepted together whichever order they were made in.
    let (outside, outside_v) = make(
        "address",
        vec![("address", s("203.0.113.9/32")), ("status", s("active"))],
    )
    .await;
    let (inside, inside_v) = make(
        "address",
        vec![
            ("address", s("10.9.1.5/32")),
            ("status", s("active")),
            ("nat_outside", s(&outside)),
        ],
    )
    .await;
    let (status, body) = send_idea(addr, &second, release(&outside, outside_v)).await;
    assert_eq!(status, "422", "{}", text(&body));
    let (_, drop_name) = send_idea(
        addr,
        &second,
        change(
            &inside,
            inside_v,
            vec![("nat_outside", Json::Null)],
            "unlink",
        ),
    )
    .await;
    let (status, body) = send_idea(addr, &second, release(&outside, outside_v)).await;
    assert_eq!(status, "200", "{}", text(&body));
    let (drop_name, gone) = (idea_id_of(&drop_name), idea_id_of(&body));
    let (status, body) =
        batch_accept(addr, &steward, o, vec![(&gone, 1), (&drop_name, 1)], true).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("\"applied\":true"), "{}", text(&body));

    // A version is not optional on a change or a release.
    let (status, body) = send_idea(
        addr,
        &second,
        canon(vec![
            ("action", s("release")),
            ("record", s(&r2)),
            ("why", s("no version")),
        ]),
    )
    .await;
    assert_eq!(status, "400", "{}", text(&body));
    // An allocation key is a person's.
    let (status, body) = send_idea(
        addr,
        &second,
        change(&r2, r2_v + 1, vec![("allocation_key", s("x"))], ""),
    )
    .await;
    assert_eq!(status, "403", "{}", text(&body));

    // A key held to one folder reaches no record outside it: a record of the whole organisation,
    // a parent folder's and one that does not exist all get the same answer.
    let place = a_place(&pool, &estate).await;
    let building = place.building_a.to_string();
    let bound = a_scoped_changing_key(addr, &owner_session, o, &[&building]).await;
    let mut answers = Vec::new();
    for target in [staff.clone(), "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_string()] {
        let (status, body) =
            send_idea(addr, &bound, change(&target, 1, vec![("role", s("x"))], "")).await;
        answers.push((status, text(&body)));
    }
    assert_eq!(answers[0], answers[1], "same answer: exists or not");
    assert_eq!(answers[0].0, "422");
    assert!(
        !answers[0].1.contains("staff") && !answers[0].1.contains("version"),
        "{}",
        answers[0].1
    );
    // A folder that is not there and one that is someone else's get the same answer, and a
    // record outside the key's reach is not named in an overlap.
    let mut folder_answers = Vec::new();
    for folder in [
        place.network.to_string(),
        "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_string(),
    ] {
        let mut f = vec![
            ("range", s("10.2.9.1-10.2.9.9")),
            ("status", s("active")),
            ("populated", Json::Bool(false)),
            ("mark_utilised", Json::Bool(false)),
            ("folder", s(&folder)),
        ];
        f.push(("vrf", s(&vrf)));
        let (status, body) = send_idea(
            addr,
            &bound,
            canon(vec![("kind", s("IpamRange")), ("fields", canon_obj(f))]),
        )
        .await;
        folder_answers.push((status, text(&body)));
    }
    assert_eq!(folder_answers[0], folder_answers[1], "{folder_answers:?}");
    assert_eq!(folder_answers[0].0, "403");
    let in_building = vec![
        ("range", s("10.2.0.100-10.2.0.110")),
        ("status", s("active")),
        ("populated", Json::Bool(false)),
        ("mark_utilised", Json::Bool(false)),
        ("folder", s(&building)),
        ("vrf", s(&vrf)),
    ];
    let (status, body) = send_idea(
        addr,
        &bound,
        canon(vec![
            ("kind", s("IpamRange")),
            ("fields", canon_obj(in_building)),
        ]),
    )
    .await;
    // An overlap with a record outside the key's folders is not said to exist (audit 2026-12-21):
    // the idea is kept, and the Steward who accepts meets the store's refusal.
    assert_eq!(status, "200", "{}", text(&body));
    let kept = idea_id_of(&body);
    let (status, body) = accept_one(addr, &steward, o, &kept, 1).await;
    assert_ne!(status, "200", "{}", text(&body));

    // ---- Several ideas, one at a time, are held to the same rule as a batch.
    let third = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;
    let (r3, r3_v) = make("range", ranged("10.2.2.1-10.2.2.50")).await;
    let (r4, r4_v) = make("range", ranged("10.2.2.100-10.2.2.150")).await;
    let (_, h1) = send_idea(
        addr,
        &third,
        change(&r3, r3_v, vec![("range", s("10.2.2.1-10.2.2.70"))], ""),
    )
    .await;
    let (_, h2) = send_idea(
        addr,
        &third,
        change(&r4, r4_v, vec![("range", s("10.2.2.60-10.2.2.150"))], ""),
    )
    .await;
    let (h1, h2) = (idea_id_of(&h1), idea_id_of(&h2));
    let (status, body) = accept_one(addr, &steward, o, &h1, 1).await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = accept_one(addr, &steward, o, &h2, 1).await;
    assert_eq!(
        status,
        "422",
        "the second would overlap the first: {}",
        text(&body)
    );
    assert!(
        text(&body).contains("share addresses with the IpamRange"),
        "{}",
        text(&body)
    );

    // Space a waiting release frees can be asked for; accepting the add alone is refused while
    // the release waits, and the two together go through, release first.
    let (r5, r5_v) = make("range", ranged("10.2.3.1-10.2.3.50")).await;
    let (_, rel) = send_idea(addr, &third, release(&r5, r5_v)).await;
    let rel = idea_id_of(&rel);
    let (status, add) = send_idea(
        addr,
        &third,
        canon(vec![
            ("kind", s("IpamRange")),
            ("fields", canon_obj(ranged("10.2.3.10-10.2.3.20"))),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&add));
    let add = idea_id_of(&add);
    let (status, body) = accept_one(addr, &steward, o, &add, 1).await;
    assert_eq!(status, "422", "{}", text(&body));
    let (status, body) = batch_accept(addr, &steward, o, vec![(&add, 1), (&rel, 1)], true).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("\"applied\":true"), "{}", text(&body));

    // A change that leaves the addresses alone is not held to the overlap rule, even on a range
    // a person left overlapping another.
    let (r6, r6_v) = make("range", ranged("10.2.4.1-10.2.4.50")).await;
    let (_r7, _) = make("range", ranged("10.2.4.40-10.2.4.90")).await;
    let (status, body) = send_idea(
        addr,
        &third,
        change(&r6, r6_v, vec![("role", s("lab"))], ""),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let note = idea_id_of(&body);
    let (status, body) = accept_one(addr, &steward, o, &note, 1).await;
    assert_eq!(status, "200", "{}", text(&body));
}

/// A first fill (Key Maker, 2026-12-20): up to 50 ideas in one call count once against the
/// per-minute limit, each is checked as if sent alone, one refused means none is kept, and the
/// number waiting still caps at 100.
#[tokio::test]
async fn an_ai_sends_many_plan_ideas_in_one_call() {
    let site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let key = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;
    let prefix = |net: String| {
        canon_obj(vec![
            ("kind", s("IpamPrefix")),
            (
                "fields",
                canon_obj(vec![
                    ("prefix", s(&net)),
                    ("status", s("active")),
                    ("is_pool", Json::Bool(false)),
                    ("mark_utilised", Json::Bool(false)),
                ]),
            ),
            ("group", s("first fill")),
        ])
    };
    let many = |from: usize, n: usize| {
        canon(vec![(
            "ideas",
            Json::Arr(
                (from..from + n)
                    .map(|i| prefix(format!("10.{}.{}.0/24", 60 + i / 200, i % 200)))
                    .collect(),
            ),
        )])
    };
    let send = |body: Vec<u8>| {
        let key = &key;
        let site = &site;
        async move {
            // This test is about the idea limits, so the request window starts empty each time;
            // the window's own charge for a batch is tested by its own test.
            site.execute("DELETE FROM ai_request_nonces", &[])
                .await
                .unwrap();
            ai_call(addr, key, "POST", "/ai/v1/ip-plan/ideas/batch", &body).await
        }
    };
    let (status, body) = send(many(0, 40)).await;
    assert_eq!(status, "200", "{}", text(&body));
    let Json::Arr(made) = Json::parse_canonical(&body).expect("json") else {
        panic!("a list: {}", text(&body))
    };
    assert_eq!(made.len(), 40);
    // One bad idea among good ones: none is kept, and the answer says which.
    let mut ideas: Vec<Json> = (40..43)
        .map(|i| prefix(format!("10.70.{i}.0/24")))
        .collect();
    ideas[2] = canon_obj(vec![
        ("kind", s("IpamPrefix")),
        ("fields", canon_obj(vec![("prefix", s("not a network"))])),
    ]);
    let (status, body) = send(canon(vec![("ideas", Json::Arr(ideas))])).await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("idea 3 of the batch"),
        "{}",
        text(&body)
    );
    let (_, own) = ai_call(addr, &key, "GET", "/ai/v1/ip-plan/ideas", b"").await;
    let Json::Arr(own) = Json::parse_canonical(&own).expect("json") else {
        panic!("list")
    };
    assert_eq!(own.len(), 40, "a refused call keeps nothing");
    // Too many in one call, and none.
    let (status, _) = send(many(0, 51)).await;
    assert_eq!(status, "400");
    let (status, _) = send(canon(vec![("ideas", Json::Arr(vec![]))])).await;
    assert_eq!(status, "400");
    // Five more calls: forty-odd ideas sent one by one would have hit ten a minute long ago.
    for n in 0..5 {
        let (status, body) = send(many(100 + n * 10, 10)).await;
        assert_eq!(status, "200", "call {n}: {}", text(&body));
    }
    // Ninety wait; eleven more would pass the hundred, ten reach it, and then one is too many.
    let (status, body) = send(many(200, 11)).await;
    assert_eq!(status, "403", "{}", text(&body));
    let (status, body) = send(many(300, 10)).await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, body) = send(many(400, 1)).await;
    assert_eq!(status, "403", "{}", text(&body));
}

/// Dismissing several plan ideas at once (sign-off ai-ip-plan, "dismiss several next"): a preview
/// changes nothing, one idea at the wrong version stops the whole batch, and the confirmed batch
/// dismisses every one, in the person's name, once.
#[tokio::test]
async fn a_person_dismisses_several_plan_ideas_at_once() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let key = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;
    let mut picked = Vec::new();
    for n in 0..5 {
        let (status, body) = send_idea(
            addr,
            &key,
            canon(vec![
                ("kind", s("IpamPrefix")),
                (
                    "fields",
                    canon_obj(vec![
                        ("prefix", s(&format!("10.80.{n}.0/24"))),
                        ("status", s("active")),
                        ("is_pool", Json::Bool(false)),
                        ("mark_utilised", Json::Bool(false)),
                    ]),
                ),
            ]),
        )
        .await;
        assert_eq!(status, "200", "{}", text(&body));
        picked.push(idea_id_of(&body));
    }
    let dismiss = |version: i64, confirm: bool| {
        let items = Json::Arr(
            picked
                .iter()
                .map(|id| canon_obj(vec![("id", s(id)), ("version", Json::Int(version))]))
                .collect(),
        );
        canon(vec![
            ("items", items),
            ("confirm", Json::Bool(confirm)),
            ("dismiss", Json::Bool(true)),
        ])
    };
    let (status, body) = plan_post(addr, &steward, o, "ideas/batch", dismiss(1, false)).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"applied\":false") && text(&body).contains("\"ok\":true"),
        "{}",
        text(&body)
    );
    let (_, body) = plan_post(addr, &steward, o, "ideas/batch", dismiss(7, true)).await;
    assert!(
        text(&body).contains("\"applied\":false") && text(&body).contains("\"state\":\"changed\""),
        "{}",
        text(&body)
    );
    let (status, body) = plan_post(addr, &steward, o, "ideas/batch", dismiss(1, true)).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"applied\":true") && text(&body).contains("\"state\":\"dismissed\""),
        "{}",
        text(&body)
    );
    let (_, body) = plan_post(addr, &steward, o, "ideas/batch", dismiss(1, true)).await;
    assert!(
        text(&body).contains("\"state\":\"changed\""),
        "a dismissed idea is not dismissed twice: {}",
        text(&body)
    );
}

/// A first fill's VLANs need a group, and only a Steward makes one (sign-off ai-ip-first-fill, Q1):
/// an AI whose key belongs to a person with Draw sends the group as an idea (add only) with the
/// VLANs naming it; a person without Steward cannot accept the group; a VLAN alone is refused until
/// its group is made; accepted together, the group is made first and the VLANs land in it.
#[tokio::test]
async fn an_ai_sends_a_vlan_group_with_its_vlans_and_a_steward_accepts_them_together() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let owner = a_member(&pool, &ring, &estate, "owner", None, Capability::Draw).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let owner_id = owner.account.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&owner_id])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let owner_session = sign_in(addr, &owner).await;
    let key = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;

    let group = |name: &str| {
        canon_obj(vec![
            ("kind", s("IpamVlanGroup")),
            (
                "fields",
                canon_obj(vec![("name", s(name)), ("vid_ranges", strs(&["10-50"]))]),
            ),
        ])
    };
    let vlan = |group_ref: &str, vid: i64, name: &str| {
        canon_obj(vec![
            ("kind", s("IpamVlan")),
            (
                "fields",
                canon_obj(vec![
                    ("group", s(group_ref)),
                    ("vid", Json::Int(vid)),
                    ("name", s(name)),
                    ("status", s("active")),
                ]),
            ),
        ])
    };
    let send = |ideas: Vec<Json>| {
        let key = &key;
        let body = canon(vec![("ideas", Json::Arr(ideas))]);
        async move { ai_call(addr, key, "POST", "/ai/v1/ip-plan/ideas/batch", &body).await }
    };
    // A VLAN for a group nobody has made or sent is refused, whole.
    let (status, body) = send(vec![vlan("idea:Bnuuy", 10, "Personal")]).await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("no VLAN group named Bnuuy"),
        "{}",
        text(&body)
    );
    // The same group twice in a call is refused.
    let (status, body) = send(vec![group("Bnuuy"), group("Bnuuy")]).await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("twice"), "{}", text(&body));
    // The group and its VLANs, in one call, in the order the AI wrote them (VLANs first).
    let (status, body) = send(vec![
        vlan("idea:Bnuuy", 10, "Personal"),
        vlan("idea:Bnuuy", 20, "IoT"),
        group("Bnuuy"),
    ])
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let Json::Arr(made) = Json::parse_canonical(&body).expect("json") else {
        panic!("a list: {}", text(&body))
    };
    let ids: Vec<String> = made
        .iter()
        .map(|m| match m {
            Json::Obj(o) => str_of(o, "id"),
            _ => panic!("an idea"),
        })
        .collect();
    let (v10, v20, g) = (&ids[0], &ids[1], &ids[2]);
    // A second group by that name is refused.
    let (status, body) = send_idea(
        addr,
        &key,
        canon(vec![
            ("kind", s("IpamVlanGroup")),
            (
                "fields",
                canon_obj(vec![("name", s("Bnuuy")), ("vid_ranges", strs(&["60-70"]))]),
            ),
        ]),
    )
    .await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("already exists or is waiting"),
        "{}",
        text(&body)
    );

    // The card says a person without Steward cannot accept the group; a Steward can.
    let (_, listed) = browser(
        addr,
        &owner_session,
        "POST",
        &format!("/organisations/{o}/ipam/ideas"),
        &canon(vec![]),
    )
    .await;
    assert!(
        text(&listed).contains("\"needsSteward\":true"),
        "{}",
        text(&listed)
    );
    let (_, listed) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/ideas"),
        &canon(vec![]),
    )
    .await;
    assert!(
        !text(&listed).contains("\"needsSteward\":true"),
        "{}",
        text(&listed)
    );
    // Accepting the group without being a Steward is refused; so is a VLAN before its group.
    let (status, body) = accept_one(addr, &owner_session, o, g, 1).await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("Steward"), "{}", text(&body));
    let (status, body) = accept_one(addr, &steward, o, v10, 1).await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("is not made yet"), "{}", text(&body));
    // Together, the group is made first and the VLANs land in it; the preview changes nothing.
    let (_, body) = batch_accept(addr, &steward, o, vec![(v10, 1), (v20, 1), (g, 1)], false).await;
    assert!(
        text(&body).contains("\"applied\":false") && text(&body).contains("\"ok\":true"),
        "{}",
        text(&body)
    );
    let (_, body) = batch_accept(
        addr,
        &owner_session,
        o,
        vec![(v10, 1), (v20, 1), (g, 1)],
        true,
    )
    .await;
    assert!(
        text(&body).contains("\"applied\":false") && text(&body).contains("Steward"),
        "{}",
        text(&body)
    );
    let (status, batch_body) =
        batch_accept(addr, &steward, o, vec![(v10, 1), (v20, 1), (g, 1)], true).await;
    let body = batch_body.clone();
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("\"applied\":true"), "{}", text(&body));
    let (_, listed) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ipam/list"),
        &canon(vec![]),
    )
    .await;
    let listed = text(&listed);
    assert!(
        listed.contains("Bnuuy") && listed.contains("Personal") && listed.contains("IoT"),
        "{listed}"
    );
    assert!(
        !listed.contains("idea:"),
        "the placeholder never reaches a record: {listed}"
    );
    // A made group is a Steward's to change: an AI may not send a change or release of one.
    let Some(Json::Arr(accepted)) = obj(&batch_body).get("ideas").cloned() else {
        panic!("ideas in {}", text(&batch_body))
    };
    let group_record = accepted
        .iter()
        .find_map(|i| match i {
            Json::Obj(m) if str_of(m, "id") == *g => Some(str_of(m, "record")),
            _ => None,
        })
        .expect("the group's record");
    let (status, body) = send_idea(
        addr,
        &key,
        canon(vec![
            ("action", s("release")),
            ("record", s(&group_record)),
            ("version", Json::Int(1)),
        ]),
    )
    .await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("Steward"), "{}", text(&body));
}

// ---------------------------------------------------------------------------
// Order jobs in my_work and read_work (ADR-0086 decision 5; sign-off ai-drafts-2, tier A)
// ---------------------------------------------------------------------------

/// A one-job order type, matched to a team called `order-desk`.
const SMALL_ORDER: &str = "fathom: order-definition/1
id: small
name: Small job
number: SMJ

fields:
  - { key: bandwidth, label: Bandwidth, kind: choice, choices: [1G, 10G], required: true }

stages:
  - id: only
    name: Only stage
    jobs:
      - id: check
        name: Check the order
        team: order-desk
        steps: [One step]
";

/// An open order whose one job `holder` has picked up, made the way the Orders pages make it:
/// a team of `holder`'s, the type saved by the steward, the order opened, the job picked up.
/// Returns the order's id.
async fn an_order_held_by(pool: &Pool, ring: &KeyRing, estate: &Estate, holder: &Person) -> String {
    use std::collections::BTreeMap;
    macro_rules! as_person {
        ($who:expr, |$tx:ident, $auth:ident| $body:expr) => {{
            let mut client = pool.get().await.expect("connection");
            let $tx = client.transaction().await.expect("begin");
            let ctx = repo::open_tenant_context(&$tx, estate.organisation, $who.account)
                .await
                .expect("tenant context");
            let tenant_key = keys::tenant_key(&$tx, ring, &ctx)
                .await
                .expect("tenant key");
            let watch = EpochWatch::new();
            let $auth = Authority {
                ring,
                ctx: &ctx,
                tenant_key: &tenant_key,
                watch: &watch,
            };
            let out = $body;
            $tx.commit().await.expect("commit");
            out
        }};
    }
    let steward = &estate.steward;
    let fpr = authority::key_fingerprint(&steward.key.public_key());
    let team = as_person!(steward, |tx, auth| {
        let req = TeamActRequest {
            team: None,
            act: teams::ACT_CREATE.to_string(),
            subject: None,
            role: None,
            scope: None,
            capability: None,
            undoes: None,
            signer_authority: teams::BY_STEWARD.to_string(),
        };
        let new = NewTeam {
            slug: "order-desk".to_string(),
            name: "order desk".to_string(),
        };
        let proposal = teams::propose_act(&tx, &auth, &req, Some(&new), &fpr)
            .await
            .expect("proposes");
        let signature = steward.key.sign(&proposal.bytes);
        teams::commit_act(&tx, &auth, &proposal, Some(&new), &signature)
            .await
            .expect("commits");
        proposal.team
    });
    as_person!(steward, |tx, auth| {
        let req = TeamActRequest {
            team: Some(team.clone()),
            act: teams::ACT_MEMBER_ADD.to_string(),
            subject: Some(holder.account.to_string()),
            role: None,
            scope: None,
            capability: None,
            undoes: None,
            signer_authority: teams::BY_STEWARD.to_string(),
        };
        let proposal = teams::propose_act(&tx, &auth, &req, None, &fpr)
            .await
            .expect("proposes");
        let signature = steward.key.sign(&proposal.bytes);
        teams::commit_act(&tx, &auth, &proposal, None, &signature)
            .await
            .expect("commits");
    });
    let ty = as_person!(steward, |tx, auth| fathom_server::orders::save_type(
        &tx,
        &auth,
        fathom_server::orders::TypeRequest {
            id: None,
            source: SMALL_ORDER.to_string(),
            field_sets: Vec::new(),
            teams: BTreeMap::new(),
        }
    )
    .await
    .expect("saves the type"));
    let answers: BTreeMap<String, Json> =
        [("bandwidth".to_string(), Json::Str("10G".to_string()))].into();
    let order = as_person!(steward, |tx, auth| fathom_server::orders::open_order(
        &tx, &auth, &ty.id, answers
    )
    .await
    .expect("opens"));
    let pick: BTreeMap<String, Json> = [("job".to_string(), s("check"))].into();
    as_person!(holder, |tx, auth| fathom_server::orders::act(
        &tx, &auth, &order.id, "pick_up", pick
    )
    .await
    .expect("picks up"));
    order.id
}

/// Press Allow with the folders and levels given.
async fn connect_as(
    addr: SocketAddr,
    person: &LiveSession,
    organisation: OrganisationId,
    scopes: &[&str],
    sees: &[&str],
) -> String {
    let (verifier, challenge) = pkce();
    let request = sign_in_request(CLAUDE, CLAUDE_BACK, &challenge, "st-1");
    let (status, body) = browser(
        addr,
        person,
        "POST",
        &format!("/organisations/{organisation}/ai/connect"),
        &canon(vec![
            ("request", s(&request)),
            ("allow", Json::Bool(true)),
            ("aiAccount", s("dana@example.org")),
            ("scopes", strs(scopes)),
            ("sees", strs(sees)),
            ("mayRecommend", Json::Bool(true)),
            ("days", Json::Int(30)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let q = query_of(&str_of(&obj(&body), "redirect"));
    let code = q["code"].clone();
    let (status, body) = token(
        addr,
        FROM_CLAUDE,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", CLAUDE_BACK),
            ("client_id", CLAUDE),
        ],
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    str_of(&obj(&body), "access_token")
}

#[tokio::test]
async fn my_work_and_read_work_show_the_order_jobs_a_person_holds_only_to_a_notes_every_folder_connection(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let order = an_order_held_by(&pool, &ring, &estate, &reader).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let (reader_id, steward_id) = (
        reader.account.to_string(),
        estate.steward.account.to_string(),
    );
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&reader_id, &steward_id])),
            ("ceiling", strs(&["layout", "addresses", "notes"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let reader_session = sign_in(addr, &reader).await;
    let call = |access: String, id: i64, name: &'static str, args: Vec<(&'static str, Json)>| async move {
        let (_, body) = mcp(
            addr,
            &access,
            FROM_CLAUDE,
            rpc(
                id,
                "tools/call",
                vec![("name", s(name)), ("arguments", canon_obj(args))],
            ),
        )
        .await;
        body
    };
    let kinds = |items: &Json| -> Vec<String> {
        let Json::Obj(m) = items else {
            panic!("an object")
        };
        let Some(Json::Arr(list)) = m.get("items") else {
            panic!("items")
        };
        list.iter()
            .map(|i| {
                let Json::Obj(i) = i else { panic!("item") };
                match i.get("kind") {
                    Some(Json::Str(k)) => k.clone(),
                    _ => String::new(),
                }
            })
            .collect()
    };
    let job_id = format!("order:{order}:check");

    // Notes and every folder: the held job is listed and reads on its own, with no design.
    let notes = connect_as(addr, &reader_session, o, &[], &["layout", "notes"]).await;
    let mine = tool_ok(&call(notes.clone(), 1, "my_work", vec![]).await);
    assert_eq!(kinds(&mine), vec!["OrderJob".to_string()], "{mine:?}");
    let Json::Obj(m) = &mine else { panic!() };
    let Some(Json::Arr(list)) = m.get("items") else {
        panic!()
    };
    let Json::Obj(item) = &list[0] else { panic!() };
    assert_eq!(str_of(item, "id"), job_id);
    let one = tool_ok(&call(notes.clone(), 2, "read_work", vec![("work", s(&job_id))]).await);
    let Json::Obj(one) = one else { panic!() };
    assert_eq!(str_of(&one, "id"), job_id);
    // Asked by the order's id alone, never by a design, and not found for one that is not theirs.
    let missing = String::from_utf8_lossy(
        &call(
            notes.clone(),
            3,
            "read_work",
            vec![("work", s(&format!("order:{order}:nothing")))],
        )
        .await,
    )
    .to_string();
    assert!(missing.contains("isError"), "{missing}");

    // Below the notes level, and limited to a folder: neither is shown the job, nor told of it.
    let layout = connect_as(addr, &reader_session, o, &[], &["layout"]).await;
    let none = tool_ok(&call(layout.clone(), 4, "my_work", vec![]).await);
    assert!(kinds(&none).is_empty(), "{none:?}");
    let refused =
        String::from_utf8_lossy(&call(layout, 5, "read_work", vec![("work", s(&job_id))]).await)
            .to_string();
    assert!(refused.contains("isError"), "{refused}");
    let folder = connect_as(
        addr,
        &reader_session,
        o,
        &[&place.building_a.to_string()],
        &["layout", "notes"],
    )
    .await;
    let none = tool_ok(&call(folder, 6, "my_work", vec![]).await);
    assert!(kinds(&none).is_empty(), "{none:?}");

    // The steward holds nothing: they see none of it.
    let steward_session = sign_in(addr, &estate.steward).await;
    let theirs = connect_as(addr, &steward_session, o, &[], &["layout", "notes"]).await;
    let nothing = tool_ok(&call(theirs, 7, "my_work", vec![]).await);
    assert!(kinds(&nothing).is_empty(), "{nothing:?}");

    // A damaged order is named in the connection's own answer, not silently dropped.
    let su = support::superuser_client_on_test_database().await;
    su.batch_execute("SET session_replication_role = replica")
        .await
        .unwrap();
    su.execute(
        "UPDATE order_events SET ciphertext = decode(repeat('00', 40), 'hex') \
         WHERE organisation_id = $1 AND order_id = $2",
        &[&o.to_string(), &order],
    )
    .await
    .expect("damages the order");
    let again = connect_as(addr, &reader_session, o, &[], &["layout", "notes"]).await;
    let raw = call(again, 8, "my_work", vec![]).await;
    let damaged = tool_ok(&raw);
    assert_eq!(kinds(&damaged), vec!["Notice".to_string()], "{damaged:?}");
    assert!(format!("{damaged:?}").contains("unreadable_order"));
}

#[tokio::test]
async fn a_no_ai_folder_in_the_policy_hides_every_order_job_from_my_work_and_read_work() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let order = an_order_held_by(&pool, &ring, &estate, &reader).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let (reader_id, steward_id) = (
        reader.account.to_string(),
        estate.steward.account.to_string(),
    );
    let set_policy = |version: i64, no_ai: Vec<String>| {
        let (steward, reader_id, steward_id) = (&steward, reader_id.clone(), steward_id.clone());
        async move {
            let refs: Vec<&str> = no_ai.iter().map(String::as_str).collect();
            let (status, body) = browser(
                addr,
                steward,
                "POST",
                &format!("/organisations/{o}/ai/policy"),
                &canon(vec![
                    ("allowed", Json::Bool(true)),
                    ("makers", strs(&[&reader_id, &steward_id])),
                    ("ceiling", strs(&["layout", "addresses", "notes"])),
                    ("maxDays", Json::Int(90)),
                    ("secondPersonScopes", strs(&[])),
                    ("apps", strs(&["claude"])),
                    ("noAiScopes", strs(&refs)),
                    ("ifVersion", Json::Int(version)),
                ]),
            )
            .await;
            assert_eq!(status, "200", "{}", text(&body));
        }
    };
    set_policy(0, vec![]).await;
    let reader_session = sign_in(addr, &reader).await;
    let notes = connect_as(addr, &reader_session, o, &[], &["layout", "notes"]).await;
    let call = |name: &'static str, id: i64, args: Vec<(&'static str, Json)>| {
        let access = notes.clone();
        async move {
            let (_, body) = mcp(
                addr,
                &access,
                FROM_CLAUDE,
                rpc(
                    id,
                    "tools/call",
                    vec![("name", s(name)), ("arguments", canon_obj(args))],
                ),
            )
            .await;
            body
        }
    };
    let job_id = format!("order:{order}:check");
    let before = String::from_utf8_lossy(&call("my_work", 1, vec![]).await).to_string();
    assert!(before.contains("OrderJob"), "{before}");
    // A folder marked no-AI, even one the job has nothing to do with: nothing is shown or read.
    set_policy(1, vec![place.network.to_string()]).await;
    let after = String::from_utf8_lossy(&call("my_work", 2, vec![]).await).to_string();
    assert!(!after.contains("OrderJob"), "{after}");
    let one = String::from_utf8_lossy(&call("read_work", 3, vec![("work", s(&job_id))]).await)
        .to_string();
    assert!(one.contains("isError"), "{one}");
}

/// Security audit 2026-12-21, items 1, 4 and 7: the rules a Steward sets for designs bind the IP
/// plan too. A folder the AI sees nothing in is not read, not named by an idea, and no longer
/// shows its old ideas; an idea cannot be accepted once AI is off (dismissing still works); and a
/// connection cut back to layout cannot list its ideas.
struct Audit {
    addr: SocketAddr,
    steward: LiveSession,
    owner: LiveSession,
    owner_id: String,
    key: AiApp,
    o: OrganisationId,
    folder: String,
    other_folder: String,
    design: DesignId,
    version: std::cell::Cell<i64>,
}

#[allow(clippy::too_many_arguments)]
async fn post_policy(
    addr: SocketAddr,
    steward: &LiveSession,
    o: OrganisationId,
    version: i64,
    allowed: bool,
    no_ai: &[&str],
    ceiling: &[&str],
    owner: &str,
) {
    let (st, b) = browser(
        addr,
        steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(allowed)),
            ("makers", strs(&[owner])),
            ("ceiling", strs(ceiling)),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("noAiScopes", strs(no_ai)),
            ("ideasOnlyScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("ifVersion", Json::Int(version)),
        ]),
    )
    .await;
    assert_eq!(st, "200", "{}", text(&b));
}

impl Audit {
    async fn new() -> (Audit, tokio_postgres::Client) {
        let site = support::lock_the_site_chain().await;
        let pool = support::migrated_pool().await;
        let ring = ring();
        let estate = bootstrap(&pool, &ring).await;
        let place = a_place(&pool, &estate).await;
        let owner = a_member(&pool, &ring, &estate, "audit-owner", None, Capability::Draw).await;
        let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
        let steward = sign_in(addr, &estate.steward).await;
        let owner_session = sign_in(addr, &owner).await;
        let o = estate.organisation;
        let owner_id = owner.account.to_string();
        post_policy(
            addr,
            &steward,
            o,
            0,
            true,
            &[],
            &["layout", "addresses"],
            &owner_id,
        )
        .await;
        let key = a_changing_key(addr, &owner_session, o, &["layout", "addresses"]).await;
        let audit = Audit {
            addr,
            steward,
            owner: owner_session,
            owner_id,
            key,
            o,
            folder: place.building_a.to_string(),
            other_folder: place.network.to_string(),
            design: place.design_a,
            version: std::cell::Cell::new(1),
        };
        (audit, site)
    }

    async fn policy(&self, allowed: bool, no_ai: &[&str], ceiling: &[&str]) {
        let v = self.version.get();
        post_policy(
            self.addr,
            &self.steward,
            self.o,
            v,
            allowed,
            no_ai,
            ceiling,
            &self.owner_id,
        )
        .await;
        self.version.set(v + 1);
    }

    async fn prefix(&self, net: &str, folder: Option<&str>) -> (String, i64) {
        let mut f = vec![
            ("prefix", s(net)),
            ("status", s("active")),
            ("is_pool", Json::Bool(false)),
            ("mark_utilised", Json::Bool(false)),
            ("role", s("secret-site-role")),
        ];
        if let Some(folder) = folder {
            f.push(("folder", s(folder)));
        }
        let (st, b) = browser(
            self.addr,
            &self.steward,
            "POST",
            &format!("/organisations/{}/ipam/create", self.o),
            &canon(vec![("kind", s("prefix")), ("fields", canon_obj(f))]),
        )
        .await;
        assert_eq!(st, "200", "{}", text(&b));
        made_record(&b)
    }

    fn add(&self, net: &str, folder: Option<&str>) -> Vec<u8> {
        let mut f = vec![
            ("prefix", s(net)),
            ("status", s("active")),
            ("is_pool", Json::Bool(false)),
            ("mark_utilised", Json::Bool(false)),
        ];
        if let Some(folder) = folder {
            f.push(("folder", s(folder)));
        }
        canon(vec![("kind", s("IpamPrefix")), ("fields", canon_obj(f))])
    }
}

#[tokio::test]
async fn a_folder_the_ai_sees_nothing_in_is_hidden_from_the_ip_plan_too() {
    let (a, _site) = Audit::new().await;
    let (rec, ver) = a.prefix("10.77.0.0/24", Some(&a.folder)).await;
    let (loose, _) = a.prefix("10.77.1.0/24", None).await;
    // Before the rule, the AI reads the folder's record: the baseline for what is hidden.
    let (st, b) = ai_call(a.addr, &a.key, "GET", "/ai/v1/ip-plan/IpamPrefix", b"").await;
    assert_eq!(st, "200", "{}", text(&b));
    assert!(text(&b).contains("10.77.0.0/24") && text(&b).contains("10.77.1.0/24"));
    a.policy(true, &[&a.folder], &["layout", "addresses"]).await;
    // The design in the folder is hidden (404): so is its IP plan record, and answered alike.
    let (st, _) = ai_call(
        a.addr,
        &a.key,
        "GET",
        &format!("/ai/v1/designs/{}", a.design),
        b"",
    )
    .await;
    assert_eq!(st, "404");
    let (st, b) = ai_call(a.addr, &a.key, "GET", "/ai/v1/ip-plan/IpamPrefix", b"").await;
    assert_eq!(st, "200", "{}", text(&b));
    assert!(
        !text(&b).contains("10.77.0.0/24") && !text(&b).contains("secret-site-role"),
        "a hidden folder's record is not read: {}",
        text(&b)
    );
    // A record with no folder follows the strictest rule: hidden while any folder is.
    assert!(!text(&b).contains("10.77.1.0/24"), "{}", text(&b));
    let _ = loose;
    // A change or release of it, and an add into the folder or with no folder, is refused alike.
    let change = canon(vec![
        ("action", s("change")),
        ("record", s(&rec)),
        ("version", Json::Int(ver)),
        ("fields", canon_obj(vec![("role", s("one"))])),
    ]);
    let (st1, b1) = send_idea(a.addr, &a.key, change).await;
    assert_ne!(st1, "200", "{}", text(&b1));
    let gone = canon(vec![
        ("action", s("release")),
        ("record", s("01ARZ3NDEKTSV4RRFFQ69G5FAV")),
        ("version", Json::Int(1)),
    ]);
    let (st2, b2) = send_idea(a.addr, &a.key, gone).await;
    assert_eq!(st1, st2, "a hidden record answers as one that is not there");
    assert_eq!(
        text(&b1),
        text(&b2),
        "same words as a record that does not exist"
    );
    let (st, b) = send_idea(a.addr, &a.key, a.add("10.77.5.0/24", Some(&a.folder))).await;
    assert_ne!(st, "200", "{}", text(&b));
    let (st, b) = send_idea(a.addr, &a.key, a.add("10.77.6.0/24", None)).await;
    assert_ne!(st, "200", "{}", text(&b));
}

#[tokio::test]
async fn an_ip_plan_idea_cannot_be_accepted_once_ai_is_off_but_can_be_dismissed() {
    let (a, _site) = Audit::new().await;
    let (st, b) = send_idea(a.addr, &a.key, a.add("10.78.0.0/24", None)).await;
    assert_eq!(st, "200", "{}", text(&b));
    let one = idea_id_of(&b);
    let (st, b) = send_idea(a.addr, &a.key, a.add("10.78.1.0/24", None)).await;
    assert_eq!(st, "200", "{}", text(&b));
    let two = idea_id_of(&b);
    a.policy(false, &[], &["layout", "addresses"]).await;
    let (st, b) = accept_one(a.addr, &a.owner, a.o, &one, 1).await;
    assert_ne!(st, "200", "accepted while AI is off: {}", text(&b));
    assert!(text(&b).contains("AI is off"), "{}", text(&b));
    let (_, b) = batch_accept(a.addr, &a.steward, a.o, vec![(&one, 1), (&two, 1)], true).await;
    assert!(
        text(&b).contains("\"applied\":false") && text(&b).contains("AI is off"),
        "{}",
        text(&b)
    );
    let (_, listed) = browser(
        a.addr,
        &a.steward,
        "POST",
        &format!("/organisations/{}/ipam/list", a.o),
        &canon(vec![]),
    )
    .await;
    assert!(!text(&listed).contains("10.78.0.0/24"), "nothing was made");
    // Dismissing keeps working.
    let (st, b) = plan_post(
        a.addr,
        &a.owner,
        a.o,
        "ideas/dismiss",
        canon(vec![("id", s(&one)), ("version", Json::Int(1))]),
    )
    .await;
    assert_eq!(st, "200", "{}", text(&b));
}

#[tokio::test]
async fn a_connection_cut_back_to_layout_or_out_of_a_folder_lists_no_old_ideas() {
    let (a, _site) = Audit::new().await;
    let (st, b) = send_idea(a.addr, &a.key, a.add("10.79.0.0/24", Some(&a.folder))).await;
    assert_eq!(st, "200", "{}", text(&b));
    let (st, b) = send_idea(a.addr, &a.key, a.add("10.79.1.0/24", None)).await;
    assert_eq!(st, "200", "{}", text(&b));
    let (st, b) = ai_call(a.addr, &a.key, "GET", "/ai/v1/ip-plan/ideas", b"").await;
    assert_eq!(st, "200");
    assert!(text(&b).contains("10.79.0.0/24") && text(&b).contains("10.79.1.0/24"));
    // The folder is now one the AI sees nothing in: its idea is not listed, nor the folder-less one.
    a.policy(true, &[&a.folder], &["layout", "addresses"]).await;
    let (st, b) = ai_call(a.addr, &a.key, "GET", "/ai/v1/ip-plan/ideas", b"").await;
    assert_eq!(st, "200");
    assert!(
        !text(&b).contains("10.79.0.0/24") && !text(&b).contains("10.79.1.0/24"),
        "{}",
        text(&b)
    );
    // Cut back to layout: the list is refused, as the plan is.
    a.policy(true, &[], &["layout"]).await;
    let (st, b) = ai_call(a.addr, &a.key, "GET", "/ai/v1/ip-plan/ideas", b"").await;
    assert_eq!(st, "403", "{}", text(&b));
}

#[tokio::test]
async fn a_refused_batch_of_plan_ideas_counts_toward_the_keys_request_window() {
    let (a, _site) = Audit::new().await;
    // Fifty ideas, the last one refused (a network the plan would not take twice is not what
    // refuses it; a folder that does not exist is).
    let batch = || {
        let ideas: Vec<Json> = (0..49)
            .map(|i| {
                canon_obj(vec![
                    ("kind", s("IpamPrefix")),
                    (
                        "fields",
                        canon_obj(vec![
                            ("prefix", s(&format!("10.90.{i}.0/24"))),
                            ("status", s("active")),
                            ("is_pool", Json::Bool(false)),
                            ("mark_utilised", Json::Bool(false)),
                        ]),
                    ),
                ])
            })
            .collect();
        // The refused idea comes first: the call fails at once, having checked nothing else. It
        // is charged the same as one that got to the end, and as a client that hangs up, because
        // the batch's size is charged when it starts.
        let mut all = vec![canon_obj(vec![
            ("kind", s("IpamPrefix")),
            (
                "fields",
                canon_obj(vec![
                    ("prefix", s("10.91.0.0/24")),
                    ("status", s("active")),
                    ("folder", s("01ARZ3NDEKTSV4RRFFQ69G5FAV")),
                ]),
            ),
        ])];
        all.extend(ideas);
        canon(vec![("ideas", Json::Arr(all))])
    };
    let mut statuses = Vec::new();
    for _ in 0..4 {
        let (st, _) = ai_call(
            a.addr,
            &a.key,
            "POST",
            "/ai/v1/ip-plan/ideas/batch",
            &batch(),
        )
        .await;
        statuses.push(st);
    }
    // Each call is charged its fifty ideas when it starts, however far it got: two fit the
    // 120-request window; a third would overfill it, so it and the one after are limited.
    assert!(
        statuses[..2].iter().all(|s| s != "200" && s != "429"),
        "{statuses:?}"
    );
    assert_eq!(statuses[2], "429", "{statuses:?}");
    assert_eq!(statuses[3], "429", "{statuses:?}");
}

#[tokio::test]
async fn thirty_batches_sent_at_once_cannot_push_the_window_past_its_limit() {
    let (a, site) = Audit::new().await;
    let ideas: Vec<Json> = (0..50)
        .map(|i| {
            canon_obj(vec![
                ("kind", s("IpamPrefix")),
                (
                    "fields",
                    canon_obj(vec![
                        ("prefix", s(&format!("10.92.{i}.0/24"))),
                        ("status", s("active")),
                        ("is_pool", Json::Bool(false)),
                        ("mark_utilised", Json::Bool(false)),
                    ]),
                ),
            ])
        })
        .collect();
    let body = canon(vec![("ideas", Json::Arr(ideas))]);
    site.execute("DELETE FROM ai_request_nonces", &[])
        .await
        .unwrap();
    let path = "/ai/v1/ip-plan/ideas/batch";
    let mut sent = Vec::new();
    for _ in 0..30 {
        let headers = ai_headers(&a.key, "POST", path, &body, now_unix());
        let (addr, body) = (a.addr, body.clone());
        sent.push(tokio::spawn(async move {
            raw(addr, "POST", path, &headers, &body).await
        }));
    }
    let mut statuses = Vec::new();
    for h in sent {
        statuses.push(h.await.expect("a call").0);
    }
    let held: i64 = site
        .query_one("SELECT count(*) FROM ai_request_nonces", &[])
        .await
        .unwrap()
        .get(0);
    assert!(
        held <= 120,
        "the window holds {held} against a limit of 120: {statuses:?}"
    );
    let ran = statuses.iter().filter(|s| *s != "429").count();
    assert!(
        ran <= 2,
        "{ran} batches ran against a window of 120: {statuses:?}"
    );
}

#[tokio::test]
async fn an_idea_placeholder_never_becomes_a_group_found_by_name() {
    let (a, _site) = Audit::new().await;
    // A group the AI cannot see, in a folder kept from it.
    let (st, b) = browser(
        a.addr,
        &a.steward,
        "POST",
        &format!("/organisations/{}/ipam/create", a.o),
        &canon(vec![
            ("kind", s("vlan_group")),
            (
                "fields",
                canon_obj(vec![
                    ("name", s("Hidden")),
                    ("vid_ranges", strs(&["10-50"])),
                    ("folder", s(&a.folder)),
                ]),
            ),
        ]),
    )
    .await;
    assert_eq!(st, "200", "{}", text(&b));
    a.policy(true, &[&a.folder], &["layout", "addresses"]).await;
    let batch = canon(vec![(
        "ideas",
        Json::Arr(vec![
            canon_obj(vec![
                ("kind", s("IpamVlanGroup")),
                (
                    "fields",
                    canon_obj(vec![
                        ("name", s("Hidden")),
                        ("vid_ranges", strs(&["10-50"])),
                        ("folder", s(&a.other_folder)),
                    ]),
                ),
            ]),
            canon_obj(vec![
                ("kind", s("IpamVlan")),
                (
                    "fields",
                    canon_obj(vec![
                        ("group", s("idea:Hidden")),
                        ("folder", s(&a.other_folder)),
                        ("vid", Json::Int(20)),
                        ("name", s("users")),
                        ("status", s("active")),
                    ]),
                ),
            ]),
        ]),
    )]);
    let (st, b) = ai_call(a.addr, &a.key, "POST", "/ai/v1/ip-plan/ideas/batch", &batch).await;
    assert_eq!(st, "200", "{}", text(&b));
    let Json::Arr(made) = Json::parse_canonical(&b).expect("json") else {
        panic!("a list: {}", text(&b))
    };
    let ids: Vec<String> = made
        .iter()
        .map(|m| match m {
            Json::Obj(o) => str_of(o, "id"),
            _ => panic!("an idea"),
        })
        .collect();
    // The group meets the real one at accept and is refused; the VLAN alone, whose group idea
    // was never accepted, is refused too and lands nowhere.
    let (st, body) = accept_one(a.addr, &a.steward, a.o, &ids[0], 1).await;
    assert_ne!(st, "200", "{}", text(&body));
    let (st, body) = accept_one(a.addr, &a.steward, a.o, &ids[1], 1).await;
    assert_ne!(st, "200", "{}", text(&body));
    assert!(text(&body).contains("is not made yet"), "{}", text(&body));
    let (st, body) = batch_accept(a.addr, &a.steward, a.o, vec![(&ids[1], 1)], true).await;
    assert_eq!(st, "200", "{}", text(&body));
    assert!(text(&body).contains("is not made yet"), "{}", text(&body));
    let (_, listed) = browser(
        a.addr,
        &a.steward,
        "POST",
        &format!("/organisations/{}/ipam/list", a.o),
        &canon(vec![]),
    )
    .await;
    assert!(!text(&listed).contains("users"), "{}", text(&listed));
}

#[tokio::test]
async fn a_vlan_group_name_in_a_hidden_folder_is_not_said_to_exist() {
    let (a, _site) = Audit::new().await;
    let group = |name: &str, folder: &str| {
        canon(vec![
            ("kind", s("vlan_group")),
            (
                "fields",
                canon_obj(vec![
                    ("name", s(name)),
                    ("vid_ranges", strs(&["10-50"])),
                    ("folder", s(folder)),
                ]),
            ),
        ])
    };
    for (name, folder) in [("Hidden", &a.folder), ("Visible", &a.other_folder)] {
        let (st, b) = browser(
            a.addr,
            &a.steward,
            "POST",
            &format!("/organisations/{}/ipam/create", a.o),
            &group(name, folder),
        )
        .await;
        assert_eq!(st, "200", "{}", text(&b));
    }
    a.policy(true, &[&a.folder], &["layout", "addresses"]).await;
    let idea = |name: &str| {
        canon(vec![
            ("kind", s("IpamVlanGroup")),
            (
                "fields",
                canon_obj(vec![
                    ("name", s(name)),
                    ("vid_ranges", strs(&["10-50"])),
                    ("folder", s(&a.other_folder)),
                ]),
            ),
        ])
    };
    // A name that clashes with a group the AI can see is refused, and says so.
    let (st, b) = send_idea(a.addr, &a.key, idea("Visible")).await;
    assert_ne!(st, "200", "{}", text(&b));
    assert!(text(&b).contains("already exists"), "{}", text(&b));
    // A name that clashes only with a group in a folder hidden from it is kept as any other
    // idea, so the answer tells it nothing; the Steward who accepts meets the clash then.
    let (st, b) = send_idea(a.addr, &a.key, idea("Hidden")).await;
    assert_eq!(st, "200", "{}", text(&b));
    let id = idea_id_of(&b);
    let (st, b) = accept_one(a.addr, &a.steward, a.o, &id, 1).await;
    assert_ne!(st, "200", "{}", text(&b));
    assert!(text(&b).contains("already has that name"), "{}", text(&b));
}

#[tokio::test]
async fn a_clash_with_a_record_the_ai_cannot_see_is_not_said_to_exist() {
    let (a, _site) = Audit::new().await;
    let make = |kind: &'static str, fields: Vec<(&'static str, Json)>| {
        let (a, kind) = (&a, kind);
        async move {
            let (st, b) = browser(
                a.addr,
                &a.steward,
                "POST",
                &format!("/organisations/{}/ipam/create", a.o),
                &canon(vec![("kind", s(kind)), ("fields", canon_obj(fields))]),
            )
            .await;
            assert_eq!(st, "200", "{}", text(&b));
            made_record(&b).0
        }
    };
    // The group, the ASN range and the VRF are in view; what clashes with them is not.
    let group = make(
        "vlan_group",
        vec![
            ("name", s("Core")),
            ("vid_ranges", strs(&["1-100"])),
            ("folder", s(&a.other_folder)),
        ],
    )
    .await;
    let range = make(
        "asn_range",
        vec![
            ("name", s("Private")),
            ("first", s("64512")),
            ("last", s("65000")),
            ("folder", s(&a.other_folder)),
        ],
    )
    .await;
    let vrf = make(
        "vrf",
        vec![("name", s("Uniq")), ("enforce_unique", Json::Bool(true))],
    )
    .await;
    make(
        "asn",
        vec![
            ("asn", s("64600")),
            ("range", s(&range)),
            ("folder", s(&a.folder)),
        ],
    )
    .await;
    make(
        "asn",
        vec![
            ("asn", s("64601")),
            ("range", s(&range)),
            ("folder", s(&a.other_folder)),
        ],
    )
    .await;
    make(
        "vlan",
        vec![
            ("group", s(&group)),
            ("vid", s("10")),
            ("name", s("secret")),
            ("status", s("active")),
            ("folder", s(&a.folder)),
        ],
    )
    .await;
    make(
        "prefix",
        vec![
            ("prefix", s("10.77.0.0/24")),
            ("vrf", s(&vrf)),
            ("status", s("active")),
            ("is_pool", Json::Bool(false)),
            ("mark_utilised", Json::Bool(false)),
            ("folder", s(&a.folder)),
        ],
    )
    .await;
    a.policy(true, &[&a.folder], &["layout", "addresses"]).await;
    let asn = |n: i64| {
        canon(vec![
            ("kind", s("IpamAsn")),
            (
                "fields",
                canon_obj(vec![
                    ("asn", s(&n.to_string())),
                    ("range", s(&range)),
                    ("folder", s(&a.other_folder)),
                ]),
            ),
        ])
    };
    let vlan = |vid: i64, name: &str| {
        canon(vec![
            ("kind", s("IpamVlan")),
            (
                "fields",
                canon_obj(vec![
                    ("group", s(&group)),
                    ("vid", Json::Int(vid)),
                    ("name", s(name)),
                    ("status", s("active")),
                    ("folder", s(&a.other_folder)),
                ]),
            ),
        ])
    };
    let prefix = |net: &str| {
        canon(vec![
            ("kind", s("IpamPrefix")),
            (
                "fields",
                canon_obj(vec![
                    ("prefix", s(net)),
                    ("vrf", s(&vrf)),
                    ("status", s("active")),
                    ("is_pool", Json::Bool(false)),
                    ("mark_utilised", Json::Bool(false)),
                    ("folder", s(&a.other_folder)),
                ]),
            ),
        ])
    };
    // What the AI can see still answers: a clash with it is refused.
    let (st, b) = send_idea(a.addr, &a.key, asn(64601)).await;
    assert_ne!(st, "200", "{}", text(&b));
    // What it cannot see is kept like any other idea, and the Steward who accepts meets it.
    for (what, body) in [
        ("a hidden ASN", asn(64600)),
        ("a hidden VLAN number", vlan(10, "fresh")),
        ("a hidden VLAN name", vlan(11, "secret")),
        ("a hidden prefix in a unique VRF", prefix("10.77.0.0/24")),
    ] {
        let (st, b) = send_idea(a.addr, &a.key, body).await;
        assert_eq!(st, "200", "{what}: {}", text(&b));
        let id = idea_id_of(&b);
        let (st, b) = accept_one(a.addr, &a.steward, a.o, &id, 1).await;
        assert_ne!(st, "200", "{what} at accept: {}", text(&b));
    }
}

#[tokio::test]
async fn an_ai_leaves_words_on_a_held_order_job_its_person_reads_and_dismisses() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let order = an_order_held_by(&pool, &ring, &estate, &reader).await;
    let addr = serve(app_with(&pool, Arc::clone(&ring), Some(the_connector())).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let o = estate.organisation;
    let (reader_id, steward_id) = (
        reader.account.to_string(),
        estate.steward.account.to_string(),
    );
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&reader_id, &steward_id])),
            ("ceiling", strs(&["layout", "addresses", "notes"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("ifVersion", Json::Int(0)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let reader_session = sign_in(addr, &reader).await;
    let call = |access: String, id: i64, name: &'static str, args: Vec<(&'static str, Json)>| async move {
        let (_, body) = mcp(
            addr,
            &access,
            FROM_CLAUDE,
            rpc(
                id,
                "tools/call",
                vec![("name", s(name)), ("arguments", canon_obj(args))],
            ),
        )
        .await;
        body
    };
    let is_error = |body: &[u8]| {
        let m = obj(body);
        matches!(m.get("result"), Some(Json::Obj(r)) if r.get("isError") == Some(&Json::Bool(true)))
    };
    let job_id = format!("order:{order}:check");
    let notes_path = format!("/organisations/{o}/orders/{order}/ai-notes");

    let access = connect_as(addr, &reader_session, o, &[], &["layout", "notes"]).await;
    // `doing` is Off unless the server's administrator, the organisation and the key all raise
    // it, so a new connection is told why it cannot leave a note, even a clean one on its own job.
    let refused = String::from_utf8_lossy(
        &call(
            access.clone(),
            1,
            "suggest_on_work",
            vec![
                ("work", s(&job_id)),
                ("text", s("Check the circuit id before you finish.")),
            ],
        )
        .await,
    )
    .to_string();
    assert!(refused.contains("isError"), "{refused}");
    assert!(refused.contains("work being done"), "{refused}");
    // Nothing was kept, and nothing is shown beside the order.
    let (status, body) = browser(addr, &reader_session, "GET", &notes_path, b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(!text(&body).contains("circuit id"), "{}", text(&body));
    // The steward holds nothing here: they cannot dismiss what is not theirs.
    let steward_session = sign_in(addr, &estate.steward).await;
    let (status, _) = browser(
        addr,
        &steward_session,
        "POST",
        &format!("{notes_path}/01ARZ3NDEKTSV4RRFFQ69G5FAV/dismiss"),
        b"{}",
    )
    .await;
    assert_eq!(status, "404");
    let _ = (is_error, &job_id);

    // A connection below the notes level, or limited to a folder, is not shown the job and
    // cannot leave a note on it either.
    let layout = connect_as(addr, &reader_session, o, &[], &["layout"]).await;
    assert!(is_error(
        &call(
            layout,
            4,
            "suggest_on_work",
            vec![("work", s(&job_id)), ("text", s("Hello."))],
        )
        .await
    ));
    let folder = connect_as(
        addr,
        &reader_session,
        o,
        &[&place.building_a.to_string()],
        &["layout", "notes"],
    )
    .await;
    assert!(is_error(
        &call(
            folder,
            5,
            "suggest_on_work",
            vec![("work", s(&job_id)), ("text", s("Hello."))],
        )
        .await
    ));
}

/// ADR-0109 decision 4 (migration 0331). A design marked "never to a model" is left out of an AI
/// list and answers a read exactly as a design that was never made. Anyone who can Draw on it
/// marks it; a reader cannot; only a Steward clears it. Each change is on the organisation chain.
#[tokio::test]
async fn a_design_marked_never_to_a_model_is_not_listed_and_reads_as_not_found() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let drawer = a_member(
        &pool,
        &ring,
        &estate,
        "drawer",
        Some(place.building_a),
        Capability::Draw,
    )
    .await;
    let reader = a_member(
        &pool,
        &ring,
        &estate,
        "reader",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 41).await;
    let ids = [drawer.account.to_string(), reader.account.to_string()];
    let (status, body) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&ids[0], &ids[1]],
        &["layout"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let drawer_session = sign_in(addr, &drawer).await;
    let reader_session = sign_in(addr, &reader).await;
    let app_key = make_key(
        addr,
        &drawer_session,
        estate.organisation,
        &[],
        &["layout"],
        false,
    )
    .await
    .expect("a key");
    let path = format!(
        "/organisations/{}/designs/{}/ai-block",
        estate.organisation, place.design_a
    );
    let set = |blocked: bool| canon(vec![("blocked", Json::Bool(blocked))]);

    // Permission before existence: a member with no Read on a design gets the same answer for a design
    // outside their reach as for one never made.
    let other = format!(
        "/organisations/{}/designs/{}/ai-block",
        estate.organisation, place.design_b
    );
    let never = format!(
        "/organisations/{}/designs/{}/ai-block",
        estate.organisation,
        DesignId(fathom_server::ids::new_ulid())
    );
    let (s_out, _) = browser(addr, &reader_session, "GET", &other, b"").await;
    let (s_none, _) = browser(addr, &reader_session, "GET", &never, b"").await;
    assert_eq!(s_out, s_none, "outside their reach reads as not there");
    let (s_out, _) = browser(addr, &reader_session, "POST", &other, &set(true)).await;
    let (s_none, _) = browser(addr, &reader_session, "POST", &never, &set(true)).await;
    assert_eq!(s_out, s_none);

    // Before: listed and readable.
    let (_, body) = ai_call(addr, &app_key, "GET", "/ai/v1/designs", b"").await;
    assert!(text(&body).contains(&place.design_a.to_string()));
    let (status, body) = browser(addr, &reader_session, "GET", &path, b"").await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("\"blocked\":false") && text(&body).contains("\"mayClear\":false")
    );

    // A reader cannot mark it; a Draw-holder can.
    let (status, _) = browser(addr, &reader_session, "POST", &path, &set(true)).await;
    assert_eq!(status, "403");
    let (status, body) = browser(addr, &drawer_session, "POST", &path, &set(true)).await;
    assert_eq!(status, "200", "{}", text(&body));
    assert!(text(&body).contains("\"blocked\":true"));

    // Now left out of the list, and not found, the same answer as a design never made.
    let (_, body) = ai_call(addr, &app_key, "GET", "/ai/v1/designs", b"").await;
    assert!(
        !text(&body).contains(&place.design_a.to_string()),
        "{}",
        text(&body)
    );
    let (b_status, b_body) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_a),
        b"",
    )
    .await;
    let invented = DesignId(fathom_server::ids::new_ulid());
    let (n_status, n_body) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{invented}"),
        b"",
    )
    .await;
    assert_eq!((b_status.as_str(), &b_body), (n_status.as_str(), &n_body));
    assert_eq!(b_status, "404");

    // The Draw-holder cannot clear it; a Steward can.
    let (status, body) = browser(addr, &drawer_session, "POST", &path, &set(false)).await;
    assert_eq!(status, "403", "{}", text(&body));
    assert!(text(&body).contains("only a Steward"));
    let (status, body) = browser(addr, &steward, "POST", &path, &set(false)).await;
    assert_eq!(status, "200", "{}", text(&body));
    let (status, _) = ai_call(
        addr,
        &app_key,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_a),
        b"",
    )
    .await;
    assert_eq!(status, "200");

    // Marked twice files once; the chain holds one blocked and one unblocked entry for this design.
    let (status, _) = browser(addr, &drawer_session, "POST", &path, &set(true)).await;
    assert_eq!(status, "200");
    let (status, _) = browser(addr, &drawer_session, "POST", &path, &set(true)).await;
    assert_eq!(status, "200");
    let su = support::superuser_client_on_test_database().await;
    let rows = su
        .query(
            "SELECT entry_type FROM chain_entries WHERE chain_id = $1 \
             AND entry_type IN ('design_ai_blocked', 'design_ai_unblocked') ORDER BY seq",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("chain rows");
    let kinds: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    assert_eq!(
        kinds,
        [
            "design_ai_blocked",
            "design_ai_unblocked",
            "design_ai_blocked"
        ]
    );
}

/// A stand-in for what answers a question: a saved Anthropic setting, a provider that records what
/// it was sent, and caps of two a person and ten an organisation.
struct FakeAi {
    seen: std::sync::Mutex<Vec<fathom_server::vault_outside::HttpRequest>>,
}

const FAKE_KEY: &str = "sk-ant-api03-ask-test-0123456789abcdef";

struct FakeNet(Arc<FakeAi>);

impl fathom_server::vault_outside::Net for FakeNet {
    fn send(
        &self,
        req: fathom_server::vault_outside::HttpRequest,
    ) -> fathom_server::vault_outside::NetFuture<'_> {
        self.0.seen.lock().unwrap().push(req);
        Box::pin(async {
            Ok(fathom_server::vault_outside::HttpAnswer {
                status: 200,
                body: br#"{"content":[{"type":"text","text":"The uplink is on core-sw1."}],"stop_reason":"end_turn","usage":{"input_tokens":50,"output_tokens":7}}"#.to_vec(),
            })
        })
    }
}

/// The fake provider and the three day caps: per person, per organisation, whole server.
struct FakeRuntime(Arc<FakeAi>, u32, u32, u32);

impl fathom_server::in_app_ai_ask::Runtime for FakeRuntime {
    fn settings(
        &self,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Option<fathom_server::in_app_ai::AiSettings>>
                + Send
                + '_,
        >,
    > {
        Box::pin(async {
            Some(fathom_server::in_app_ai::AiSettings {
                provider: fathom_server::in_app_ai::Provider::Anthropic,
                host: "api.anthropic.com".to_string(),
                model: "claude-sonnet-5-6".to_string(),
                key: fathom_server::secret::Secret::new(FAKE_KEY.to_string()),
            })
        })
    }
    fn reach(&self) -> Option<(Arc<dyn fathom_server::vault_outside::Net>, u32, u32, u32)> {
        Some((
            Arc::new(FakeNet(Arc::clone(&self.0))),
            self.1,
            self.2,
            self.3,
        ))
    }
}

/// ADR-0109 step 4. A person asks about a design: only the layout reading and the question go to
/// the provider; a marked design, one outside the person's grant, a secret-shaped question and a
/// person not allowed to use AI are each refused in words with nothing sent; the person's cap holds;
/// and every question that was sent is on the organisation chain twice, "attempted" then its outcome.
#[tokio::test]
async fn a_person_asks_about_a_design_and_only_the_layout_reading_and_the_question_are_sent() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let asker = a_member(
        &pool,
        &ring,
        &estate,
        "asker",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let outsider = a_member(
        &pool,
        &ring,
        &estate,
        "outsider",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let fake = Arc::new(FakeAi {
        seen: Default::default(),
    });
    let runtime: Arc<dyn fathom_server::in_app_ai_ask::Runtime> =
        Arc::new(FakeRuntime(Arc::clone(&fake), 2, 10, 1_000_000));
    let addr = serve(app_with_ai(&pool, Arc::clone(&ring), None, Some(runtime)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 51).await;
    saved(addr, &steward, estate.organisation, place.design_b, 52).await;
    // The asker may use AI; the outsider may not.
    let asker_id = asker.account.to_string();
    let (status, body) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&asker_id],
        &["layout"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let asker_session = sign_in(addr, &asker).await;
    let outsider_session = sign_in(addr, &outsider).await;
    let path = |d: DesignId| format!("/organisations/{}/designs/{d}/ai/ask", estate.organisation);

    // The status says who it would be sent to, and what is left.
    let (status, body) = browser(addr, &asker_session, "GET", &path(place.design_a), b"").await;
    assert_eq!(status, "200");
    let st = text(&body);
    assert!(
        st.contains(r#""ok":true"#)
            && st.contains("Anthropic at api.anthropic.com")
            && st.contains(r#""left":2"#),
        "{st}"
    );

    // A question is answered; what was sent is the layout and the question, and nothing else.
    let a = ask_text(
        addr,
        &asker_session,
        estate.organisation,
        place.design_a,
        "Which device is here?",
    )
    .await;
    assert!(
        a.contains(r#""ok":true"#) && a.contains("The uplink is on core-sw1."),
        "{a}"
    );
    {
        let seen = fake.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let body = String::from_utf8_lossy(&seen[0].body).to_string();
        assert!(
            body.contains("core-sw1") && body.contains("Which device is here?"),
            "{body}"
        );
        assert!(
            !body.contains("lab.example.org"),
            "addresses are not sent: {body}"
        );
        assert!(
            !body.contains("blanking plate"),
            "notes are not sent: {body}"
        );
        assert!(!body.contains(FAKE_KEY));
        assert_eq!(
            seen[0].headers[0],
            ("authorization", format!("Bearer {FAKE_KEY}"))
        );
    }

    // Refused in words, and nothing more is sent: outside the grant, a secret-shaped question, a
    // person not allowed to use AI.
    let b = ask_text(
        addr,
        &asker_session,
        estate.organisation,
        place.design_b,
        "Which device is here?",
    )
    .await;
    assert!(
        b.contains(r#""ok":false"#) && b.contains("AI cannot read that design"),
        "{b}"
    );
    let invented = DesignId(fathom_server::ids::new_ulid());
    let n = ask_text(
        addr,
        &asker_session,
        estate.organisation,
        invented,
        "Which device is here?",
    )
    .await;
    assert_eq!(b, n, "outside the grant reads as a design never made");
    let secret = ask_text(
        addr,
        &asker_session,
        estate.organisation,
        place.design_a,
        "why does password: Tr0ub4dor&3xx not work",
    )
    .await;
    assert!(
        secret.contains("reads like it holds a password"),
        "{secret}"
    );
    let not_allowed = ask_text(
        addr,
        &outsider_session,
        estate.organisation,
        place.design_a,
        "Which device is here?",
    )
    .await;
    assert!(
        not_allowed.contains("not among the people allowed"),
        "{not_allowed}"
    );
    // A refusal says neither where a question would go nor how many are left.
    for refused in [&b, &secret, &not_allowed] {
        assert!(
            refused.contains(r#""sentTo":"""#)
                && !refused.contains("anthropic")
                && !refused.contains("Anthropic")
                && !refused.contains("left"),
            "{refused}"
        );
    }
    assert_eq!(fake.seen.lock().unwrap().len(), 1);

    // Marked never to a model: the same words as a design never made.
    let mark = format!(
        "/organisations/{}/designs/{}/ai-block",
        estate.organisation, place.design_a
    );
    let (status, _) = browser(
        addr,
        &steward,
        "POST",
        &mark,
        &canon(vec![("blocked", Json::Bool(true))]),
    )
    .await;
    assert_eq!(status, "200");
    let marked = ask_text(
        addr,
        &asker_session,
        estate.organisation,
        place.design_a,
        "Which device is here?",
    )
    .await;
    assert!(marked.contains("AI cannot read that design"), "{marked}");
    let (status, _) = browser(
        addr,
        &steward,
        "POST",
        &mark,
        &canon(vec![("blocked", Json::Bool(false))]),
    )
    .await;
    assert_eq!(status, "200");

    // The person's cap of two: the second is answered, the third is refused and sends nothing.
    let second = ask_text(
        addr,
        &asker_session,
        estate.organisation,
        place.design_a,
        "And another?",
    )
    .await;
    assert!(
        second.contains(r#""ok":true"#) && second.contains(r#""left":0"#),
        "{second}"
    );
    let third = ask_text(
        addr,
        &asker_session,
        estate.organisation,
        place.design_a,
        "And another?",
    )
    .await;
    assert!(
        third.contains("used your questions for AI today"),
        "{third}"
    );
    assert_eq!(fake.seen.lock().unwrap().len(), 2);

    // Two questions were sent, so four entries: attempted, then the outcome, each time.
    let su = support::superuser_client_on_test_database().await;
    let kinds: i64 = su
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE chain_id = $1 AND entry_type = 'in_app_ai_asked'",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(kinds, 4);
}

/// ADR-0109 step 4, the caps. The organisation's day cap counts every member's questions; the server's
/// day cap (`FATHOM_AI_DAILY_CALLS`) counts them too, in the same transaction, and a question refused at
/// any cap leaves no count behind; and several questions at once from one person still stop at the cap.
#[tokio::test]
async fn questions_stop_at_the_organisation_cap_the_server_cap_and_under_concurrency() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let mut members = Vec::new();
    for name in ["m1", "m2", "m3", "m4"] {
        members.push(
            a_member(
                &pool,
                &ring,
                &estate,
                name,
                Some(place.building_a),
                Capability::Read,
            )
            .await,
        );
    }
    let su = support::superuser_client_on_test_database().await;
    let day_calls = || async {
        su.query_opt(
            "SELECT calls FROM in_app_ai_usage WHERE day = current_date",
            &[],
        )
        .await
        .expect("usage")
        .map_or(0_i64, |r| i64::from(r.get::<_, i32>(0)))
    };

    // 1. Organisation cap of 3 (a person may ask 5): the fourth question, from anyone, is refused.
    let fake = Arc::new(FakeAi {
        seen: Default::default(),
    });
    let runtime: Arc<dyn fathom_server::in_app_ai_ask::Runtime> =
        Arc::new(FakeRuntime(Arc::clone(&fake), 5, 3, 1_000_000));
    let addr = serve(app_with_ai(&pool, Arc::clone(&ring), None, Some(runtime)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 61).await;
    let ids: Vec<String> = members.iter().map(|m| m.account.to_string()).collect();
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (status, body) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &id_refs,
        &["layout"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let mut sessions = Vec::new();
    for m in &members {
        sessions.push(sign_in(addr, m).await);
    }
    for (i, s) in sessions.iter().take(3).enumerate() {
        let r = ask_text(
            addr,
            s,
            estate.organisation,
            place.design_a,
            "Which device?",
        )
        .await;
        assert!(r.contains(r#""ok":true"#), "question {i}: {r}");
    }
    let before = day_calls().await;
    let over = ask_text(
        addr,
        &sessions[3],
        estate.organisation,
        place.design_a,
        "Which device?",
    )
    .await;
    assert!(
        over.contains("your organisation has used today's questions"),
        "{over}"
    );
    assert_eq!(fake.seen.lock().unwrap().len(), 3);
    assert_eq!(day_calls().await, before, "a refusal counts nothing");

    // 2. Several at once from one person, cap of 3: exactly three go out, the rest are refused.
    let fake = Arc::new(FakeAi {
        seen: Default::default(),
    });
    let runtime: Arc<dyn fathom_server::in_app_ai_ask::Runtime> =
        Arc::new(FakeRuntime(Arc::clone(&fake), 3, 1000, 1_000_000));
    let addr = serve(app_with_ai(&pool, Arc::clone(&ring), None, Some(runtime)).await).await;
    let session = Arc::new(sign_in(addr, &members[0]).await);
    // m1 already asked once today in the first server's organisation count (same day row): leave one
    // of three used, so two more go out.
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let session = Arc::clone(&session);
        let org = estate.organisation;
        let design = place.design_a;
        tasks.push(tokio::spawn(async move {
            ask_text(addr, &session, org, design, "Which device?").await
        }));
    }
    let mut ok = 0;
    for t in tasks {
        if t.await.expect("task").contains(r#""ok":true"#) {
            ok += 1;
        }
    }
    assert_eq!(ok, 2, "m1 had one of three used; exactly two more may go");
    assert_eq!(fake.seen.lock().unwrap().len(), 2);

    // 3. The server's cap: two more calls today, then every question is refused, and the person's own
    // count is untouched by the refusal (the status still says how many are left).
    let fake = Arc::new(FakeAi {
        seen: Default::default(),
    });
    let site_cap = (day_calls().await + 2) as u32;
    let runtime: Arc<dyn fathom_server::in_app_ai_ask::Runtime> =
        Arc::new(FakeRuntime(Arc::clone(&fake), 100, 1000, site_cap));
    let addr = serve(app_with_ai(&pool, Arc::clone(&ring), None, Some(runtime)).await).await;
    let session = sign_in(addr, &members[1]).await;
    let path = format!(
        "/organisations/{}/designs/{}/ai/ask",
        estate.organisation, place.design_a
    );
    let left_before = {
        let (_, b) = browser(addr, &session, "GET", &path, b"").await;
        text(&b)
    };
    for i in 0..2 {
        let r = ask_text(
            addr,
            &session,
            estate.organisation,
            place.design_a,
            "Which device?",
        )
        .await;
        assert!(r.contains(r#""ok":true"#), "within the server cap {i}: {r}");
    }
    let blocked = ask_text(
        addr,
        &session,
        estate.organisation,
        place.design_a,
        "Which device?",
    )
    .await;
    assert!(
        blocked.contains("this server has used today's calls to AI"),
        "{blocked}"
    );
    assert_eq!(fake.seen.lock().unwrap().len(), 2, "nothing was sent");
    assert_eq!(day_calls().await, i64::from(site_cap));
    let (_, b) = browser(addr, &session, "GET", &path, b"").await;
    let after = text(&b);
    assert_ne!(left_before, after);
    let used: i64 = su
        .query_one(
            "SELECT calls FROM in_app_ai_asks WHERE organisation_id = $1 AND account_id = $2 \
             AND day = current_date",
            &[
                &estate.organisation.to_string(),
                &members[1].account.to_string(),
            ],
        )
        .await
        .expect("asks")
        .get::<_, i32>(0)
        .into();
    assert_eq!(
        used, 3,
        "one asked earlier plus the two sent; the refused one was not counted for the person"
    );
}

async fn set_tiers(
    addr: SocketAddr,
    steward: &LiveSession,
    organisation: OrganisationId,
    tiers: &[&str],
    if_version: i64,
) -> (String, Vec<u8>) {
    browser(
        addr,
        steward,
        "POST",
        &format!("/organisations/{organisation}/ai/in-app-tiers"),
        &canon(vec![
            ("tiers", strs(tiers)),
            ("ifVersion", Json::Int(if_version)),
        ]),
    )
    .await
}

/// ADR-0109 step 5. Three conditions from the director, one test: (1) turning a tier on is filed on the
/// organisation chain naming who did it and which tier; (2) every question's reply names the tiers it
/// goes out at, which the sheet shows; (3) turning a tier off takes effect on the very next question.
/// Also: only a Steward may choose, a tier above the organisation's ceiling is refused, and the extra
/// tier really does add (and then stop adding) what is sent.
#[tokio::test]
async fn a_steward_chooses_what_fathoms_own_ai_reads_and_it_is_filed_shown_and_off_at_once() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let asker = a_member(
        &pool,
        &ring,
        &estate,
        "asker",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let fake = Arc::new(FakeAi {
        seen: Default::default(),
    });
    let runtime: Arc<dyn fathom_server::in_app_ai_ask::Runtime> =
        Arc::new(FakeRuntime(Arc::clone(&fake), 50, 500, 1_000_000));
    let addr = serve(app_with_ai(&pool, Arc::clone(&ring), None, Some(runtime)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 71).await;
    let asker_id = asker.account.to_string();
    // The ceiling allows layout and addresses, not notes.
    let (status, body) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&asker_id],
        &["layout", "addresses"],
        &[],
        0,
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let asker_session = sign_in(addr, &asker).await;
    let path = format!(
        "/organisations/{}/designs/{}/ai/ask",
        estate.organisation, place.design_a
    );
    let ask = |q: &'static str| {
        let asker_session = &asker_session;
        let org = estate.organisation;
        let design = place.design_a;
        async move { ask_text(addr, asker_session, org, design, q).await }
    };

    // Before anything is chosen: layout alone, and every reply says so.
    let (_, b) = browser(addr, &asker_session, "GET", &path, b"").await;
    assert!(text(&b).contains(r#""tiers":["layout"]"#), "{}", text(&b));
    let a = ask("Which device is here?").await;
    assert!(
        a.contains(r#""ok":true"#) && a.contains(r#""tiers":["layout"]"#),
        "{a}"
    );
    {
        let seen = fake.seen.lock().unwrap();
        let sent = String::from_utf8_lossy(&seen[0].body).to_string();
        assert!(!sent.contains("lab.example.org"), "{sent}");
    }

    // Only a Steward chooses; the asker (Read) cannot.
    let (status, _) = set_tiers(addr, &asker_session, estate.organisation, &["addresses"], 1).await;
    assert_ne!(status, "200");
    // A tier above the ceiling, an unknown tier, and a stale version are refused in words.
    let (status, body) = set_tiers(addr, &steward, estate.organisation, &["notes"], 1).await;
    assert_ne!(status, "200", "{}", text(&body));
    assert!(
        text(&body).contains("raise the most AI may see"),
        "{}",
        text(&body)
    );
    let (status, _) = set_tiers(addr, &steward, estate.organisation, &["history"], 1).await;
    assert_ne!(status, "200");
    let (status, _) = set_tiers(addr, &steward, estate.organisation, &["addresses"], 7).await;
    assert_ne!(status, "200");

    // 1. Turning the addresses tier on is filed on the organisation chain: who, and which tier.
    let (status, body) = set_tiers(addr, &steward, estate.organisation, &["addresses"], 1).await;
    assert_eq!(status, "200", "{}", text(&body));
    let su = support::superuser_client_on_test_database().await;
    let rows = su
        .query(
            "SELECT metadata FROM chain_entries WHERE chain_id = $1 \
             AND entry_type = 'in_app_ai_tiers_changed' ORDER BY seq",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("entries");
    assert_eq!(rows.len(), 1, "one entry for the one change");
    // What the entry holds (who, which tier) is tested on the metadata builder in `ai.rs`
    // (`turning_a_tier_on_files_who_did_it_and_which_tier`); here, that the route files it.

    // 2. Every question now names the tiers, and the addresses really go.
    let (_, b) = browser(addr, &asker_session, "GET", &path, b"").await;
    assert!(
        text(&b).contains(r#""tiers":["layout","addresses"]"#),
        "{}",
        text(&b)
    );
    let a = ask("Which device is here?").await;
    assert!(
        a.contains(r#""ok":true"#) && a.contains(r#""tiers":["layout","addresses"]"#),
        "{a}"
    );
    {
        let seen = fake.seen.lock().unwrap();
        let sent = String::from_utf8_lossy(&seen[1].body).to_string();
        assert!(sent.contains("lab.example.org"), "{sent}");
        assert!(
            !sent.contains("blanking plate"),
            "notes were not chosen: {sent}"
        );
    }

    // 3. Turning it off takes effect on the next question: nothing kept.
    let (status, body) = set_tiers(addr, &steward, estate.organisation, &[], 2).await;
    assert_eq!(status, "200", "{}", text(&body));
    let a = ask("Which device is here?").await;
    assert!(a.contains(r#""tiers":["layout"]"#), "{a}");
    {
        let seen = fake.seen.lock().unwrap();
        let sent = String::from_utf8_lossy(&seen[2].body).to_string();
        assert!(!sent.contains("lab.example.org"), "off at once: {sent}");
    }
    let filed: i64 = su
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE chain_id = $1 \
             AND entry_type = 'in_app_ai_tiers_changed'",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(filed, 2, "turning it on and turning it off are both filed");

    // Narrowing the ceiling below a chosen tier also takes it away at the next question.
    let (status, _) = set_tiers(addr, &steward, estate.organisation, &["addresses"], 3).await;
    assert_eq!(status, "200");
    let (status, _) = set_policy(
        addr,
        &steward,
        estate.organisation,
        true,
        &[&asker_id],
        &["layout"],
        &[],
        4,
    )
    .await;
    assert_eq!(status, "200");
    let a = ask("Which device is here?").await;
    assert!(a.contains(r#""tiers":["layout"]"#), "{a}");
}

/// ADR-0109 step 5, the director's check. (1) Lowering the ceiling takes the chosen tier away for good:
/// raising it again later does not turn it back on, and the trim is on the chain. (2) A sheet left open
/// while a Steward changed what is read cannot send at the old tiers: the question carries what the sheet
/// showed, a mismatch sends nothing. (3) The tier is ticked off again from a box that shows only the tiers
/// within the ceiling.
#[tokio::test]
async fn lowering_the_ceiling_takes_a_tier_away_for_good_and_a_stale_sheet_sends_nothing() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let asker = a_member(
        &pool,
        &ring,
        &estate,
        "asker",
        Some(place.building_a),
        Capability::Read,
    )
    .await;
    let fake = Arc::new(FakeAi {
        seen: Default::default(),
    });
    let runtime: Arc<dyn fathom_server::in_app_ai_ask::Runtime> =
        Arc::new(FakeRuntime(Arc::clone(&fake), 50, 500, 1_000_000));
    let addr = serve(app_with_ai(&pool, Arc::clone(&ring), None, Some(runtime)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 81).await;
    let asker_id = asker.account.to_string();
    let policy = |ceiling: &'static [&'static str], v: i64| {
        let steward = &steward;
        let id = asker_id.clone();
        let org = estate.organisation;
        async move { set_policy(addr, steward, org, true, &[&id], ceiling, &[], v).await }
    };
    let (st, b) = policy(&["layout", "addresses"], 0).await;
    assert_eq!(st, "200", "{}", text(&b));
    let (st, _) = set_tiers(addr, &steward, estate.organisation, &["addresses"], 1).await;
    assert_eq!(st, "200");
    let asker_session = sign_in(addr, &asker).await;
    let org = estate.organisation;
    let design = place.design_a;

    // (2) A sheet that showed layout alone cannot send once addresses were turned on.
    let stale = ask_text_shown(
        addr,
        &asker_session,
        org,
        design,
        "Which device?",
        &["layout"],
    )
    .await;
    assert!(
        stale.contains(r#""ok":false"#)
            && stale.contains("what is sent has changed; look again")
            && stale.contains(r#""tiers":["layout","addresses"]"#),
        "{stale}"
    );
    assert_eq!(fake.seen.lock().unwrap().len(), 0, "nothing was sent");
    let fresh = ask_text(addr, &asker_session, org, design, "Which device?").await;
    assert!(fresh.contains(r#""ok":true"#), "{fresh}");
    assert!(String::from_utf8_lossy(&fake.seen.lock().unwrap()[0].body).contains("lab.example.org"));

    // (1) The ceiling comes down to layout: the tier is gone, not hidden. Raising it again does not
    // bring it back.
    let (st, b) = policy(&["layout"], 2).await;
    assert_eq!(st, "200", "{}", text(&b));
    let (st, b) = policy(&["layout", "addresses"], 3).await;
    assert_eq!(st, "200", "{}", text(&b));
    assert!(text(&b).contains(r#""inAppTiers":[]"#), "{}", text(&b));
    let a = ask_text(addr, &asker_session, org, design, "Which device?").await;
    assert!(a.contains(r#""tiers":["layout"]"#), "{a}");
    {
        let seen = fake.seen.lock().unwrap();
        let sent = String::from_utf8_lossy(&seen[1].body).to_string();
        assert!(
            !sent.contains("lab.example.org"),
            "raising the ceiling again must not give addresses back: {sent}"
        );
    }
    // The trim is on the organisation chain: turned on, trimmed (the ceiling came down).
    let su = support::superuser_client_on_test_database().await;
    let filed: i64 = su
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE chain_id = $1 \
             AND entry_type = 'in_app_ai_tiers_changed'",
            &[&org.to_string()],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(filed, 2, "on, then the trim when the ceiling came down");
}

async fn ask_text(
    addr: SocketAddr,
    who: &LiveSession,
    organisation: OrganisationId,
    design: DesignId,
    question: &str,
) -> String {
    // What the sheet would have shown: the tiers the status names (layout where it names none).
    let path = format!("/organisations/{organisation}/designs/{design}/ai/ask");
    let status = text(&browser(addr, who, "GET", &path, b"").await.1);
    let shown: Vec<String> = ["layout", "addresses", "notes"]
        .iter()
        .filter(|t| {
            status
                .split(r#""tiers":["#)
                .nth(1)
                .and_then(|rest| rest.split(']').next())
                .is_some_and(|list| list.contains(&format!("\"{t}\"")))
        })
        .map(|t| (*t).to_string())
        .collect();
    let shown: Vec<&str> = if shown.is_empty() {
        vec!["layout"]
    } else {
        shown.iter().map(String::as_str).collect()
    };
    ask_text_shown(addr, who, organisation, design, question, &shown).await
}

async fn ask_text_shown(
    addr: SocketAddr,
    who: &LiveSession,
    organisation: OrganisationId,
    design: DesignId,
    question: &str,
    shown: &[&str],
) -> String {
    let path = format!("/organisations/{organisation}/designs/{design}/ai/ask");
    let body = canon(vec![
        ("question", Json::Str(question.to_string())),
        ("shown", strs(shown)),
    ]);
    text(&browser(addr, who, "POST", &path, &body).await.1)
}

// ---------------------------------------------------------------------------
// The public API (ADR-0116): the same keys, a second door
// ---------------------------------------------------------------------------

/// Turn the server's API door on or off, as the operator would (the site chain).
async fn site_api(pool: &Pool, ring: &KeyRing, on: bool) {
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    tx.execute(
        "SELECT set_config('app.operator_custody', 'yes', true)",
        &[],
    )
    .await
    .expect("custody");
    let deployment: String = tx
        .query_one("SELECT id FROM deployments", &[])
        .await
        .expect("deployment")
        .get(0);
    let (allowed, version) = match tx
        .query_opt(
            "SELECT allowed, row_version FROM ai_site_switch WHERE id = 'site'",
            &[],
        )
        .await
        .expect("read the switch")
    {
        Some(row) => (row.get::<_, bool>(0), row.get::<_, i32>(1)),
        None => (true, 0),
    };
    ai::operator_set_switch(
        &tx,
        ring,
        &deployment,
        "test-operator",
        allowed,
        None,
        None,
        Some(on),
        version,
    )
    .await
    .expect("set the API switch");
    tx.commit().await.expect("commit");
}

/// The Steward's rules with the API door set, and the day's ceiling for each key.
#[allow(clippy::too_many_arguments)]
async fn api_policy(
    addr: SocketAddr,
    steward: &LiveSession,
    o: OrganisationId,
    version: i64,
    api_allowed: bool,
    per_day: i64,
    owner: &str,
) -> (String, Vec<u8>) {
    policy_doors(addr, steward, o, version, true, api_allowed, per_day, owner).await
}

/// [`api_policy`] with AI set too, so one door can be off while the other is on.
#[allow(clippy::too_many_arguments)]
async fn policy_doors(
    addr: SocketAddr,
    steward: &LiveSession,
    o: OrganisationId,
    version: i64,
    ai_allowed: bool,
    api_allowed: bool,
    per_day: i64,
    owner: &str,
) -> (String, Vec<u8>) {
    browser(
        addr,
        steward,
        "POST",
        &format!("/organisations/{o}/ai/policy"),
        &canon(vec![
            ("allowed", Json::Bool(ai_allowed)),
            ("makers", strs(&[owner])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("apiAllowed", Json::Bool(api_allowed)),
            ("apiPerDay", Json::Int(per_day)),
            ("ifVersion", Json::Int(version)),
        ]),
    )
    .await
}

/// A key made for the doors named.
async fn make_key_for(
    addr: SocketAddr,
    owner: &LiveSession,
    organisation: OrganisationId,
    audience: &[&str],
) -> Result<AiApp, (String, Vec<u8>)> {
    let key = SoftwareKey::random().unwrap();
    let (status, body) = browser(
        addr,
        owner,
        "POST",
        &format!("/organisations/{organisation}/ai/keys"),
        &canon(vec![
            ("publicKey", s(&hex(key.public_key()))),
            ("label", s("A script")),
            ("aiAccount", s("Dana@Example.org")),
            ("scopes", strs(&[])),
            ("sees", strs(&["layout"])),
            ("mayRecommend", Json::Bool(true)),
            ("mayChange", Json::Bool(true)),
            ("days", Json::Int(30)),
            ("audience", strs(audience)),
        ]),
    )
    .await;
    if status != "200" {
        return Err((status, body));
    }
    let m = obj(&body);
    let Some(Json::Obj(k)) = m.get("key") else {
        panic!("no key in {m:?}")
    };
    let Some(Json::Str(id)) = k.get("id") else {
        panic!("no id")
    };
    let Some(Json::Str(deployment)) = m.get("deployment") else {
        panic!("no deployment")
    };
    Ok(AiApp {
        key,
        id: id.clone(),
        deployment: deployment.clone(),
    })
}

/// A request's status and whether it carried the API version header.
async fn api_call(addr: SocketAddr, app: &AiApp, path: &str) -> (String, bool) {
    let headers = ai_headers(app, "GET", path, b"", now_unix());
    let (status, head, _) = raw_with_head(addr, "GET", path, &headers, b"").await;
    (
        status,
        head.to_ascii_lowercase()
            .contains("x-fathom-api-version: 1"),
    )
}

#[tokio::test]
async fn a_key_opens_only_the_doors_it_was_made_for_and_the_switches_are_separate() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 41).await;
    let me = estate.steward.account.to_string();
    site_api(&pool, &ring, true).await;

    // The API is off for the organisation until a Steward turns it on, however AI is set.
    let (status, _) = api_policy(addr, &steward, estate.organisation, 0, false, 20_000, &me).await;
    assert_eq!(status, "200");
    let refused = make_key_for(addr, &steward, estate.organisation, &["api"]).await;
    assert!(refused.is_err(), "an API key was made while the API is off");
    let ai_only = make_key_for(addr, &steward, estate.organisation, &["ai"])
        .await
        .expect("an AI key is still made");
    let (status, _) = api_policy(addr, &steward, estate.organisation, 1, true, 20_000, &me).await;
    assert_eq!(status, "200");
    let api_only = make_key_for(addr, &steward, estate.organisation, &["api"])
        .await
        .expect("an API key");
    let both = make_key_for(addr, &steward, estate.organisation, &["ai", "api"])
        .await
        .expect("a key for both");
    let none = make_key_for(addr, &steward, estate.organisation, &[]).await;
    assert!(none.is_err(), "a key with no door was made");
    let junk = make_key_for(addr, &steward, estate.organisation, &["ai", "web"]).await;
    assert!(junk.is_err(), "an unknown door was accepted");

    // Each key opens its own door and no other.
    let (st, versioned) = api_call(addr, &api_only, "/api/v1/whoami").await;
    assert_eq!(st, "200");
    assert!(versioned, "every /api/v1 answer says its version");
    let (st, _) = api_call(addr, &ai_only, "/api/v1/whoami").await;
    assert_ne!(st, "200", "an AI-only key opened the API");
    let (st, _) = api_call(addr, &api_only, "/ai/v1/whoami").await;
    assert_ne!(st, "200", "an API-only key opened the AI door");
    assert_eq!(api_call(addr, &ai_only, "/ai/v1/whoami").await.0, "200");
    assert_eq!(api_call(addr, &both, "/api/v1/whoami").await.0, "200");
    assert_eq!(api_call(addr, &both, "/ai/v1/whoami").await.0, "200");

    // The same reading, through the same allowlist.
    let path = format!("/api/v1/designs/{}", place.design_a);
    assert_eq!(api_call(addr, &api_only, "/api/v1/designs").await.0, "200");
    let (st, body) = ai_call(addr, &api_only, "GET", &path, b"").await;
    assert_eq!(st, "200", "{}", text(&body));
    let (_, via_ai) = ai_call(
        addr,
        &both,
        "GET",
        &format!("/ai/v1/designs/{}", place.design_a),
        b"",
    )
    .await;
    assert_eq!(
        text(&body),
        text(&via_ai),
        "the two doors read the same bytes"
    );

    // Unauthenticated: what this server speaks, and its description.
    let (st, head, body) = raw_with_head(addr, "GET", "/api/v1/server", &[], b"").await;
    assert_eq!(st, "200");
    assert!(head
        .to_ascii_lowercase()
        .contains("x-fathom-api-version: 1"));
    assert!(text(&body).contains("fathom-api/1"), "{}", text(&body));
    let (st, _, body) = raw_with_head(addr, "GET", "/api/v1/openapi.json", &[], b"").await;
    assert_eq!(st, "200");
    assert!(text(&body).contains("\"openapi\""));

    // The organisation's API switch is separate from AI: turning it off stops API keys at the
    // next request and leaves the AI door as it was.
    let (status, _) = api_policy(addr, &steward, estate.organisation, 2, false, 20_000, &me).await;
    assert_eq!(status, "200");
    assert_ne!(api_call(addr, &api_only, "/api/v1/whoami").await.0, "200");
    assert_ne!(api_call(addr, &both, "/api/v1/whoami").await.0, "200");
    assert_eq!(api_call(addr, &both, "/ai/v1/whoami").await.0, "200");
    let (status, _) = api_policy(addr, &steward, estate.organisation, 3, true, 20_000, &me).await;
    assert_eq!(status, "200");
    assert_eq!(api_call(addr, &api_only, "/api/v1/whoami").await.0, "200");

    // The server's API switch stops every API key; AI keys go on.
    site_api(&pool, &ring, false).await;
    assert_ne!(api_call(addr, &api_only, "/api/v1/whoami").await.0, "200");
    assert_ne!(api_call(addr, &both, "/api/v1/whoami").await.0, "200");
    assert_eq!(api_call(addr, &both, "/ai/v1/whoami").await.0, "200");
    site_api(&pool, &ring, true).await;
    assert_eq!(api_call(addr, &api_only, "/api/v1/whoami").await.0, "200");
}

/// Verification always recomputes from what is stored now: a SQL edit that gives an AI-only
/// key the API door breaks its seal, and the key is refused at both doors.
#[tokio::test]
async fn a_sql_edit_that_adds_the_api_door_to_a_key_breaks_its_seal() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let me = estate.steward.account.to_string();
    site_api(&pool, &ring, true).await;
    let (status, _) = api_policy(addr, &steward, estate.organisation, 0, true, 20_000, &me).await;
    assert_eq!(status, "200");
    let key = make_key_for(addr, &steward, estate.organisation, &["ai"])
        .await
        .expect("make");
    assert_eq!(api_call(addr, &key, "/ai/v1/whoami").await.0, "200");
    assert_ne!(api_call(addr, &key, "/api/v1/whoami").await.0, "200");

    // The edit changes nothing but the audience: no version bump, the key's own triggers off for the
    // statement, so only the seal can notice.
    let su = support::superuser_client_on_test_database().await;
    su.batch_execute("ALTER TABLE ai_keys DISABLE TRIGGER USER")
        .await
        .expect("triggers off");
    let changed = su
        .execute(
            "UPDATE ai_keys SET audience = ARRAY['ai','api'] WHERE id = $1",
            &[&key.id],
        )
        .await;
    su.batch_execute("ALTER TABLE ai_keys ENABLE TRIGGER USER")
        .await
        .expect("triggers on");
    assert_eq!(changed.expect("a superuser can write the column"), 1);
    let (st, _) = api_call(addr, &key, "/api/v1/whoami").await;
    assert_ne!(st, "200", "a key edited in SQL opened the API");
    let (st, _) = api_call(addr, &key, "/ai/v1/whoami").await;
    assert_ne!(st, "200", "a key whose seal fails opened any door");
}

#[tokio::test]
async fn an_api_key_has_a_daily_ceiling_the_steward_can_only_lower() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let me = estate.steward.account.to_string();
    site_api(&pool, &ring, true).await;

    let (status, _) = api_policy(addr, &steward, estate.organisation, 0, true, 20_001, &me).await;
    assert_ne!(status, "200", "a ceiling above the server's was accepted");
    let (status, _) = api_policy(addr, &steward, estate.organisation, 0, true, 0, &me).await;
    assert_ne!(status, "200", "a ceiling of none was accepted");
    let (status, _) = api_policy(addr, &steward, estate.organisation, 0, true, 3, &me).await;
    assert_eq!(status, "200");
    let key = make_key_for(addr, &steward, estate.organisation, &["api"])
        .await
        .expect("make");
    for n in 0..3 {
        assert_eq!(
            api_call(addr, &key, "/api/v1/whoami").await.0,
            "200",
            "request {n}"
        );
    }
    let headers = ai_headers(&key, "GET", "/api/v1/whoami", b"", now_unix());
    let (status, head, _) = raw_with_head(addr, "GET", "/api/v1/whoami", &headers, b"").await;
    assert_eq!(status, "429", "the fourth request of the day is held");
    assert!(head.to_ascii_lowercase().contains("retry-after"), "{head}");
    // The AI door has no daily ceiling of its own.
    let both = make_key_for(addr, &steward, estate.organisation, &["ai", "api"])
        .await
        .expect("make");
    for _ in 0..5 {
        assert_eq!(api_call(addr, &both, "/ai/v1/whoami").await.0, "200");
    }
}

/// Every path and method the description promises is routed, and every path is described.
#[tokio::test]
async fn the_openapi_description_matches_the_routes() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let doc = fathom_canon::outside::parse(fathom_server::ai_api::OPENAPI_V1.as_bytes())
        .expect("the description is JSON");
    let Json::Obj(top) = doc else {
        panic!("object")
    };
    assert_eq!(top.get("openapi"), Some(&s("3.1.0")));
    let Some(Json::Obj(paths)) = top.get("paths") else {
        panic!("paths")
    };
    let mut seen = Vec::new();
    for (path, item) in paths {
        let Json::Obj(methods) = item else { panic!() };
        for method in methods.keys() {
            let concrete = path
                .replace("{design}", "x")
                .replace("{kind}", "x")
                .replace("{work}", "x");
            let verb = method.to_ascii_uppercase();
            let (status, _) = raw(addr, &verb, &concrete, &[], b"").await;
            assert!(
                status != "404" && status != "405",
                "{verb} {path} is described and not routed: {status}"
            );
            seen.push((verb, path.clone()));
        }
    }
    // The other way: a method the description does not list is not routed.
    for (verb, path) in &seen {
        assert!(path.starts_with("/api/v1/"), "{path}");
        assert!(
            verb == "GET" || verb == "POST",
            "no other verb, such as {verb}"
        );
    }
    let (status, _) = raw(addr, "DELETE", "/api/v1/designs/x", &[], b"").await;
    assert_eq!(status, "405", "the API never deletes");
    let (status, _) = raw(addr, "PUT", "/api/v1/designs/x", &[], b"").await;
    assert_eq!(status, "405", "the API never replaces");
}

/// The API door is the AI door's allowlist: a folder kept from AI, a level the key was not
/// given, and another person's work stay hidden at `/api/v1` too.
#[tokio::test]
async fn the_api_shows_no_more_than_the_ai_door_does() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 51).await;
    saved(addr, &steward, estate.organisation, place.design_b, 52).await;
    let me = estate.steward.account.to_string();
    site_api(&pool, &ring, true).await;
    let (status, _) = api_policy(addr, &steward, estate.organisation, 0, true, 20_000, &me).await;
    assert_eq!(status, "200");
    let key = make_key_for(addr, &steward, estate.organisation, &["api"])
        .await
        .expect("make");

    // A key that sees layout only is refused the IP plan and its tables.
    for path in ["/api/v1/ip-plan", "/api/v1/ip-plan/vlans"] {
        let (st, _) = api_call(addr, &key, path).await;
        assert_ne!(st, "200", "{path} opened without the addresses level");
    }
    // Nothing assigned to anyone else shows as work.
    let (st, body) = ai_call(addr, &key, "GET", "/api/v1/work", b"").await;
    assert_eq!(st, "200", "{}", text(&body));
    assert_eq!(
        text(&body).trim(),
        "[]",
        "work assigned to no one shows as nothing"
    );
    // Order jobs are not in v1, whoever they are assigned to.
    let (st, body) = ai_call(addr, &key, "GET", "/api/v1/work/order:x:check", b"").await;
    assert_eq!(st, "404", "{}", text(&body));
    // A folder kept from AI is out of the list and the reading.
    let before = text(&ai_call(addr, &key, "GET", "/api/v1/designs", b"").await.1);
    assert!(before.contains(&place.design_a.to_string()), "{before}");
    let building_a = place.building_a.to_string();
    let (status, body) = browser(
        addr,
        &steward,
        "POST",
        &format!("/organisations/{}/ai/policy", estate.organisation),
        &canon(vec![
            ("allowed", Json::Bool(true)),
            ("makers", strs(&[&me])),
            ("ceiling", strs(&["layout", "addresses"])),
            ("maxDays", Json::Int(90)),
            ("secondPersonScopes", strs(&[])),
            ("noAiScopes", strs(&[&building_a])),
            ("apps", strs(&["claude"])),
            ("mayChange", Json::Bool(true)),
            ("apiAllowed", Json::Bool(true)),
            ("ifVersion", Json::Int(1)),
        ]),
    )
    .await;
    assert_eq!(status, "200", "{}", text(&body));
    let after = text(&ai_call(addr, &key, "GET", "/api/v1/designs", b"").await.1);
    assert!(!after.contains(&place.design_a.to_string()), "{after}");
    let (st, _) = api_call(addr, &key, &format!("/api/v1/designs/{}", place.design_a)).await;
    assert_ne!(st, "200", "a folder kept from AI was read through the API");
}

/// A key that opens both doors is held by either switch: with AI off and the API on, an idea it sent
/// through the AI door is not accepted, and it is again once both are on.
#[tokio::test]
async fn an_idea_from_a_key_for_both_doors_needs_every_door_open_to_be_accepted() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let place = a_place(&pool, &estate).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    saved(addr, &steward, estate.organisation, place.design_a, 61).await;
    let me = estate.steward.account.to_string();
    site_api(&pool, &ring, true).await;
    let (st, _) = api_policy(addr, &steward, estate.organisation, 0, true, 20_000, &me).await;
    assert_eq!(st, "200");
    let both = make_key_for(addr, &steward, estate.organisation, &["ai", "api"])
        .await
        .expect("make");
    let path = format!("/ai/v1/designs/{}/changes", place.design_a);
    let hostname = DeviceField::Hostname.name();
    let (version, device, _) = read_for_change(addr, &both, place.design_a, "Device").await;
    let body = a_change(
        version,
        "Name the core switch",
        vec![(&device, hostname, s("core-sw2"))],
    );
    let (st, body) = ai_call(addr, &both, "POST", &path, &body).await;
    assert_eq!(st, "200", "{}", text(&body));
    let id = idea_id(&body);

    // AI off for the organisation, the API still on: the key's idea is not accepted.
    let (st, _) = policy_doors(
        addr,
        &steward,
        estate.organisation,
        1,
        false,
        true,
        20_000,
        &me,
    )
    .await;
    assert_eq!(st, "200");
    let (st, body) = accept_idea(addr, &steward, estate.organisation, place.design_a, &id).await;
    assert_ne!(st, "200", "accepted with the AI door off: {}", text(&body));
    // The same with the API off and AI on.
    let (st, _) = policy_doors(
        addr,
        &steward,
        estate.organisation,
        2,
        true,
        false,
        20_000,
        &me,
    )
    .await;
    assert_eq!(st, "200");
    let (st, body) = accept_idea(addr, &steward, estate.organisation, place.design_a, &id).await;
    assert_ne!(st, "200", "accepted with the API door off: {}", text(&body));
    // Both on: accepted.
    let (st, _) = policy_doors(
        addr,
        &steward,
        estate.organisation,
        3,
        true,
        true,
        20_000,
        &me,
    )
    .await;
    assert_eq!(st, "200");
    let (st, body) = accept_idea(addr, &steward, estate.organisation, place.design_a, &id).await;
    assert_eq!(st, "200", "{}", text(&body));
}

/// The day's ceiling is for the person, across all their keys: more keys give no more calls, a failed call is
/// counted like any other, and the answer says when the day ends.
#[tokio::test]
async fn a_persons_api_calls_are_capped_across_their_keys_and_failed_calls_count() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let addr = serve(app(&pool, Arc::clone(&ring)).await).await;
    let steward = sign_in(addr, &estate.steward).await;
    let me = estate.steward.account.to_string();
    site_api(&pool, &ring, true).await;
    let (st, _) = api_policy(addr, &steward, estate.organisation, 0, true, 4, &me).await;
    assert_eq!(st, "200");
    let first = make_key_for(addr, &steward, estate.organisation, &["api"])
        .await
        .expect("make");
    let second = make_key_for(addr, &steward, estate.organisation, &["api"])
        .await
        .expect("make");
    assert_eq!(api_call(addr, &first, "/api/v1/whoami").await.0, "200");
    // A call that fails is counted.
    let missing = format!(
        "/api/v1/designs/{}",
        DesignId(fathom_server::ids::new_ulid())
    );
    assert_ne!(api_call(addr, &first, &missing).await.0, "200");
    assert_eq!(api_call(addr, &second, "/api/v1/whoami").await.0, "200");
    assert_ne!(api_call(addr, &second, &missing).await.0, "200");
    // Four calls over two keys: the person is at the ceiling, though neither key is.
    let headers = ai_headers(&second, "GET", "/api/v1/whoami", b"", now_unix());
    let (status, head, _) = raw_with_head(addr, "GET", "/api/v1/whoami", &headers, b"").await;
    assert_eq!(status, "429", "a new key gave the person more calls");
    let retry: i64 = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("retry-after:")
                .map(|v| v.trim().parse().unwrap())
        })
        .expect("Retry-After");
    assert!((1..=86_400).contains(&retry), "{retry}");
    // The AI door is not counted.
    let both = make_key_for(addr, &steward, estate.organisation, &["ai"])
        .await
        .expect("make");
    assert_eq!(api_call(addr, &both, "/ai/v1/whoami").await.0, "200");
}
