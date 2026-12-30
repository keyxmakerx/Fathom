//! Firmware staging, against a real PostgreSQL, a real socket and the real
//! router — `src/firmware.rs` and `migrations/0017_firmware_staging.sql`.
//!
//! Follows `tests/design_api.rs`'s conventions exactly: `support::migrated_pool`,
//! `support::lock_the_site_chain` held for every test that signs in, and HTTP
//! spoken by hand because there is no HTTP client crate in this closure.
//!
//! **Every test is written against a claim and its name is the claim**
//! (CLAUDE.md rule 2). The refusals come first, because they are the feature:
//!
//! - the `draw` caller's refusal is compared **byte for byte** against the
//!   refusal for an organisation that does not exist, because the claim is that
//!   the two are indistinguishable and not merely that both are `403`;
//! - the lying declaration is checked by looking at the **directory**, not at
//!   the response, because the claim is that no bytes survived;
//! - the fetch token is checked against **captured log output**, because the
//!   claim is that it is never written, and a claim about logging can only be
//!   tested by capturing logging.

mod support;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use deadpool_postgres::Pool;

use fathom_server::api::{
    HEADER_COUNTER, HEADER_NONCE, HEADER_SESSION, HEADER_SIGNATURE, HEADER_TIMESTAMP, HEADER_TOKEN,
};
use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
use fathom_server::chains;
use fathom_server::client_address::ClientAddress;
use fathom_server::crypto::Key32;
use fathom_server::firmware::{self, FirmwareState, FirmwareStore, HEADER_UPLOAD_TOKEN};
use fathom_server::grants::{self, Authority, EpochWatch, GenesisGrant, GrantRequest};
use fathom_server::keys::{self, KeyRing};
use fathom_server::repo::{self, AccountId, OrganisationId, ScopeId, ScopeKind};
use fathom_server::sessions::{self, SessionStore, SignInLimits};

/// The one master key this test database is encrypted under (ADR-0043 §4).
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
// Capturing what this binary logs
//
// The fetch token must appear in no log line. That is a claim about `tracing`,
// so it is tested by installing a subscriber and reading what came out. The
// subscriber is PROCESS-WIDE and can only be installed once, so every test in
// this binary logs into one buffer -- which is harmless, and in fact stronger:
// the assertion is "this token appears nowhere in anything this binary logged",
// not "nowhere in this one call".
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

static LOGS: OnceLock<Capture> = OnceLock::new();

/// Everything this binary logs, at `TRACE` — because a leak that only shows up
/// at `debug` is still a leak.
fn logs() -> &'static Capture {
    LOGS.get_or_init(|| {
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(capture.clone())
            .finish();
        let _ = tracing::subscriber::set_global_default(subscriber);
        capture
    })
}

// ---------------------------------------------------------------------------
// Fixtures — `tests/design_api.rs`'s, unchanged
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

async fn a_scope(pool: &Pool, estate: &Estate) -> ScopeId {
    repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        &unique("net"),
    )
    .await
    .expect("create scope")
    .id
}

const TEST_SOURCE_HEADER: &str = "x-fathom-test-source";

fn a_source_of_its_own() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "203.0.113.11-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// A staging directory of this test's own, so that "the partial file was
/// deleted" is a statement about a directory nothing else writes to.
fn a_staging_directory() -> StagingDir {
    let dir = std::env::temp_dir().join(unique("fathom-firmware"));
    std::fs::create_dir_all(&dir).expect("create this test's staging directory");
    StagingDir(dir)
}

/// Removes the staging directory when the test ends, so runs do not fill the disk.
struct StagingDir(PathBuf);

impl std::ops::Deref for StagingDir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn files_in(dir: &PathBuf) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read the staging directory")
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// The real router: `api::router` for sign-in and nonces, merged with
/// `firmware::router` — exactly the shape `src/main.rs` is meant to assemble.
async fn app(pool: &Pool, ring: Arc<KeyRing>, directory: PathBuf) -> axum::Router {
    app_with(pool, ring, directory, |store| store).await
}

/// [`app`], with the store's limits changed first (sign-off r62's tests).
async fn app_with(
    pool: &Pool,
    ring: Arc<KeyRing>,
    directory: PathBuf,
    limits: impl FnOnce(FirmwareStore) -> FirmwareStore,
) -> axum::Router {
    let _ = logs();
    let sessions = Arc::new(store(pool, Arc::clone(&ring)).await);
    let watch = Arc::new(EpochWatch::new());

    let api_state = fathom_server::api::ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::clone(&watch),
        ring: Arc::clone(&ring),
        client_address: ClientAddress::header(TEST_SOURCE_HEADER),
    };
    let firmware_state = FirmwareState {
        sessions,
        watch,
        ring,
        store: Arc::new(limits(
            FirmwareStore::open(
                directory,
                64 * 1024 * 1024,
                Some("https://fathom.test.invalid".to_string()),
                ClientAddress::header(TEST_SOURCE_HEADER),
            )
            .expect("this test's staging directory is usable"),
        )),
    };
    fathom_server::api::router(api_state).merge(firmware::router(firmware_state))
}

// ---------------------------------------------------------------------------
// Speaking HTTP by hand — `tests/design_api.rs`'s pattern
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
    (status, resp_body)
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

/// One string field out of a canonical-JSON answer.
///
/// Crude on purpose: `fathom-canon` emits `"key":"value"` with no spaces, and
/// every value read here is a hex string, an id or a URL — none of which can
/// contain a quote or a backslash. A general JSON reader would be a
/// dependency, and this file has no need of one.
fn json_str(body: &[u8], key: &str) -> String {
    let text = String::from_utf8_lossy(body).into_owned();
    let needle = format!("\"{key}\":\"");
    let start = text
        .find(&needle)
        .unwrap_or_else(|| panic!("no {key} in {text}"))
        + needle.len();
    let rest = &text[start..];
    let end = rest.find('"').expect("a closing quote");
    rest[..end].to_string()
}

/// Sign in as a browser would and make one signed request.
async fn call(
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
    let signature = session_key.sign(&message);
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
// Building the messages
// ---------------------------------------------------------------------------

fn declaration(filename: &str, byte_length: u64, sha256: &[u8; 32]) -> Vec<u8> {
    let mut out = Vec::new();
    lp(&mut out, filename.as_bytes());
    lp(&mut out, &byte_length.to_le_bytes());
    lp(&mut out, sha256);
    out
}

/// Bytes that stand in for an image. Not random: a fixed pattern makes a
/// truncation visible in a hex dump when something goes wrong.
fn an_image(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

fn sha256_of(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}

/// `declaration` plus the optional trailing platform and version (`0038`); an
/// empty string is "not given".
fn labelled_declaration(
    filename: &str,
    byte_length: u64,
    sha256: &[u8; 32],
    platform: &str,
    version: &str,
) -> Vec<u8> {
    let mut out = declaration(filename, byte_length, sha256);
    lp(&mut out, platform.as_bytes());
    lp(&mut out, version.as_bytes());
    out
}

/// Declare, then send the bytes, and return the staged image's id.
async fn stage(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    scope: ScopeId,
    filename: &str,
    bytes: &[u8],
) -> String {
    stage_labelled(addr, person, organisation, scope, filename, bytes, "", "").await
}

#[allow(clippy::too_many_arguments)]
async fn stage_labelled(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    scope: ScopeId,
    filename: &str,
    bytes: &[u8],
    platform: &str,
    version: &str,
) -> String {
    let digest = sha256_of(bytes);
    let body = if platform.is_empty() && version.is_empty() {
        declaration(filename, bytes.len() as u64, &digest)
    } else {
        labelled_declaration(filename, bytes.len() as u64, &digest, platform, version)
    };
    let (status, body) = call(
        addr,
        person,
        "POST",
        &format!("/organisations/{organisation}/scopes/{scope}/firmware"),
        &body,
    )
    .await;
    assert_eq!(status, "200", "declare: {}", String::from_utf8_lossy(&body));
    let image = json_str(&body, "image_id");
    let token = json_str(&body, "upload_token");

    let (status, body) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{image}"),
        &[(HEADER_UPLOAD_TOKEN, token)],
        bytes,
    )
    .await;
    assert_eq!(status, "200", "upload: {}", String::from_utf8_lossy(&body));
    image
}

// ---------------------------------------------------------------------------
// Refusals first
// ---------------------------------------------------------------------------

/// Staging is a `steward` act. A `draw` caller is refused — and the refusal
/// for an organisation that does not exist is the same bytes, so the route
/// cannot be walked to find out which organisations are real.
/// A signed firmware route reads at this surface's own 64 KiB cap, never the 1 MiB every other
/// signed route allows: the signature cannot be checked until the body is read, so the cap is what
/// an unauthenticated caller can make the server hold. (It was lost once, when the extractor was
/// made one shared module; code structure review, H2.)
/// Open a firmware window for a fresh plan and return its id.
async fn a_window(addr: SocketAddr, person: &Person, organisation: OrganisationId) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let plan = format!("01P{:011}{:012}", now_ms() % 100_000_000_000, n);
    let (status, opened) = call(
        addr,
        person,
        "POST",
        &format!("/organisations/{organisation}/firmware/windows"),
        format!("{{\"design\":\"{plan}\",\"plan\":\"maintenance-plan:{plan}\"}}\n").as_bytes(),
    )
    .await;
    assert_eq!(
        status,
        "200",
        "open a window: {}",
        String::from_utf8_lossy(&opened)
    );
    json_str(&opened, "window")
}

/// Open a firmware window for a fresh plan, then issue a fetch URL for `image` inside it.
async fn issue_url(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    image: &impl std::fmt::Display,
) -> (String, Vec<u8>) {
    issue_url_with(addr, person, organisation, image, "").await
}

/// [`issue_url`] with extra members for the body (`"allowed_sources":[...]`).
async fn issue_url_with(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    image: &impl std::fmt::Display,
    extra: &str,
) -> (String, Vec<u8>) {
    let window = a_window(addr, person, organisation).await;
    // A link with no list is refused, so the default is this machine's own address (the tests'
    // devices fetch from it); a test passing its own list replaces it.
    let extra = if extra.is_empty() {
        "\"allowed_sources\":[\"127.0.0.1\"],"
    } else {
        extra
    };
    call(
        addr,
        person,
        "POST",
        &format!("/organisations/{organisation}/firmware/{image}/fetch-urls"),
        format!("{{{extra}\"window\":\"{window}\"}}\n").as_bytes(),
    )
    .await
}

#[tokio::test]
async fn a_signed_firmware_body_over_its_own_cap_is_refused_before_anything_else() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let path = format!(
        "/organisations/{}/scopes/{scope}/firmware",
        estate.organisation
    );
    let over = vec![b'x'; fathom_server::firmware::MAX_SIGNED_BODY + 1];
    let (status, body) = call(addr, &estate.steward, "POST", &path, &over).await;
    assert_eq!(status, "400", "a body one byte over the firmware cap");
    // Refused by the extractor's cap, not read and refused by the firmware parser: under the
    // general 1 MiB cap the same bytes would reach the parser and say "is not the shape".
    assert_eq!(
        body,
        b"malformed request\n",
        "refused at the cap: {}",
        String::from_utf8_lossy(&body)
    );
    let under = vec![b'x'; fathom_server::firmware::MAX_SIGNED_BODY];
    let (status, body) = call(addr, &estate.steward, "POST", &path, &under).await;
    assert_eq!(status, "400");
    assert_ne!(
        body, b"malformed request\n",
        "a body at the cap reaches the parser"
    );
}

#[tokio::test]
async fn a_draw_caller_is_refused_staging_and_cannot_tell_a_real_organisation_from_an_invented_one()
{
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(512);
    let body = declaration(
        "junos-install-21.4R3.tgz",
        bytes.len() as u64,
        &sha256_of(&bytes),
    );

    let (real_status, real_body) = call(
        addr,
        &drawer,
        "POST",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            estate.organisation
        ),
        &body,
    )
    .await;

    // An organisation id shaped exactly like a real one, that nothing was ever
    // created under.
    let invented = OrganisationId(fathom_server::ids::new_ulid());
    let (invented_status, invented_body) = call(
        addr,
        &drawer,
        "POST",
        &format!("/organisations/{invented}/scopes/{scope}/firmware"),
        &body,
    )
    .await;

    assert_eq!(
        real_status,
        "403",
        "a draw caller must not stage firmware: {}",
        String::from_utf8_lossy(&real_body)
    );
    assert_eq!(
        real_status, invented_status,
        "a real organisation the caller cannot steward and one that never existed must answer \
         identically"
    );
    assert_eq!(
        real_body, invented_body,
        "the refusal body must not differ either, or the two are distinguishable after all"
    );
    assert!(
        files_in(&directory).is_empty(),
        "a refused declaration must leave nothing on disk: {:?}",
        files_in(&directory)
    );
}

/// The declared hash is a claim. A claim that is false produces no staged
/// image, and — the part that matters — **no file**.
#[tokio::test]
async fn a_declaration_whose_hash_is_a_lie_is_caught_and_the_partial_file_is_deleted() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(64 * 1024);
    // The right length, the wrong hash: the only thing that can catch this is
    // hashing the bytes that actually arrive.
    let lie = [0xAAu8; 32];
    assert_ne!(lie, sha256_of(&bytes));

    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            estate.organisation
        ),
        &declaration("junos-install-21.4R3.tgz", bytes.len() as u64, &lie),
    )
    .await;
    assert_eq!(status, "200", "declare: {}", String::from_utf8_lossy(&body));
    let image = json_str(&body, "image_id");
    let token = json_str(&body, "upload_token");

    let (status, body) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{image}"),
        &[(HEADER_UPLOAD_TOKEN, token)],
        &bytes,
    )
    .await;
    assert_eq!(
        status, "409",
        "an upload whose hash does not match the declaration must be refused"
    );
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("NOTHING WAS STAGED"), "{text}");

    assert!(
        files_in(&directory).is_empty(),
        "the partial file must be deleted: {:?}",
        files_in(&directory)
    );

    // ...and the image is not staged, and reports no hash at all. The declared
    // hash is never echoed back as if this server had computed it.
    let (status, list) = call(
        addr,
        &estate.steward,
        "GET",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            estate.organisation
        ),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&list);
    assert!(text.contains("\"state\":\"failed\""), "{text}");
    assert!(text.contains("\"sha256\":null"), "{text}");
    assert!(
        !text.contains(&hex(lie)),
        "the declared hash must never appear in an answer:\n{text}"
    );
}

/// Trap 2 of `docs/UPGRADING-A-JUNIPER.md`, which is the whole reason this
/// feature exists: a short transfer must not become a file anybody serves.
#[tokio::test]
async fn a_truncated_upload_is_caught_and_nothing_is_staged() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let whole = an_image(40_000);
    let digest = sha256_of(&whole);

    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            estate.organisation
        ),
        &declaration("junos-install-21.4R3.tgz", whole.len() as u64, &digest),
    )
    .await;
    assert_eq!(status, "200", "declare");
    let image = json_str(&body, "image_id");
    let token = json_str(&body, "upload_token");

    // Everything but the last hundred bytes.
    let (status, body) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{image}"),
        &[(HEADER_UPLOAD_TOKEN, token)],
        &whole[..whole.len() - 100],
    )
    .await;
    assert_eq!(status, "409", "a short upload must be refused");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("NOTHING WAS STAGED"), "{text}");
    assert!(
        text.contains(&format!("{} bytes arrived", whole.len() - 100)),
        "the refusal must say how much actually arrived: {text}"
    );

    assert!(
        files_in(&directory).is_empty(),
        "the partial file must be deleted: {:?}",
        files_in(&directory)
    );
}

/// An upload token is spent by the transfer it authorises, and a second
/// presentation of it buys nothing.
#[tokio::test]
async fn an_upload_token_works_once() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(8192);
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            estate.organisation
        ),
        &declaration("junos.tgz", bytes.len() as u64, &sha256_of(&bytes)),
    )
    .await;
    assert_eq!(status, "200", "declare");
    let image = json_str(&body, "image_id");
    let token = json_str(&body, "upload_token");

    let (first, _) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{image}"),
        &[(HEADER_UPLOAD_TOKEN, token.clone())],
        &bytes,
    )
    .await;
    assert_eq!(first, "200", "the first upload");

    let (second, body) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{image}"),
        &[(HEADER_UPLOAD_TOKEN, token)],
        &bytes,
    )
    .await;
    assert_eq!(
        second,
        "401",
        "a spent upload token must buy nothing: {}",
        String::from_utf8_lossy(&body)
    );

    // The staged file is still exactly what arrived the first time.
    assert_eq!(files_in(&directory), vec![format!("{image}.img")]);
    assert_eq!(
        std::fs::read(directory.join(format!("{image}.img"))).expect("the staged file"),
        bytes
    );
}

/// The whole shape, end to end: the hash Fathom reports is the hash of the
/// bytes Fathom holds, a device collects them once, and a second attempt with
/// the same URL gets nothing.
#[tokio::test]
async fn a_fetch_url_serves_the_staged_bytes_once_and_then_never_again() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(100_000);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &bytes,
    )
    .await;

    let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    assert_eq!(
        status,
        "200",
        "issue a fetch url: {}",
        String::from_utf8_lossy(&body)
    );

    // The hash in the answer is the hash of the bytes on disk, computed by
    // this server, and the commands carry it.
    assert_eq!(json_str(&body, "sha256"), hex(sha256_of(&bytes)));
    let url = json_str(&body, "fetch_url");
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains(&format!(
            "file copy {url} /var/tmp/junos-install-ex-x86-64-21.4R3-S5.5.tgz"
        )),
        "the copy command must carry the real URL and name the file the checksum reads:\n{text}"
    );
    assert!(
        text.contains("file checksum sha-256 /var/tmp/junos-install-ex-x86-64-21.4R3-S5.5.tgz"),
        "{text}"
    );

    let path = url
        .strip_prefix("https://fathom.test.invalid")
        .expect("the configured base url");

    // A `HEAD` first (a proxy, a link preview, a cautious client) must not spend
    // the one `GET`: axum would otherwise run the `GET` handler for it.
    let (status, _) = raw_request(addr, "HEAD", path, &[], b"").await;
    assert_eq!(status, "405", "HEAD is refused without touching the token");

    let (status, served) = raw_request(addr, "GET", path, &[], b"").await;
    assert_eq!(status, "200", "the device's first fetch, after a HEAD");
    assert_eq!(served, bytes, "exactly the staged bytes, and nothing else");

    let (status, body) = raw_request(addr, "GET", path, &[], b"").await;
    assert_eq!(
        status,
        "401",
        "a fetch URL is single use: {}",
        String::from_utf8_lossy(&body)
    );
}

/// **A fetch URL limited to named addresses refuses every other address without
/// spending the URL, and a right address still gets it exactly once.** Written
/// against what the server really sees: the test router believes one header from
/// loopback, so the test chooses the source address, IPv6 and IPv4-mapped included.
#[tokio::test]
async fn a_fetch_url_limited_to_addresses_refuses_others_without_spending_the_url() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(50_000);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &bytes,
    )
    .await;

    let issue = |extra: &'static str| {
        let steward = &estate.steward;
        let organisation = estate.organisation;
        let image = image.clone();
        async move { issue_url_with(addr, steward, organisation, &image, extra).await }
    };

    // A limit that is not a list of addresses is refused, and nothing is issued.
    let (status, _) = issue("\"allowed_sources\":[\"the lab\"],").await;
    assert_eq!(status, "400");

    let (status, body) = issue("\"allowed_sources\":[\"10.20.0.0/24\",\"2001:db8::7\"],").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("10.20.0.0/24"));
    let url = json_str(&body, "fetch_url");
    let path = url.strip_prefix("https://fathom.test.invalid").unwrap();

    // Wrong addresses: a neighbouring range, a different v6 address, no address
    // at all (the header is unparseable), each refused as an unusable URL.
    for wrong in [
        "10.21.0.5",
        "2001:db8::8",
        "not-an-address",
        "::ffff:10.21.0.5",
    ] {
        let (status, _) = raw_request(
            addr,
            "GET",
            path,
            &[(TEST_SOURCE_HEADER, wrong.to_string())],
            b"",
        )
        .await;
        assert_eq!(status, "401", "from {wrong}");
    }

    // The right address still gets it: here an IPv4-mapped IPv6 form of one in range,
    // which a dual-stack listener reports for a v4 peer.
    let (status, served) = raw_request(
        addr,
        "GET",
        path,
        &[(TEST_SOURCE_HEADER, "::ffff:10.20.0.9".to_string())],
        b"",
    )
    .await;
    assert_eq!(status, "200", "the refusals above did not spend the URL");
    assert_eq!(served, bytes);

    // And only once.
    let (status, _) = raw_request(
        addr,
        "GET",
        path,
        &[(TEST_SOURCE_HEADER, "10.20.0.9".to_string())],
        b"",
    )
    .await;
    assert_eq!(status, "401");

    // A listed v6 address works on a fresh URL.
    let (_, body) = issue("\"allowed_sources\":[\"2001:db8::7\"],").await;
    let url = json_str(&body, "fetch_url");
    let path = url.strip_prefix("https://fathom.test.invalid").unwrap();
    let (status, _) = raw_request(
        addr,
        "GET",
        path,
        &[(TEST_SOURCE_HEADER, "2001:db8::7".to_string())],
        b"",
    )
    .await;
    assert_eq!(status, "200");
}

/// **The fetch streams.** The claim is not "the handler names a stream type" —
/// a type is not a measurement — it is that a fetch costs the server a buffer
/// and not an image, and that the bytes still arrive whole.
///
/// How this measures it. The router under test runs **in this process**, so
/// this process's resident set is the server's. The staged image is built once
/// and **deliberately kept alive** for the whole test, so the allocator is not
/// holding a free 40 MiB arena that a buffering implementation could quietly
/// reuse without the resident set moving. A baseline is taken after staging and
/// after the fetch URL is issued; the body is then read in fixed 64 KiB chunks,
/// hashed and discarded — never collected — with the resident set sampled on
/// every chunk. A handler that read the file whole would have to add the
/// image's size to the resident set before the first byte reached the socket.
///
/// `std::fs::read` of this image is 41,943,040 bytes; the bound asserted here
/// is a quarter of that. On Linux this reads `/proc/self/statm`; where that
/// file does not exist the memory half is skipped and the correctness half
/// still runs, which is stated rather than hidden.
///
/// It also pins the framing. `Body::from_stream` has no length of its own, so
/// without the explicit `Content-Length` the response would be chunked — and
/// the raw socket readers in this file would then see the chunk headers as
/// body. That is a real regression, so it is asserted directly.
#[tokio::test]
async fn a_large_image_streams_back_whole_and_the_server_never_holds_it() {
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    // 40 MiB: 160 chunks of the fetch path's 256 KiB, so the streaming loop is
    // exercised rather than incidentally skipped, and comfortably under the
    // 64 MiB `max_image_bytes` this test router is built with.
    let length = 40 * 1024 * 1024;
    let bytes = an_image(length);
    let expected = sha256_of(&bytes);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &bytes,
    )
    .await;

    let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    assert_eq!(
        status,
        "200",
        "issue a fetch url: {}",
        String::from_utf8_lossy(&body)
    );
    let url = json_str(&body, "fetch_url");
    let path = url
        .strip_prefix("https://fathom.test.invalid")
        .expect("the configured base url");

    let baseline = resident_bytes();

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to the test router");
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .expect("write the fetch request");

    // Fixed buffer, hashing as it goes: this reader is the shape the claim is
    // about, so it must not itself accumulate the image.
    let mut buffer = vec![0u8; 64 * 1024];
    let mut head: Vec<u8> = Vec::new();
    let mut head_done = false;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut peak: u64 = 0;
    loop {
        let n = stream.read(&mut buffer).await.expect("read the response");
        if n == 0 {
            break;
        }
        let mut chunk = &buffer[..n];
        if !head_done {
            head.extend_from_slice(chunk);
            match head.windows(4).position(|w| w == b"\r\n\r\n") {
                None => continue,
                Some(split) => {
                    let body_start = head.split_off(split + 4);
                    head_done = true;
                    hasher.update(&body_start);
                    received += body_start.len() as u64;
                    chunk = &[];
                }
            }
        }
        hasher.update(chunk);
        received += chunk.len() as u64;
        if let (Some(base), Some(now)) = (baseline, resident_bytes()) {
            peak = peak.max(now.saturating_sub(base));
        }
    }

    let head = String::from_utf8_lossy(&head).to_lowercase();
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(
        head.contains(&format!("content-length: {length}")),
        "a streamed body still states its length, or a device cannot tell a truncated transfer \
         from a complete one:\n{head}"
    );
    assert!(
        !head.contains("transfer-encoding"),
        "the length is stated, so this must not also be chunked:\n{head}"
    );

    assert_eq!(received, length as u64, "every staged byte came back");
    assert_eq!(
        <[u8; 32]>::from(hasher.finalize()),
        expected,
        "the bytes that came back are the bytes that were staged"
    );

    match baseline {
        None => eprintln!(
            "resident set not readable on this platform; the memory half of \
             a_large_image_streams_back_whole_and_the_server_never_holds_it did not run"
        ),
        Some(_) => assert!(
            peak < (length as u64) / 4,
            "serving a {length}-byte image grew this process's resident set by {peak} bytes. A \
             fetch must cost a buffer, not an image — see src/firmware.rs's module doc"
        ),
    }

    // Held to here on purpose: see the doc comment. Freeing it earlier would
    // leave an arena a buffering implementation could reuse invisibly.
    assert_eq!(bytes.len(), length);
}

/// A download reads and hashes its whole image after its database work is done; the pool's connection must be
/// back in the pool by then. Watched from outside: once the "served" line is logged (the redemption is
/// committed) and before the first byte of the response, no connection of the pool may be in use (a few stray
/// samples are allowed, for other work in the pool). With the connection
/// kept for the whole read, one is always in use until the response ends, and this fails.
#[tokio::test]
async fn a_download_gives_its_database_connection_back_before_it_reads_the_image() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    // Big enough that the re-hash takes a good while even on a fast machine in a release build.
    let bytes = an_image(60 * 1024 * 1024);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "pool-held.tgz",
        &bytes,
    )
    .await;
    let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let url = json_str(&body, "fetch_url");
    let path = url
        .strip_prefix("https://fathom.test.invalid")
        .expect("the configured base url")
        .to_string();

    // Set when the first byte of the response arrives: the image has been read and hashed by then, so only the time
    // before it is the read this test is about.
    let head_arrived = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let head_flag = Arc::clone(&head_arrived);
    let request = tokio::spawn(async move {
        let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .expect("write");
        let mut sink = vec![0u8; 256 * 1024];
        loop {
            let n = stream.read(&mut sink).await.expect("read");
            head_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                break;
            }
        }
    });

    let in_use = || {
        let status = pool.status();
        status.size.saturating_sub(status.available.max(0) as usize)
    };
    let served = |text: &str| text.contains("firmware image served") && text.contains(&image);
    let mut samples = 0usize;
    let mut held = 0usize;
    let started = std::time::Instant::now();
    while !request.is_finished() && started.elapsed() < std::time::Duration::from_secs(120) {
        if served(&logs().text()) && !head_arrived.load(std::sync::atomic::Ordering::SeqCst) {
            samples += 1;
            if in_use() > 0 {
                held += 1;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    request.await.expect("the request finishes");
    assert!(
        samples > 0,
        "the response ended before the read could be watched: the image is too small to see"
    );
    // Other work in the same pool (a session check, say) may be seen now and then on a busy machine; a connection kept
    // for the whole read is seen in every sample.
    assert!(
        held * 2 < samples,
        "the pool's connection was in use in {held} of {samples} samples taken while the image was read"
    );
}

/// **A device that hangs up mid-transfer, twelve times, leaves no open file.**
///
/// The buffered version could not leak a file handle, because it held no handle
/// while the response was being written. Streaming holds one open for the
/// length of the transfer, so the question this answers is the one that
/// introduces: what happens to it when the device goes away, and can a switch
/// that retries badly accumulate handles until the process runs out.
///
/// Measured, not reasoned about. The router under test runs in this process, so
/// `/proc/self/fd` **is** the server's descriptor table; each entry is a symlink
/// to the file it holds, and this test's staging directory is its own, so a
/// descriptor pointing into it can only be a fetch's. Twelve fetch URLs are
/// issued for one 16 MiB image — far larger than any socket buffer, so each
/// transfer is certainly still running — each is fetched far enough to see body
/// bytes arrive, and then the socket is dropped without being drained.
///
/// The count is polled rather than asserted instantly: `tokio::fs::File`'s
/// close is handed to the blocking pool, so it is a moment behind the drop.
/// Waiting for it to reach zero and failing on the timeout is the honest shape
/// — a leak never reaches zero, however long the poll waits.
#[tokio::test]
async fn a_device_that_hangs_up_mid_transfer_leaves_no_open_file_behind() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    if open_files_under(&directory).is_none() {
        eprintln!(
            "/proc/self/fd is not readable on this platform; \
             a_device_that_hangs_up_mid_transfer_leaves_no_open_file_behind cannot measure"
        );
        return;
    }

    let bytes = an_image(16 * 1024 * 1024);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &bytes,
    )
    .await;

    for attempt in 0..12 {
        let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
        assert_eq!(
            status,
            "200",
            "issue fetch url {attempt}: {}",
            String::from_utf8_lossy(&body)
        );
        let url = json_str(&body, "fetch_url");
        let path = url
            .strip_prefix("https://fathom.test.invalid")
            .expect("the configured base url");

        let mut stream = tokio::net::TcpStream::connect(addr)
            .await
            .expect("connect to the test router");
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .expect("write the fetch request");

        // Read until the body has started, so the hang-up is genuinely
        // mid-transfer and not before the handler ever opened anything.
        let mut seen = Vec::new();
        let mut buffer = vec![0u8; 8 * 1024];
        while seen.len() < 64 * 1024 || !seen.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut buffer).await.expect("read the response");
            assert!(n > 0, "the transfer ended before it could be interrupted");
            seen.extend_from_slice(&buffer[..n]);
        }
        assert!(
            String::from_utf8_lossy(&seen[..64]).starts_with("HTTP/1.1 200"),
            "fetch {attempt} must have started: {}",
            String::from_utf8_lossy(&seen[..64])
        );

        // The device goes away. No shutdown, no drain: the socket is dropped
        // with 16 MiB still unsent, which is what a switch losing power does.
        drop(stream);
    }

    // Every one of the twelve is now abandoned. Wait for the descriptor count
    // to come back to zero; a leak would never get there.
    let mut left = usize::MAX;
    for _ in 0..100 {
        left = open_files_under(&directory).expect("checked above that this is readable");
        if left == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        left, 0,
        "twelve devices hung up mid-transfer and this process still holds {left} open descriptors \
         into the staging directory. A device that retries badly would exhaust the process's \
         descriptors"
    );
}

/// How many of this process's open descriptors point inside `directory`.
///
/// `None` where `/proc/self/fd` does not exist, which is stated by the caller
/// rather than silently passing.
fn open_files_under(directory: &PathBuf) -> Option<usize> {
    let entries = std::fs::read_dir("/proc/self/fd").ok()?;
    Some(
        entries
            .filter_map(|e| e.ok())
            .filter_map(|e| std::fs::read_link(e.path()).ok())
            .filter(|target| target.starts_with(directory))
            .count(),
    )
}

/// This process's resident set in bytes, or `None` where the kernel does not
/// publish it. Field two of `/proc/self/statm` is resident pages.
fn resident_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

/// A fetch URL that has run out of time is refused, and the refusal is the
/// same one an unknown token gets.
#[tokio::test]
async fn an_expired_fetch_url_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(4096);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos.tgz",
        &bytes,
    )
    .await;

    let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    assert_eq!(status, "200", "issue a fetch url");
    let url = json_str(&body, "fetch_url");
    let token_id = json_str(&body, "fetch_token_id");
    let path = url.strip_prefix("https://fathom.test.invalid").unwrap();

    // Wind the expiry back. `expires_at` is not a column the runtime role may
    // write at all -- `0017` grants UPDATE on the redemption columns and no
    // others -- so this needs the superuser, which is itself the point: nothing
    // reachable from a request can extend or revive a token's life.
    let su = support::superuser_client_on_test_database().await;
    // Both timestamps move: `0017` refuses a row whose expiry precedes its
    // issue, so the token is made to look like one issued two hours ago rather
    // than one with an impossible lifetime.
    su.execute(
        "UPDATE firmware_fetch_tokens \
            SET issued_at = now() - interval '2 hours', \
                expires_at = now() - interval '1 hour' \
         WHERE id = $1",
        &[&token_id],
    )
    .await
    .expect("wind the expiry back");

    let (status, _) = raw_request(addr, "GET", path, &[], b"").await;
    assert_eq!(status, "401", "an expired fetch URL must be refused");

    // ...and the refusal is indistinguishable from one for a token that was
    // never issued at all.
    let never_issued = hex([0x5au8; 32]);
    let (unknown_status, unknown_body) = raw_request(
        addr,
        "GET",
        &format!("/firmware/fetch/{never_issued}"),
        &[],
        b"",
    )
    .await;
    let (expired_status, expired_body) = raw_request(addr, "GET", path, &[], b"").await;
    assert_eq!(expired_status, unknown_status);
    assert_eq!(expired_body, unknown_body);
}

/// A filename never becomes a path. The obvious traversal is refused at the
/// door, and the directory is checked afterwards to prove nothing landed
/// anywhere at all.
#[tokio::test]
async fn a_filename_containing_dot_dot_or_a_slash_does_not_escape_the_directory() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(64);
    let digest = sha256_of(&bytes);
    let outside = directory.join("..").join("fathom-firmware-escape-probe");

    for attempt in [
        "../../../etc/cron.d/fathom",
        "../fathom-firmware-escape-probe",
        "/etc/passwd",
        "sub/dir/junos.tgz",
        "..",
    ] {
        let (status, body) = call(
            addr,
            &estate.steward,
            "POST",
            &format!(
                "/organisations/{}/scopes/{scope}/firmware",
                estate.organisation
            ),
            &declaration(attempt, bytes.len() as u64, &digest),
        )
        .await;
        assert_eq!(
            status,
            "400",
            "{attempt:?} must be refused: {}",
            String::from_utf8_lossy(&body)
        );
    }

    assert!(
        files_in(&directory).is_empty(),
        "nothing may be written by a refused declaration: {:?}",
        files_in(&directory)
    );
    assert!(
        !outside.exists(),
        "nothing may be written beside the staging directory either"
    );

    // And the positive half of the same claim: a real staging writes exactly
    // one file, named for the image id, inside the directory.
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-21.4R3.tgz",
        &bytes,
    )
    .await;
    assert_eq!(
        files_in(&directory),
        vec![format!("{image}.img")],
        "the on-disk name is the id, never the operator's filename"
    );
}

/// The fetch token is the credential. It is never written to a log line, for
/// the same reason the bootstrap token is not.
#[tokio::test]
async fn the_fetch_token_never_appears_in_a_log_line() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(2048);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos.tgz",
        &bytes,
    )
    .await;

    let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    assert_eq!(status, "200");
    let url = json_str(&body, "fetch_url");
    let token_id = json_str(&body, "fetch_token_id");
    let path = url.strip_prefix("https://fathom.test.invalid").unwrap();
    let token = path
        .strip_prefix("/firmware/fetch/")
        .expect("the token is the last segment")
        .to_string();
    assert_eq!(token.len(), 64, "256 bits, hex");

    let (status, _) = raw_request(addr, "GET", path, &[], b"").await;
    assert_eq!(status, "200", "the device's fetch");

    // ...and one refused fetch too, because a refusal is exactly where an
    // implementation is tempted to log what it was given.
    let (status, _) = raw_request(addr, "GET", path, &[], b"").await;
    assert_eq!(status, "401");

    let text = logs().text();

    // First, prove the capture is live: the fetch DID log, by image id.
    assert!(
        text.contains(&image),
        "this test proves a negative, so it must first prove the log was captured at all -- \
         nothing about the fetch was recorded:\n{text}"
    );
    assert!(
        text.contains(&token_id),
        "the token's ID is what ties a log line to the sealed entry, and it must be there:\n{text}"
    );

    // Then the claim.
    assert!(
        !text.contains(&token),
        "the fetch token appeared in a log line. It is the whole authorisation for those bytes"
    );
    assert!(
        !text.contains("/firmware/fetch/"),
        "the fetch PATH appeared in a log line, which carries the token inside it"
    );
}

/// Issuing and redeeming are acts, not reads, so each leaves a sealed entry on
/// the organisation's chain — and so does the staging that preceded them.
#[tokio::test]
async fn issuing_and_redeeming_a_fetch_url_both_land_on_the_organisations_chain() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(3000);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos.tgz",
        &bytes,
    )
    .await;

    let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    assert_eq!(status, "200");
    let url = json_str(&body, "fetch_url");
    let path = url.strip_prefix("https://fathom.test.invalid").unwrap();
    let (status, _) = raw_request(addr, "GET", path, &[], b"").await;
    assert_eq!(status, "200");

    // Read the chain as the superuser: an organisation chain's entries are
    // behind `organisation_id = app.tenant_id`, and this assertion is about
    // rows rather than about what a tenant can see.
    let su = support::superuser_client_on_test_database().await;
    let rows = su
        .query(
            "SELECT entry_type FROM chain_entries \
             WHERE chain_kind = 'org' AND organisation_id = $1 \
               AND entry_type LIKE 'firmware%' ORDER BY seq",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("read the organisation chain");
    let types: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    assert_eq!(
        types,
        vec![
            "firmware_staged".to_string(),
            "firmware_window_opened".to_string(),
            "firmware_fetch_issued".to_string(),
            "firmware_fetch_redeemed".to_string(),
        ],
        "staging, opening a window, issuing and redeeming each leave one sealed entry, in that order"
    );

    // The redemption's own row records which entry it is, so an auditor can
    // walk from the token to the chain.
    let redeemed: Option<i64> = su
        .query_one(
            "SELECT redeemed_seq FROM firmware_fetch_tokens WHERE image_id = $1",
            &[&image],
        )
        .await
        .expect("the token row")
        .get(0);
    assert!(
        redeemed.is_some(),
        "a redeemed token must name the entry that recorded it"
    );
}

/// The tenant boundary, on both of this module's doors.
#[tokio::test]
async fn an_account_in_another_organisation_can_neither_list_nor_reach_an_image() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let ours = bootstrap(&pool, &ring).await;
    let theirs = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &ours).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(1024);
    let image = stage(
        addr,
        &ours.steward,
        ours.organisation,
        scope,
        "junos.tgz",
        &bytes,
    )
    .await;

    // A steward of another organisation, with every capability in their own.
    let outsider = &theirs.steward;

    let (status, body) = call(
        addr,
        outsider,
        "GET",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            ours.organisation
        ),
        b"",
    )
    .await;
    assert_eq!(
        status,
        "403",
        "another organisation's steward must not list: {}",
        String::from_utf8_lossy(&body)
    );

    let (status, _) = call(
        addr,
        outsider,
        "POST",
        &format!(
            "/organisations/{}/firmware/{image}/fetch-urls",
            ours.organisation
        ),
        b"",
    )
    .await;
    assert_eq!(
        status, "403",
        "another organisation's steward must not be able to publish our bytes"
    );

    // And they cannot declare into our scope either.
    let (status, _) = call(
        addr,
        outsider,
        "POST",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            ours.organisation
        ),
        &declaration("junos.tgz", bytes.len() as u64, &sha256_of(&bytes)),
    )
    .await;
    assert_eq!(status, "403", "nor stage into our scope");

    // A caller with no token at all reaches the device door and gets nothing.
    let (status, _) = raw_request(
        addr,
        "GET",
        &format!("/firmware/fetch/{}", hex([0x11u8; 32])),
        &[],
        b"",
    )
    .await;
    assert_eq!(status, "401", "a guessed fetch token must buy nothing");
}

/// A `read` caller may see what is staged, with the hash and the commands, and
/// still may not stage or publish anything.
#[tokio::test]
async fn a_read_caller_sees_the_staged_image_and_its_real_hash_and_can_publish_nothing() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(5000);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-21.4R3.tgz",
        &bytes,
    )
    .await;

    let (status, body) = call(
        addr,
        &reader,
        "GET",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            estate.organisation
        ),
        b"",
    )
    .await;
    assert_eq!(status, "200", "a read caller may look");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains(&image), "{text}");
    assert!(text.contains(&hex(sha256_of(&bytes))), "{text}");
    assert!(text.contains("\"state\":\"staged\""), "{text}");
    assert!(
        text.contains("file checksum sha-256 /var/tmp/junos-install-21.4R3.tgz"),
        "the commands must carry this image's own filename: {text}"
    );
    // The list cannot hand out a URL, because this server keeps only the hash
    // of one. See `list_handler`'s own doc.
    assert!(
        !text.contains("https://fathom.test.invalid/firmware/fetch/"),
        "a GET must not mint or reveal a fetch URL: {text}"
    );

    let window = a_window(addr, &estate.steward, estate.organisation).await;
    let (status, _) = call(
        addr,
        &reader,
        "POST",
        &format!(
            "/organisations/{}/firmware/{image}/fetch-urls",
            estate.organisation
        ),
        format!("{{\"allowed_sources\":[\"127.0.0.1\"],\"window\":\"{window}\"}}\n").as_bytes(),
    )
    .await;
    assert_eq!(status, "403", "a read caller may not publish the bytes");
}

async fn list_firmware(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    scope: ScopeId,
) -> String {
    let (status, body) = call(
        addr,
        person,
        "GET",
        &format!("/organisations/{organisation}/scopes/{scope}/firmware"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    String::from_utf8(body).expect("JSON is UTF-8")
}

async fn issue_fetch_url(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    image: &str,
) -> String {
    let (status, body) = issue_url(addr, person, organisation, &image).await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    String::from_utf8(body).expect("JSON is UTF-8")
}

/// `0038`: the platform and version round-trip through declare, upload, list and
/// the fetch-URL answer, and the commands follow the platform -- including the URL
/// in the fetch-URL answer's copy line.
#[tokio::test]
async fn a_declared_platform_and_version_round_trip_and_choose_the_commands() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(2048);
    let sha = hex(sha256_of(&bytes));

    // The declare answer echoes the labels.
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!(
            "/organisations/{}/scopes/{scope}/firmware",
            estate.organisation
        ),
        &labelled_declaration(
            "cat9k_iosxe.17.09.04a.SPA.bin",
            bytes.len() as u64,
            &sha256_of(&bytes),
            "ios-xe",
            "17.09.04a",
        ),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"platform\":\"ios-xe\""), "{text}");
    assert!(text.contains("\"version\":\"17.09.04a\""), "{text}");

    let cisco = stage_labelled(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "cat9k_iosxe.17.09.04a.SPA.bin",
        &bytes,
        "ios-xe",
        "17.09.04a",
    )
    .await;
    let arista = stage_labelled(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "EOS-4.32.2F.swi",
        &bytes,
        "eos",
        "4.32.2F",
    )
    .await;
    let plain = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos.tgz",
        &bytes,
    )
    .await;

    let listed = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    for needle in [
        "\"platform\":\"ios-xe\"",
        "\"version\":\"17.09.04a\"",
        "\"platform\":\"eos\"",
        "\"version\":\"4.32.2F\"",
        "\"family\":\"ios-xe\"",
        "\"family\":\"eos\"",
        "install add file bootflash:cat9k_iosxe.17.09.04a.SPA.bin activate commit",
        "boot system flash:/EOS-4.32.2F.swi",
        // The image declared without labels is still shown the Junos steps.
        "file checksum sha-256 /var/tmp/junos.tgz",
        "\"platform\":null",
        "\"version\":null",
    ] {
        assert!(listed.contains(needle), "{needle} missing from {listed}");
    }
    assert!(listed.contains(&sha), "{listed}");

    // The fetch-URL answer uses the image's own platform, with the real URL.
    let issued = issue_fetch_url(addr, &estate.steward, estate.organisation, &cisco).await;
    let url = json_str(issued.as_bytes(), "fetch_url");
    assert!(issued.contains("\"platform\":\"ios-xe\""), "{issued}");
    assert!(
        issued.contains(&format!(
            "copy {url} bootflash:cat9k_iosxe.17.09.04a.SPA.bin"
        )),
        "{issued}"
    );
    assert!(!issued.contains("request system"), "{issued}");
    assert!(issued.contains(&sha), "{issued}");

    let issued = issue_fetch_url(addr, &estate.steward, estate.organisation, &arista).await;
    let url = json_str(issued.as_bytes(), "fetch_url");
    assert!(
        issued.contains(&format!("copy {url} flash:/EOS-4.32.2F.swi")),
        "{issued}"
    );

    let issued = issue_fetch_url(addr, &estate.steward, estate.organisation, &plain).await;
    let url = json_str(issued.as_bytes(), "fetch_url");
    assert!(
        issued.contains(&format!("file copy {url} /var/tmp/")),
        "{issued}"
    );
}

/// A platform that is a valid slug but has no steps written gets none, in both
/// answers, and is not shown Junos commands.
#[tokio::test]
async fn an_unknown_platform_is_staged_and_shows_no_steps() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(1024);
    let image = stage_labelled(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "sonic.bin",
        &bytes,
        "sonic",
        "202405",
    )
    .await;

    let listed = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert!(listed.contains("\"steps\":[]"), "{listed}");
    assert!(listed.contains("No steps are written"), "{listed}");
    assert!(!listed.contains("request system"), "{listed}");
    assert!(listed.contains(&hex(sha256_of(&bytes))), "{listed}");

    let issued = issue_fetch_url(addr, &estate.steward, estate.organisation, &image).await;
    assert!(issued.contains("\"steps\":[]"), "{issued}");
    assert!(issued.contains("\"fetch_url\":\"https://"), "{issued}");
}

/// Bad labels are refused with a 400 and nothing is declared.
#[tokio::test]
async fn a_malformed_platform_or_version_is_refused_and_nothing_is_declared() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(256);
    let digest = sha256_of(&bytes);
    let too_long_platform = "a".repeat(33);
    let too_long_version = "1".repeat(65);
    let cases: [(&str, &str); 9] = [
        ("IOS-XE", ""),
        ("ios xe", ""),
        ("ios_xe", ""),
        ("eos;reload", ""),
        (&too_long_platform, ""),
        ("eos", "1; reload"),
        ("eos", "4.32 2F"),
        ("eos", "$(id)"),
        ("eos", &too_long_version),
    ];
    for (platform, version) in cases {
        let (status, body) = call(
            addr,
            &estate.steward,
            "POST",
            &format!(
                "/organisations/{}/scopes/{scope}/firmware",
                estate.organisation
            ),
            &labelled_declaration("x.bin", bytes.len() as u64, &digest, platform, version),
        )
        .await;
        assert_eq!(
            status,
            "400",
            "platform {platform:?} version {version:?}: {}",
            String::from_utf8_lossy(&body)
        );
    }

    let listed = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert_eq!(
        listed.trim(),
        "[]",
        "no refused declaration left a row: {listed}"
    );
}

fn models_body(models: &[&str]) -> Vec<u8> {
    let items: Vec<String> = models.iter().map(|m| format!("{m:?}")).collect();
    format!("{{\"models\":[{}]}}\n", items.join(",")).into_bytes()
}

async fn put_models(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    image: &str,
    body: &[u8],
) -> (String, String) {
    let (status, body) = call(
        addr,
        person,
        "PUT",
        &format!("/organisations/{organisation}/firmware/{image}/models"),
        body,
    )
    .await;
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// `models` round-trip through declare and the list, and an image without any lists
/// an empty array.
#[tokio::test]
async fn declared_models_round_trip_and_a_bad_list_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(512);
    let digest = sha256_of(&bytes);
    let declare_path = format!(
        "/organisations/{}/scopes/{scope}/firmware",
        estate.organisation
    );
    let with_models = |models: &str| {
        let mut b = labelled_declaration("x.tgz", bytes.len() as u64, &digest, "junos", "21.4R3");
        lp(&mut b, models.as_bytes());
        b
    };

    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &declare_path,
        &with_models("EX2300-24P,EX2300-48P"),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(
        String::from_utf8_lossy(&body).contains("\"models\":[\"EX2300-24P\",\"EX2300-48P\"]"),
        "{}",
        String::from_utf8_lossy(&body)
    );
    let image = json_str(&body, "image_id");
    let token = json_str(&body, "upload_token");
    let (status, _) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{image}"),
        &[(HEADER_UPLOAD_TOKEN, token)],
        &bytes,
    )
    .await;
    assert_eq!(status, "200");
    let plain = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "plain.tgz",
        &bytes,
    )
    .await;

    let listed = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert!(
        listed.contains("\"models\":[\"EX2300-24P\",\"EX2300-48P\"]"),
        "{listed}"
    );
    assert!(listed.contains("\"models\":[]"), "{listed}");
    assert!(listed.contains(&plain), "{listed}");
    let issued = issue_fetch_url(addr, &estate.steward, estate.organisation, &image).await;
    assert!(
        issued.contains("\"models\":[\"EX2300-24P\",\"EX2300-48P\"]"),
        "{issued}"
    );

    let seventeen: Vec<String> = (0..17).map(|i| format!("M{i}")).collect();
    let too_many = seventeen.join(",");
    let too_long = "x".repeat(65);
    for bad in [
        "A,A", "A,,B", "A,", "a b", "A;B", "$(id)", &too_many, &too_long,
    ] {
        let (status, body) = call(
            addr,
            &estate.steward,
            "POST",
            &declare_path,
            &with_models(bad),
        )
        .await;
        assert_eq!(status, "400", "{bad:?}: {}", String::from_utf8_lossy(&body));
    }
    let listed = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert_eq!(
        listed.matches("\"image_id\"").count(),
        2,
        "refused declarations left no row: {listed}"
    );
}

/// The replace route: steward only, validated, sealed on the chain, and a no-op
/// seals nothing.
#[tokio::test]
async fn a_steward_can_replace_an_images_models_and_nobody_else_can() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let drawer = a_member_with(&pool, &ring, &estate, "drawer", Some(Capability::Draw)).await;
    let other = bootstrap(&pool, &ring).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos.tgz",
        &an_image(512),
    )
    .await;
    let org = estate.organisation;

    // Replace, then read back.
    let (status, body) = put_models(
        addr,
        &estate.steward,
        org,
        &image,
        &models_body(&["EX2300-24P", "EX2300-48P"]),
    )
    .await;
    assert_eq!(status, "200", "{body}");
    assert!(body.contains("\"changed\":true"), "{body}");
    assert!(
        body.contains("\"models\":[\"EX2300-24P\",\"EX2300-48P\"]"),
        "{body}"
    );
    let listed = list_firmware(addr, &estate.steward, org, scope).await;
    assert!(
        listed.contains("\"models\":[\"EX2300-24P\",\"EX2300-48P\"]"),
        "{listed}"
    );

    // The same list again changes and seals nothing.
    let (status, body) = put_models(
        addr,
        &estate.steward,
        org,
        &image,
        &models_body(&["EX2300-24P", "EX2300-48P"]),
    )
    .await;
    assert_eq!(status, "200", "{body}");
    assert!(body.contains("\"changed\":false"), "{body}");
    assert!(body.contains("\"changed_seq\":null"), "{body}");

    // Replace is replace: a shorter list, then empty.
    let (status, _) = put_models(
        addr,
        &estate.steward,
        org,
        &image,
        &models_body(&["EX2300-48P"]),
    )
    .await;
    assert_eq!(status, "200");
    let (status, _) = put_models(addr, &estate.steward, org, &image, &models_body(&[])).await;
    assert_eq!(status, "200");
    let listed = list_firmware(addr, &estate.steward, org, scope).await;
    assert!(listed.contains("\"models\":[]"), "{listed}");

    // Refused: not a steward, not a member, bad bodies, an image that is not there.
    let good = models_body(&["EX2300-24P"]);
    for (who, name) in [
        (&reader, "read"),
        (&drawer, "draw"),
        (&other.steward, "other org"),
    ] {
        let (status, _) = put_models(addr, who, org, &image, &good).await;
        assert_eq!(status, "403", "{name} must not replace models");
    }
    let seventeen: Vec<String> = (0..17).map(|i| format!("M{i}")).collect();
    let seventeen: Vec<&str> = seventeen.iter().map(String::as_str).collect();
    for (bad, why) in [
        (models_body(&["A", "A"]), "duplicate"),
        (models_body(&["a b"]), "space"),
        (models_body(&["x;y"]), "semicolon"),
        (models_body(&[&"x".repeat(65)]), "too long"),
        (models_body(&seventeen), "too many"),
        (b"{\"models\":[1]}\n".to_vec(), "not a string"),
        (b"{\"models\":[\"A\"],\"x\":1}\n".to_vec(), "extra key"),
        (b"{\"models\":[\"A\"]}".to_vec(), "no final newline"),
        (b"not json".to_vec(), "not json"),
    ] {
        let (status, body) = put_models(addr, &estate.steward, org, &image, &bad).await;
        assert_eq!(status, "400", "{why}: {body}");
    }
    let nothing = fathom_server::ids::new_ulid().to_string();
    let (status, _) = put_models(addr, &estate.steward, org, &nothing, &good).await;
    assert_eq!(status, "404", "no such image");

    // Only the real changes were sealed: three (set, shorten, clear).
    let su = support::superuser_client_on_test_database().await;
    let rows = su
        .query(
            "SELECT entry_type FROM chain_entries \
             WHERE chain_kind = 'org' AND organisation_id = $1 \
               AND entry_type = 'firmware_models_changed'",
            &[&org.to_string()],
        )
        .await
        .expect("read the organisation chain");
    assert_eq!(rows.len(), 3, "each real change is sealed, a no-op is not");
}

/// The database holds the same rule, so a row that skipped the handler still
/// cannot carry a platform or version that is not the shape.
#[tokio::test]
async fn the_database_refuses_a_malformed_platform_or_version_too() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let su = support::superuser_client_on_test_database().await;

    let many: Vec<String> = (0..17).map(|i| format!("M{i}")).collect();
    let models_cases: [Vec<String>; 4] = [
        vec!["A".to_string(), "A".to_string()],
        vec!["a b".to_string()],
        vec!["".to_string()],
        many,
    ];
    for models in &models_cases {
        let id = fathom_server::ids::new_ulid().to_string();
        let refused = su
            .execute(
                "INSERT INTO firmware_images \
                     (id, organisation_id, scope_id, filename, byte_length, declared_sha256, \
                      state, created_by, models) \
                 VALUES ($1, $2, $3, 'x.bin', 1, $4, 'declared', $5, $6)",
                &[
                    &id,
                    &estate.organisation.to_string(),
                    &scope.to_string(),
                    &vec![0u8; 32],
                    &estate.steward.account.to_string(),
                    models,
                ],
            )
            .await;
        assert!(refused.is_err(), "{models:?} must be refused");
    }

    for (platform, version) in [
        (Some("Eos"), None),
        (Some("a b"), None),
        (None, Some("")),
        (None, Some("1;2")),
    ] {
        let id = fathom_server::ids::new_ulid().to_string();
        let refused = su
            .execute(
                "INSERT INTO firmware_images \
                     (id, organisation_id, scope_id, filename, byte_length, declared_sha256, \
                      state, created_by, platform, version) \
                 VALUES ($1, $2, $3, 'x.bin', 1, $4, 'declared', $5, $6, $7)",
                &[
                    &id,
                    &estate.organisation.to_string(),
                    &scope.to_string(),
                    &vec![0u8; 32],
                    &estate.steward.account.to_string(),
                    &platform,
                    &version,
                ],
            )
            .await;
        assert!(refused.is_err(), "{platform:?} {version:?} must be refused");
    }
}

/// The directory is proved usable at startup, not at the first two-gigabyte
/// transfer.
#[test]
fn a_missing_or_unwritable_staging_directory_is_refused_at_startup() {
    let missing = std::env::temp_dir().join(unique("fathom-firmware-absent"));
    let err = match FirmwareStore::open(
        missing.clone(),
        1024,
        Some("https://example.invalid".to_string()),
        ClientAddress::peer(),
    ) {
        Ok(_) => panic!("a directory that does not exist cannot be staged into"),
        Err(e) => e,
    };
    assert_eq!(err.directory, missing);

    let file = std::env::temp_dir().join(unique("fathom-firmware-file"));
    std::fs::write(&file, b"not a directory").expect("write the probe file");
    let err = match FirmwareStore::open(
        file.clone(),
        1024,
        Some("https://example.invalid".to_string()),
        ClientAddress::peer(),
    ) {
        Ok(_) => panic!("a file is not a directory"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("not a directory"), "{err}");
    let _ = std::fs::remove_file(&file);

    let good = a_staging_directory();
    assert!(
        FirmwareStore::open(
            good.clone(),
            1024,
            Some("https://example.invalid".to_string()),
            ClientAddress::peer(),
        )
        .is_ok(),
        "a real, writable directory is accepted"
    );
    // ...and the probe file it wrote is gone again.
    assert!(files_in(&good).is_empty(), "{:?}", files_in(&good));
}

// ---------------------------------------------------------------------------
// Sign-off r62: room, uploads at once, stalls, and the bytes read again on send
// ---------------------------------------------------------------------------

/// Declare an image and return its id and upload token.
async fn declare(
    addr: SocketAddr,
    person: &Person,
    organisation: OrganisationId,
    scope: ScopeId,
    bytes: &[u8],
) -> (String, Vec<u8>, String, String) {
    let (status, body) = call(
        addr,
        person,
        "POST",
        &format!("/organisations/{organisation}/scopes/{scope}/firmware"),
        &declaration(
            "junos-install-21.4R3.tgz",
            bytes.len() as u64,
            &sha256_of(bytes),
        ),
    )
    .await;
    if status != "200" {
        return (status, body, String::new(), String::new());
    }
    let image = json_str(&body, "image_id");
    let token = json_str(&body, "upload_token");
    (status, body, image, token)
}

/// An upload's head and the first `first` bytes of its body, with the connection
/// left open: an upload in flight.
async fn start_upload(
    addr: SocketAddr,
    image: &str,
    token: &str,
    bytes: &[u8],
    first: usize,
) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;
    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to the test router");
    let head = format!(
        "POST /firmware/uploads/{image} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
         Content-Length: {}\r\n{HEADER_UPLOAD_TOKEN}: {token}\r\n\r\n",
        bytes.len()
    );
    stream.write_all(head.as_bytes()).await.expect("write head");
    stream
        .write_all(&bytes[..first])
        .await
        .expect("write the first bytes");
    stream
}

async fn status_of(stream: &mut tokio::net::TcpStream) -> (String, String) {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    (status, text)
}

/// One upload at a time per organisation. The second is refused with `429` while
/// the first is in flight, its token is NOT spent, and the same token works once
/// the first has finished.
#[tokio::test]
async fn a_second_upload_waits_for_the_first_and_keeps_its_token() {
    use tokio::io::AsyncWriteExt;

    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let first = an_image(200_000);
    let second = an_image(50_000);
    let (_, _, first_image, first_token) =
        declare(addr, &estate.steward, estate.organisation, scope, &first).await;
    let (_, _, second_image, second_token) =
        declare(addr, &estate.steward, estate.organisation, scope, &second).await;

    let mut in_flight = start_upload(addr, &first_image, &first_token, &first, 1000).await;
    // Let the server take the first upload's slot before the second arrives.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let (status, body) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{second_image}"),
        &[(HEADER_UPLOAD_TOKEN, second_token.clone())],
        &second,
    )
    .await;
    assert_eq!(status, "429", "{}", String::from_utf8_lossy(&body));
    assert!(
        String::from_utf8_lossy(&body).contains("still good"),
        "the refusal says the token can be used again: {}",
        String::from_utf8_lossy(&body)
    );

    in_flight
        .write_all(&first[1000..])
        .await
        .expect("finish the first upload");
    let (status, text) = status_of(&mut in_flight).await;
    assert_eq!(status, "200", "{text}");

    let (status, body) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{second_image}"),
        &[(HEADER_UPLOAD_TOKEN, second_token)],
        &second,
    )
    .await;
    assert_eq!(
        status,
        "200",
        "the refused token stays good: {}",
        String::from_utf8_lossy(&body)
    );
}

/// An organisation's images may add up to its limit and no more. The refusal
/// comes at the declaration, before a byte is sent, and nothing is declared.
#[tokio::test]
async fn a_declaration_past_the_organisations_room_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(
        app_with(&pool, Arc::clone(&ring), directory.clone(), |s| {
            s.with_space_limits(150_000, 10_000_000)
        })
        .await,
    )
    .await;

    stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &an_image(100_000),
    )
    .await;

    let (status, body, _, _) = declare(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        &an_image(60_000),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "507", "{text}");
    assert!(
        text.contains("This organisation's firmware holds 100000 bytes"),
        "{text}"
    );
    assert!(text.contains("Retire an image"), "{text}");

    // A smaller one still fits.
    let (status, body, _, _) = declare(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        &an_image(40_000),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
}

/// The whole staging directory has a limit too, counted from the files on disk.
#[tokio::test]
async fn a_declaration_past_the_servers_room_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(
        app_with(&pool, Arc::clone(&ring), directory.clone(), |s| {
            s.with_space_limits(10_000_000, 120_000)
        })
        .await,
    )
    .await;

    stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &an_image(100_000),
    )
    .await;
    let (status, body, _, _) = declare(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        &an_image(30_000),
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "507", "{text}");
    assert!(text.contains("This server's firmware"), "{text}");
    assert!(text.contains("Admin › Firmware"), "{text}");
}

/// An upload that goes quiet is dropped: `408`, the partial file deleted, and its
/// slot given back so the organisation's next upload is not blocked.
#[tokio::test]
async fn an_upload_that_goes_quiet_is_dropped_and_frees_its_place() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(
        app_with(&pool, Arc::clone(&ring), directory.clone(), |s| {
            s.with_upload_idle(std::time::Duration::from_millis(700))
        })
        .await,
    )
    .await;

    let bytes = an_image(100_000);
    let (_, _, image, token) =
        declare(addr, &estate.steward, estate.organisation, scope, &bytes).await;
    let mut quiet = start_upload(addr, &image, &token, &bytes, 500).await;
    let (status, text) = status_of(&mut quiet).await;
    assert_eq!(status, "408", "{text}");
    assert!(text.contains("nothing was staged"), "{text}");
    assert!(
        files_in(&directory).is_empty(),
        "the partial file is deleted: {:?}",
        files_in(&directory)
    );

    // The place it held is free again.
    stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &an_image(20_000),
    )
    .await;
}

/// The bytes are read again before a device gets them. A file changed on disk
/// after it was staged, even to the same length, is not sent.
#[tokio::test]
async fn an_image_changed_on_disk_after_staging_is_not_sent() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(80_000);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &bytes,
    )
    .await;

    // Same length, one byte different.
    let on_disk = directory.join(format!("{image}.img"));
    let mut changed = bytes.clone();
    changed[40_000] ^= 0xff;
    std::fs::write(&on_disk, &changed).expect("change the staged file");

    let answer = issue_fetch_url(addr, &estate.steward, estate.organisation, &image).await;
    let url = json_str(answer.as_bytes(), "fetch_url");
    let path = url
        .strip_prefix("https://fathom.test.invalid")
        .expect("the configured base url");
    let (status, body) = raw_request(addr, "GET", path, &[], b"").await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "500", "{text}");
    assert!(text.contains("has changed on the server"), "{text}");
    assert!(
        !body.windows(64).any(|w| w == &changed[..64]),
        "none of the changed bytes went out"
    );
}

/// The test's own [`FirmwareStore`] over `directory`, for calling the re-check
/// directly.
fn a_store_over(directory: &std::path::Path) -> FirmwareStore {
    FirmwareStore::open(
        directory.to_path_buf(),
        64 * 1024 * 1024,
        Some("https://fathom.test.invalid".to_string()),
        ClientAddress::header(TEST_SOURCE_HEADER),
    )
    .expect("this test's staging directory is usable")
}

/// Make an image due for its weekly re-check, as if eight days had passed, and,
/// when `forget_sha512`, as if it had been staged before `0059` (and so before
/// `0061`'s MD5 too).
async fn age(image: &str, forget_sha512: bool) {
    let su = support::superuser_client_on_test_database().await;
    su.execute(
        "UPDATE firmware_images SET last_checked_at = now() - interval '8 days', \
                computed_sha512 = CASE WHEN $2 THEN NULL ELSE computed_sha512 END, \
                computed_md5 = CASE WHEN $2 THEN NULL ELSE computed_md5 END \
         WHERE id = $1",
        &[&image, &forget_sha512],
    )
    .await
    .expect("age the image");
}

fn md5_of(bytes: &[u8]) -> [u8; 16] {
    use md5::{Digest, Md5};
    Md5::digest(bytes).into()
}

fn sha512_of(bytes: &[u8]) -> [u8; 64] {
    use sha2::{Digest, Sha512};
    Sha512::digest(bytes).into()
}

#[tokio::test]
async fn an_upload_works_out_a_sha512_too_and_the_list_shows_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(70_000);
    stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "cat9k_iosxe.17.09.04a.SPA.bin",
        &bytes,
    )
    .await;

    let list = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert!(list.contains(&hex(sha512_of(&bytes))), "{list}");
    assert!(
        list.contains(&format!("\"md5\":\"{}\"", hex(md5_of(&bytes)))),
        "the MD5 from the same pass (0061): {list}"
    );
    assert!(list.contains("\"last_checked_at_unix\":"), "{list}");
    assert!(list.contains("\"changed_at_unix\":null"), "{list}");
}

#[tokio::test]
async fn the_weekly_recheck_passes_a_good_file_fills_a_missing_sha512_and_marks_a_changed_one() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let store = a_store_over(&directory);
    let organisation = estate.organisation.to_string();

    let good = an_image(50_000);
    let good_id = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "good.bin",
        &good,
    )
    .await;
    let bad = an_image(60_000);
    let bad_id = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "bad.bin",
        &bad,
    )
    .await;

    // Just uploaded, so nothing is due yet.
    let first = firmware::recheck_due_in(&pool, &store, Some(&organisation))
        .await
        .expect("the re-check runs");
    assert_eq!(first, firmware::Rechecked::default());

    // Eight days on: the good one as if staged before `0059`, the bad one changed.
    age(&good_id, true).await;
    age(&bad_id, false).await;
    let mut changed = bad.clone();
    changed[30_000] ^= 0xff;
    std::fs::write(directory.join(format!("{bad_id}.img")), &changed).expect("change it");

    let list = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert!(!list.contains(&hex(sha512_of(&good))), "forgotten: {list}");

    let second = firmware::recheck_due_in(&pool, &store, Some(&organisation))
        .await
        .expect("the re-check runs");
    assert_eq!(
        second,
        firmware::Rechecked {
            matched: 1,
            changed: 1
        }
    );

    let list = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert!(
        list.contains(&hex(sha512_of(&good))),
        "the SHA-512 is filled once the SHA-256 matched: {list}"
    );
    assert!(
        !list.contains(&hex(sha512_of(&changed))),
        "never a SHA-512 of the changed bytes: {list}"
    );
    assert!(
        list.contains(&hex(md5_of(&good))),
        "the MD5 is filled once the SHA-256 matched: {list}"
    );
    assert_eq!(
        list.matches("\"changed_at_unix\":null").count(),
        1,
        "only the changed image is marked: {list}"
    );

    // Both were just checked, so a third pass finds nothing due.
    let third = firmware::recheck_due_in(&pool, &store, Some(&organisation))
        .await
        .expect("the re-check runs");
    assert_eq!(third, firmware::Rechecked::default());
}

#[tokio::test]
async fn the_recheck_marks_an_image_whose_file_is_gone() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let store = a_store_over(&directory);

    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "gone.bin",
        &an_image(10_000),
    )
    .await;
    age(&image, false).await;
    std::fs::remove_file(directory.join(format!("{image}.img"))).expect("remove it");

    let found = firmware::recheck_due_in(&pool, &store, Some(&estate.organisation.to_string()))
        .await
        .expect("the re-check runs");
    assert_eq!(
        found,
        firmware::Rechecked {
            matched: 0,
            changed: 1
        }
    );
    let list = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert!(!list.contains("\"changed_at_unix\":null"), "{list}");
}

#[tokio::test]
async fn a_steward_retires_an_image_its_file_goes_its_record_stays_and_links_stop() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;

    let bytes = an_image(20_000);
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "old.bin",
        &bytes,
    )
    .await;
    // A link asked for before retiring must not work after it.
    let answer = issue_fetch_url(addr, &estate.steward, estate.organisation, &image).await;
    let url = json_str(answer.as_bytes(), "fetch_url");
    let path = url
        .strip_prefix("https://fathom.test.invalid")
        .unwrap()
        .to_string();

    let retire = format!(
        "/organisations/{}/firmware/{image}/retire",
        estate.organisation
    );
    let (status, _) = call(addr, &reader, "POST", &retire, b"").await;
    assert_eq!(status, "403", "only a steward may retire");
    assert!(directory.join(format!("{image}.img")).exists());

    let (status, body) = call(addr, &estate.steward, "POST", &retire, b"").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("\"file_deleted\":true"));
    assert!(
        !directory.join(format!("{image}.img")).exists(),
        "the file is gone"
    );

    let list = list_firmware(addr, &estate.steward, estate.organisation, scope).await;
    assert!(list.contains(&image), "the record stays: {list}");
    assert!(list.contains("\"state\":\"retired\""), "{list}");
    assert!(!list.contains("\"retired_at_unix\":null"), "{list}");

    let (status, _) = raw_request(addr, "GET", &path, &[], b"").await;
    assert_eq!(status, "409", "a link issued before retiring is refused");
    let (status, _) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    assert_eq!(status, "409", "no new link for a retired image");
    let (status, _) = call(addr, &estate.steward, "POST", &retire, b"").await;
    assert_eq!(status, "409", "retiring twice is refused");

    let su = support::superuser_client_on_test_database().await;
    let retired: i64 = su
        .query_one(
            "SELECT count(*) FROM chain_entries \
             WHERE chain_kind = 'org' AND organisation_id = $1 AND entry_type = 'firmware_retired'",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("read the organisation chain")
        .get(0);
    assert_eq!(retired, 1, "retiring is sealed once");
}

#[tokio::test]
async fn a_link_can_be_asked_for_past_warnings_and_an_unknown_warning_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "warned.bin",
        &an_image(4_000),
    )
    .await;
    let path = format!(
        "/organisations/{}/firmware/{image}/fetch-urls",
        estate.organisation
    );

    let window = a_window(addr, &estate.steward, estate.organisation).await;
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &path,
        format!(
            "{{\"allowed_sources\":[\"203.0.113.9\"],\"warnings_passed\":[\"downgrade\",\"wrong_model\"],\"window\":\"{window}\"}}\n"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &path,
        b"{\"warnings_passed\":[\"trust me\"]}\n",
    )
    .await;
    assert_eq!(status, "400", "only known codes are sealed");

    // Sealed with the issue entry, which is the one place it belongs.
    let su = support::superuser_client_on_test_database().await;
    let issued: i64 = su
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE chain_kind = 'org' \
               AND organisation_id = $1 AND entry_type = 'firmware_fetch_issued'",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("read the organisation chain")
        .get(0);
    assert_eq!(issued, 1, "the refused ask sealed nothing");
}

#[tokio::test]
async fn a_steward_reads_the_firmware_activity_from_the_sealed_chain_and_a_reader_cannot() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "watched.bin",
        &an_image(3_000),
    )
    .await;

    let window2 = a_window(addr, &estate.steward, estate.organisation).await;
    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &format!(
            "/organisations/{}/firmware/{image}/fetch-urls",
            estate.organisation
        ),
        format!("{{\"allowed_sources\":[\"203.0.113.9\"],\"warnings_passed\":[\"wrong_model\"],\"window\":\"{window2}\"}}\n").as_bytes(),
    )
    .await;
    assert_eq!(status, "200");
    let url = json_str(&body, "fetch_url");
    let path = url.strip_prefix("https://fathom.test.invalid").unwrap();
    let (status, _) = raw_request(
        addr,
        "GET",
        path,
        &[(TEST_SOURCE_HEADER, "203.0.113.9".to_string())],
        b"",
    )
    .await;
    assert_eq!(status, "200");

    let activity = format!("/organisations/{}/firmware/activity", estate.organisation);
    let (status, _) = call(addr, &reader, "GET", &activity, b"").await;
    assert_eq!(status, "403", "where images went is a steward's to read");

    let (status, body) = call(addr, &estate.steward, "GET", &activity, b"").await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "200", "{text}");
    let newest = text.find("firmware_fetch_redeemed").expect("the download");
    let issued = text.find("firmware_fetch_issued").expect("the link");
    let staged = text.find("firmware_staged").expect("the upload");
    assert!(newest < issued && issued < staged, "newest first: {text}");
    assert!(
        text.contains("\"source\":\"203.0.113.9\""),
        "where it went: {text}"
    );
    assert!(
        text.contains("\"warnings_passed\":[\"wrong_model\"]"),
        "the warning passed: {text}"
    );
    assert!(text.contains(&image), "{text}");
    assert!(text.contains("\"by_name\":\""), "who, by name: {text}");
    assert!(
        !text.contains(path.trim_start_matches("/firmware/fetch/")),
        "never the token"
    );
}

/// Sign-off r71: a Steward sets their organisation's own total and the address its devices
/// download from on Steward › Firmware. Both hold at once, both are sealed with who did it,
/// and a member who is not a Steward cannot read or change them.
#[tokio::test]
async fn a_steward_sets_their_organisations_total_and_download_address() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let path = format!("/organisations/{}/firmware/settings", estate.organisation);

    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    let text = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(status, "200", "{text}");
    assert!(text.contains("\"ceiling\":null"), "{text}");
    assert!(text.contains("\"history\":[]"), "{text}");
    assert!(
        text.contains("\"fetch_base_url\":\"https://fathom.test.invalid\""),
        "the settings file's address: {text}"
    );

    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &an_image(1_500_000),
    )
    .await;

    // Two mebibytes and the address on the management network.
    let body = b"{\"fetch_base_url\":\"http://192.0.2.10:8080\",\"max_bytes\":2097152}\n";
    let (status, answer) = call(addr, &estate.steward, "PUT", &path, body).await;
    let text = String::from_utf8_lossy(&answer).into_owned();
    assert_eq!(status, "200", "{text}");
    assert!(
        text.contains("\"organisation_max_bytes\":2097152"),
        "{text}"
    );
    assert!(text.contains("firmware_org_settings_changed"), "{text}");
    assert!(text.contains("\"by_admin\":false"), "{text}");
    assert!(text.contains("\"by_name\":\"steward\""), "{text}");

    // Held to it: 1.5 MB is staged, so another 1 MB does not fit.
    let (status, body, _, _) = declare(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        &an_image(1_000_000),
    )
    .await;
    assert_eq!(status, "507", "{}", String::from_utf8_lossy(&body));

    // And a link now names the organisation's own address.
    let link = issue_fetch_url(addr, &estate.steward, estate.organisation, &image).await;
    assert!(
        link.contains("http://192.0.2.10:8080/firmware/fetch/"),
        "{link}"
    );

    // Too small, over the ceiling, and an address a device's copy command could misread.
    for (body, want) in [
        (
            &b"{\"fetch_base_url\":null,\"max_bytes\":1000}\n"[..],
            "400",
        ),
        (
            &b"{\"fetch_base_url\":null,\"max_bytes\":1125899906842624}\n"[..],
            "409",
        ),
        (
            &b"{\"fetch_base_url\":\"http://x.example;reboot\",\"max_bytes\":null}\n"[..],
            "400",
        ),
        (&b"{\"max_bytes\":null}\n"[..], "400"),
    ] {
        let (status, answer) = call(addr, &estate.steward, "PUT", &path, body).await;
        assert_eq!(status, want, "{}", String::from_utf8_lossy(&answer));
    }

    // Not a Steward: refused, before anything is read.
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let (status, _) = call(addr, &reader, "GET", &path, b"").await;
    assert_eq!(status, "403");
    let (status, _) = call(
        addr,
        &reader,
        "PUT",
        &path,
        b"{\"fetch_base_url\":null,\"max_bytes\":null}\n",
    )
    .await;
    assert_eq!(status, "403");
}

/// Owner, 2026-11-01: firmware is set on the server, not in `.env`. With no download address
/// anywhere, firmware still works up to the link, which is refused saying where to set one;
/// once a Steward (or the admin) names one, the link uses it.
#[tokio::test]
async fn with_no_address_in_the_file_a_link_waits_for_one_set_on_the_page() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(
        app_with(&pool, Arc::clone(&ring), directory.clone(), |s| {
            s.with_fetch_base_url(None)
        })
        .await,
    )
    .await;
    let path = format!("/organisations/{}/firmware/settings", estate.organisation);

    let (status, body) = call(addr, &estate.steward, "GET", &path, b"").await;
    let text = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(status, "200", "{text}");
    assert!(text.contains("\"fetch_base_url\":null"), "{text}");

    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &an_image(200_000),
    )
    .await;
    let (status, body) = issue_url(addr, &estate.steward, estate.organisation, &image).await;
    let text = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(status, "409", "{text}");
    assert!(text.contains("Admin › Firmware"), "{text}");

    let (status, answer) = call(
        addr,
        &estate.steward,
        "PUT",
        &path,
        b"{\"fetch_base_url\":\"http://10.0.0.5:8080\",\"max_bytes\":null}\n",
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
    let link = issue_fetch_url(addr, &estate.steward, estate.organisation, &image).await;
    assert!(
        link.contains("http://10.0.0.5:8080/firmware/fetch/"),
        "{link}"
    );
}

// ---------------------------------------------------------------------------
// The Firmware permission (sign-off r95)
// ---------------------------------------------------------------------------

/// Sign-off r95: a person given `firmware` does every firmware act a steward
/// did (declare and upload, set models, issue a one-time link, retire) and
/// nothing else a steward does: not the organisation's firmware activity, not
/// its firmware settings, and not handing out access.
#[tokio::test]
async fn a_firmware_holder_stages_links_and_retires_but_cannot_see_activity_settings_or_grant() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let holder = a_member_with(&pool, &ring, &estate, "fw", Some(Capability::Firmware)).await;
    let other = a_member_with(&pool, &ring, &estate, "other", None).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let org = estate.organisation;

    let bytes = an_image(4_096);
    let image = stage(
        addr,
        &holder,
        org,
        scope,
        "junos-install-23.4R2.tgz",
        &bytes,
    )
    .await;

    let (status, body) =
        put_models(addr, &holder, org, &image, &models_body(&["ex4300-48t"])).await;
    assert_eq!(
        status, "200",
        "a firmware holder sets an image's models: {body}"
    );

    let answer = issue_fetch_url(addr, &holder, org, &image).await;
    assert!(
        !json_str(answer.as_bytes(), "fetch_url").is_empty(),
        "a firmware holder gets a one-time link: {answer}"
    );

    let (status, body) = call(
        addr,
        &holder,
        "GET",
        &format!("/organisations/{org}/firmware/activity"),
        b"",
    )
    .await;
    assert_eq!(
        status,
        "403",
        "the organisation's firmware activity stays a steward's: {}",
        String::from_utf8_lossy(&body)
    );
    let (status, _) = call(
        addr,
        &holder,
        "GET",
        &format!("/organisations/{org}/firmware/settings"),
        b"",
    )
    .await;
    assert_eq!(status, "403", "firmware settings stay a steward's");

    let (status, body) = call(
        addr,
        &holder,
        "POST",
        &format!("/organisations/{org}/firmware/{image}/retire"),
        b"",
    )
    .await;
    assert_eq!(
        status,
        "200",
        "a firmware holder retires an image: {}",
        String::from_utf8_lossy(&body)
    );

    // Granting is a steward's act, and firmware is below steward.
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, org, holder.account)
        .await
        .expect("tenant context");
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
    let refused = grants::propose_grant(
        &tx,
        &auth,
        &GrantRequest {
            scope: None,
            subject: other.account,
            capability: Capability::Read,
            expires_at_unix: now_unix() + 30 * 24 * 3600,
        },
    )
    .await;
    assert!(
        refused.is_err(),
        "a firmware holder must not hand out access"
    );
}

/// `0070`: the browser cleans a file name Fathom does not keep and sends the original;
/// the original is sealed in the upload's history, and one that is not readable text,
/// or is the name kept, is refused before anything is declared.
#[tokio::test]
async fn a_cleaned_file_name_keeps_the_original_in_the_sealed_history() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let org = estate.organisation;
    let declare = format!("/organisations/{org}/scopes/{scope}/firmware");

    let bytes = an_image(2_048);
    let with_original = |kept: &str, original: &[u8]| {
        let mut body = declaration(kept, bytes.len() as u64, &sha256_of(&bytes));
        for field in [&b""[..], b"", b"", original] {
            lp(&mut body, field);
        }
        body
    };

    for (kept, original, why) in [
        ("a_b.bin", &b"a\nb.bin"[..], "a control character"),
        ("a.bin", b"a.bin", "the name kept"),
    ] {
        let (status, _) = call(
            addr,
            &estate.steward,
            "POST",
            &declare,
            &with_original(kept, original),
        )
        .await;
        assert_eq!(status, "400", "an original that is {why} is refused");
    }

    let (status, body) = call(
        addr,
        &estate.steward,
        "POST",
        &declare,
        &with_original("junos_install_1_.tgz", "junos install (1).tgz".as_bytes()),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    let image = json_str(&body, "image_id");
    let token = json_str(&body, "upload_token");
    let (status, body) = raw_request(
        addr,
        "POST",
        &format!("/firmware/uploads/{image}"),
        &[(HEADER_UPLOAD_TOKEN, token)],
        &bytes,
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));

    let (status, body) = call(
        addr,
        &estate.steward,
        "GET",
        &format!("/organisations/{org}/firmware/activity"),
        b"",
    )
    .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, "200", "{text}");
    assert!(
        text.contains("\"filename\":\"junos_install_1_.tgz\"")
            && text.contains("\"renamed_from\":\"junos install (1).tgz\""),
        "the sealed upload names both: {text}"
    );
}

// ---------------------------------------------------------------------------
// Firmware windows (migration 0307)
// ---------------------------------------------------------------------------

/// **A URL needs an open window, closing the window spends it, and a window ends by itself.**
/// Each claim is checked from the device's side (the fetch) or the sealed chain, not from the
/// answer to the call that made it so.
#[tokio::test]
async fn a_fetch_url_needs_an_open_window_and_closing_it_voids_the_unused_urls() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let image = stage(
        addr,
        &estate.steward,
        estate.organisation,
        scope,
        "junos-install-ex-x86-64-21.4R3-S5.5.tgz",
        &an_image(20_000),
    )
    .await;
    let issue_path = format!(
        "/organisations/{}/firmware/{image}/fetch-urls",
        estate.organisation
    );

    // No window named, or one that does not exist: refused, nothing issued.
    for body in [
        &b""[..],
        b"{\"warnings_passed\":[]}\n",
        b"{\"window\":\"01P00000000000000000000000\"}\n",
    ] {
        let (status, _) = call(addr, &estate.steward, "POST", &issue_path, body).await;
        assert_eq!(status, "409", "{}", String::from_utf8_lossy(body));
    }

    // Open, then issue two URLs inside it.
    let plan = "01P00000000000000000000099";
    let open = |hours: &'static str| {
        let steward = &estate.steward;
        let path = format!("/organisations/{}/firmware/windows", estate.organisation);
        let body =
            format!("{{\"design\":\"{plan}\",{hours}\"plan\":\"maintenance-plan:{plan}\"}}\n");
        async move { call(addr, steward, "POST", &path, body.as_bytes()).await }
    };
    let (status, opened) = open("").await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&opened));
    let window = json_str(&opened, "window");
    let status_path = format!(
        "/organisations/{}/firmware/windows/{plan}/maintenance-plan:{plan}",
        estate.organisation
    );
    let (_, state) = call(addr, &estate.steward, "GET", &status_path, b"").await;
    assert!(String::from_utf8_lossy(&state).contains("\"open\":true"));

    let body = format!("{{\"allowed_sources\":[\"127.0.0.1\"],\"window\":\"{window}\"}}\n");
    let (status, first) = call(addr, &estate.steward, "POST", &issue_path, body.as_bytes()).await;
    assert_eq!(status, "200");
    let (_, second) = call(addr, &estate.steward, "POST", &issue_path, body.as_bytes()).await;
    let first = json_str(&first, "fetch_url");
    let second = json_str(&second, "fetch_url");
    let first = first.strip_prefix("https://fathom.test.invalid").unwrap();
    let second = second.strip_prefix("https://fathom.test.invalid").unwrap();

    // One is used inside the window.
    let (status, _) = raw_request(addr, "GET", first, &[], b"").await;
    assert_eq!(status, "200");

    // Done: the unused one is spent.
    let close = format!(
        "/organisations/{}/firmware/windows/close",
        estate.organisation
    );
    let close_body = format!("{{\"design\":\"{plan}\",\"plan\":\"maintenance-plan:{plan}\"}}\n");
    let (status, closed) = call(addr, &estate.steward, "POST", &close, close_body.as_bytes()).await;
    assert_eq!(status, "200");
    let closed = String::from_utf8_lossy(&closed).into_owned();
    assert!(
        closed.contains("\"closed\":true") && closed.contains("\"urls_voided\":1"),
        "{closed}"
    );
    let (status, _) = raw_request(addr, "GET", second, &[], b"").await;
    assert_eq!(status, "401", "a URL from a closed window is spent");
    let (status, _) = call(addr, &estate.steward, "POST", &issue_path, body.as_bytes()).await;
    assert_eq!(status, "409", "a closed window issues nothing");
    let (_, again) = call(addr, &estate.steward, "POST", &close, close_body.as_bytes()).await;
    assert!(String::from_utf8_lossy(&again).contains("\"closed\":false"));

    // A window that lapses on its own issues nothing, and reads as not open.
    let (_, opened) = open("").await;
    let window = json_str(&opened, "window");
    let su = support::superuser_client_on_test_database().await;
    su.execute(
        "UPDATE firmware_windows SET opened_at = now() - interval '2 hours', \
                expires_at = now() - interval '1 hour' WHERE id = $1",
        &[&window],
    )
    .await
    .expect("lapse the window");
    let body = format!("{{\"allowed_sources\":[\"127.0.0.1\"],\"window\":\"{window}\"}}\n");
    let (status, _) = call(addr, &estate.steward, "POST", &issue_path, body.as_bytes()).await;
    assert_eq!(status, "409", "a lapsed window issues nothing");
    let (_, state) = call(addr, &estate.steward, "GET", &status_path, b"").await;
    assert!(String::from_utf8_lossy(&state).contains("\"open\":false"));

    // Opening again replaces the lapsed one, and the chain has the whole story.
    let (status, _) = open("").await;
    assert_eq!(status, "200");
    let rows = su
        .query(
            "SELECT entry_type FROM chain_entries \
             WHERE chain_kind = 'org' AND organisation_id = $1 \
               AND entry_type LIKE 'firmware_window%' ORDER BY seq",
            &[&estate.organisation.to_string()],
        )
        .await
        .expect("read the chain");
    let types: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    assert_eq!(
        types,
        [
            "firmware_window_opened",
            "firmware_window_closed",
            "firmware_window_opened",
            "firmware_window_closed",
            "firmware_window_opened"
        ]
    );
}

/// **Opening a window is for a firmware holder, and only a Steward may make it longer than a day.**
#[tokio::test]
async fn a_window_is_opened_by_a_firmware_holder_and_a_long_one_only_by_a_steward() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let holder = a_member_with(&pool, &ring, &estate, "holder", Some(Capability::Firmware)).await;
    let reader = a_member_with(&pool, &ring, &estate, "reader", Some(Capability::Read)).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let path = format!("/organisations/{}/firmware/windows", estate.organisation);
    let plan = "01P00000000000000000000098";
    let body = |extra: &str| {
        format!("{{\"design\":\"{plan}\",{extra}\"plan\":\"maintenance-plan:{plan}\"}}\n")
    };

    let (status, _) = call(addr, &reader, "POST", &path, body("").as_bytes()).await;
    assert_eq!(status, "403", "a reader cannot open a window");
    let (status, _) = call(
        addr,
        &holder,
        "POST",
        &path,
        body("\"hours\":48,").as_bytes(),
    )
    .await;
    assert_eq!(
        status, "403",
        "a firmware holder cannot ask for longer than a day"
    );
    for bad in ["\"hours\":0,", "\"hours\":169,", "\"hours\":\"3\","] {
        let (status, _) = call(addr, &estate.steward, "POST", &path, body(bad).as_bytes()).await;
        assert_eq!(status, "400", "{bad}");
    }
    let (status, _) = call(
        addr,
        &holder,
        "POST",
        &path,
        body("\"hours\":24,").as_bytes(),
    )
    .await;
    assert_eq!(status, "200");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &path,
        body("\"hours\":72,").as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "a Steward may ask for longer");
}

/// **A design's open windows can be listed, and a closed or foreign one is not in the list.**
#[tokio::test]
async fn a_designs_open_windows_are_listed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let design = "01P00000000000000000000097";
    let path = format!("/organisations/{}/firmware/windows", estate.organisation);
    let open = |plan: &'static str| {
        let steward = &estate.steward;
        let path = path.clone();
        async move {
            let body = format!("{{\"design\":\"{design}\",\"plan\":\"{plan}\"}}\n");
            call(addr, steward, "POST", &path, body.as_bytes()).await
        }
    };
    open("maintenance-plan:A").await;
    open("maintenance-plan:B").await;
    let close = format!("{path}/close");
    let body = format!("{{\"design\":\"{design}\",\"plan\":\"maintenance-plan:A\"}}\n");
    call(addr, &estate.steward, "POST", &close, body.as_bytes()).await;
    let (status, listed) = call(
        addr,
        &estate.steward,
        "GET",
        &format!("{path}/{design}"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&listed).into_owned();
    assert!(
        text.contains("maintenance-plan:B") && !text.contains("maintenance-plan:A"),
        "{text}"
    );
}

// ---- the director's security check of #532 ----

/// A member holding `capability` on one folder only.
async fn scoped_member(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    scope: ScopeId,
    capability: Capability,
) -> Person {
    let person = a_member_with(pool, ring, estate, name, None).await;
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

fn fetch_path_of(body: &[u8]) -> String {
    json_str(body, "fetch_url")
        .strip_prefix("https://fathom.test.invalid")
        .expect("the test base address")
        .to_string()
}

#[tokio::test]
async fn a_firmware_holder_of_one_folder_cannot_close_open_see_or_borrow_another_folders_window() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let a = a_scope(&pool, &estate).await;
    let b = a_scope(&pool, &estate).await;
    let design_a = fathom_server::designs::create_design(&pool, org, estate.steward.account, a)
        .await
        .expect("design a")
        .to_string();
    let design_b = fathom_server::designs::create_design(&pool, org, estate.steward.account, b)
        .await
        .expect("design b")
        .to_string();
    let holder_a = scoped_member(&pool, &ring, &estate, "holdera", a, Capability::Firmware).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let bytes = an_image(20_000);
    let image_a = stage(addr, &estate.steward, org, a, "a.tgz", &bytes).await;
    let image_b = stage(addr, &estate.steward, org, b, "b.tgz", &bytes).await;
    let windows = format!("/organisations/{org}/firmware/windows");
    let plan = "maintenance-plan:01P00000000000000000000532";
    let body = |design: &str| format!("{{\"design\":\"{design}\",\"plan\":\"{plan}\"}}\n");

    // The steward starts B's maintenance and takes a link.
    let (_, opened) = call(
        addr,
        &estate.steward,
        "POST",
        &windows,
        body(&design_b).as_bytes(),
    )
    .await;
    let window_b = json_str(&opened, "window");
    let issue = |image: &String| format!("/organisations/{org}/firmware/{image}/fetch-urls");
    let window_body =
        format!("{{\"allowed_sources\":[\"127.0.0.1\"],\"window\":\"{window_b}\"}}\n");
    let (status, link) = call(
        addr,
        &estate.steward,
        "POST",
        &issue(&image_b),
        window_body.as_bytes(),
    )
    .await;
    assert_eq!(status, "200");
    let url_b = fetch_path_of(&link);

    // Naming B honestly is refused. Naming their own design with B's plan id reaches nothing of B.
    for (verb, path) in [
        ("POST", format!("{windows}/close")),
        ("POST", windows.clone()),
    ] {
        let (status, _) = call(addr, &holder_a, verb, &path, body(&design_b).as_bytes()).await;
        assert_eq!(status, "403", "{verb} {path} naming B");
    }
    let (status, closed) = call(
        addr,
        &holder_a,
        "POST",
        &format!("{windows}/close"),
        body(&design_a).as_bytes(),
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        String::from_utf8_lossy(&closed).contains("\"closed\":false"),
        "closing through design A found nothing of B's: {}",
        String::from_utf8_lossy(&closed)
    );
    let (status, state) = call(
        addr,
        &holder_a,
        "GET",
        &format!("{windows}/{design_a}/{plan}"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        String::from_utf8_lossy(&state).contains("\"open\":false"),
        "status through design A does not reveal B's window"
    );
    // Opening in A does not replace B's window.
    let (status, own) = call(
        addr,
        &holder_a,
        "POST",
        &windows,
        body(&design_a).as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "a window of their own folder, same plan id");
    let window_a = json_str(&own, "window");
    let su = support::superuser_client_on_test_database().await;
    let row = su
        .query_one(
            "SELECT closed_at IS NULL FROM firmware_windows WHERE id = $1",
            &[&window_b],
        )
        .await
        .expect("row");
    assert!(row.get::<_, bool>(0), "B's window is still open");

    // The holder of A can get a link for A's image inside A's own window. Without this the
    // refusals below would prove nothing: the folder check once refused them every link (audit of
    // #532, finding 3).
    let own_body = format!("{{\"allowed_sources\":[\"127.0.0.1\"],\"window\":\"{window_a}\"}}\n");
    let (status, mine) = call(
        addr,
        &holder_a,
        "POST",
        &issue(&image_a),
        own_body.as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&mine));
    // And they cannot issue a link for B's image, even in their own window.
    let (status, _) = call(
        addr,
        &holder_a,
        "POST",
        &issue(&image_b),
        own_body.as_bytes(),
    )
    .await;
    assert_eq!(status, "403", "another folder's image");

    // And an A-only holder cannot issue inside B's window.
    let (status, _) = call(
        addr,
        &holder_a,
        "POST",
        &issue(&image_a),
        window_body.as_bytes(),
    )
    .await;
    assert_eq!(
        status, "403",
        "a window of another folder cannot be borrowed"
    );

    // B's link still works.
    let (status, got) = raw_request(addr, "GET", &url_b, &[], b"").await;
    assert_eq!(status, "200");
    assert_eq!(got, bytes);
}

#[tokio::test]
async fn issuing_a_url_while_done_is_pressed_never_leaves_a_live_url_on_a_closed_window() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let bytes = an_image(20_000);
    let image = stage(addr, &estate.steward, org, scope, "a.tgz", &bytes).await;
    let windows = format!("/organisations/{org}/firmware/windows");
    let issue = format!("/organisations/{org}/firmware/{image}/fetch-urls");
    let su = support::superuser_client_on_test_database().await;

    for round in 0..8 {
        let plan = format!("01P{:011}{:012}", now_ms() % 100_000_000_000, round);
        let design = plan.clone();
        let open_body =
            format!("{{\"design\":\"{design}\",\"plan\":\"maintenance-plan:{plan}\"}}\n");
        let (_, opened) = call(
            addr,
            &estate.steward,
            "POST",
            &windows,
            open_body.as_bytes(),
        )
        .await;
        let window = json_str(&opened, "window");
        let issue_body =
            format!("{{\"allowed_sources\":[\"127.0.0.1\"],\"window\":\"{window}\"}}\n");
        let close = format!("{windows}/close");
        let (issued, closed) = tokio::join!(
            call(addr, &estate.steward, "POST", &issue, issue_body.as_bytes()),
            call(addr, &estate.steward, "POST", &close, open_body.as_bytes()),
        );
        assert_eq!(closed.0, "200");
        assert!(
            issued.0 == "200" || issued.0 == "409",
            "issue answered {}",
            issued.0
        );
        let live: i64 = su
            .query_one(
                "SELECT count(*) FROM firmware_fetch_tokens \
                 WHERE window_id = $1 AND voided_at IS NULL AND redeemed_at IS NULL",
                &[&window],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(live, 0, "round {round}: a live URL on a closed window");
        if issued.0 == "200" {
            let (status, _) = raw_request(addr, "GET", &fetch_path_of(&issued.1), &[], b"").await;
            assert_ne!(
                status, "200",
                "round {round}: a URL issued in a window Done closed"
            );
        }
    }
}

#[tokio::test]
async fn a_whole_internet_source_list_is_refused_and_window_entries_are_in_the_activity_list() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let bytes = an_image(20_000);
    let image = stage(addr, &estate.steward, org, scope, "a.tgz", &bytes).await;
    let window = a_window(addr, &estate.steward, org).await;
    for list in [
        "[\"0.0.0.0/0\"]",
        "[\"::/0\"]",
        "[\"10.0.0.5\",\"10.0.0.0/0\"]",
    ] {
        let (status, _) = call(
            addr,
            &estate.steward,
            "POST",
            &format!("/organisations/{org}/firmware/{image}/fetch-urls"),
            format!("{{\"allowed_sources\":{list},\"window\":\"{window}\"}}\n").as_bytes(),
        )
        .await;
        assert_eq!(status, "400", "{list}");
    }
    let (status, activity) = call(
        addr,
        &estate.steward,
        "GET",
        &format!("/organisations/{org}/firmware/activity"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        String::from_utf8_lossy(&activity).contains("firmware_window_opened"),
        "{}",
        String::from_utf8_lossy(&activity)
    );
}

#[tokio::test]
async fn concurrent_opens_and_dones_on_one_plan_neither_fail_nor_seal_twice() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let windows = format!("/organisations/{org}/firmware/windows");
    let close = format!("{windows}/close");
    let su = support::superuser_client_on_test_database().await;

    for round in 0..4 {
        let plan = format!("01P{:011}{:012}", now_ms() % 100_000_000_000, 500 + round);
        let body = format!("{{\"design\":\"{plan}\",\"plan\":\"maintenance-plan:{plan}\"}}\n");
        // Four opens at once: every one answers 200, and exactly one window is left open.
        let opens = futures_join(addr, &estate.steward, &windows, &body, 4).await;
        assert!(
            opens.iter().all(|s| s == "200"),
            "round {round}: opens answered {opens:?}"
        );
        let open: i64 = su
            .query_one(
                "SELECT count(*) FROM firmware_windows WHERE plan_id = $1 AND closed_at IS NULL",
                &[&format!("maintenance-plan:{plan}")],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(open, 1, "round {round}");
        // Four Dones at once: exactly one says it closed it, one close is sealed, none fail.
        let dones = futures_join(addr, &estate.steward, &close, &body, 4).await;
        assert!(
            dones.iter().all(|s| s == "200"),
            "round {round}: dones answered {dones:?}"
        );
        let closes: i64 = su
            .query_one(
                "SELECT count(*) FROM firmware_windows WHERE plan_id = $1 AND closed_at IS NOT NULL \
                 AND closed_seq IS NOT NULL AND closed_by IS NOT NULL",
                &[&format!("maintenance-plan:{plan}")],
            )
            .await
            .expect("count")
            .get(0);
        let still: i64 = su
            .query_one(
                "SELECT count(*) FROM firmware_windows WHERE plan_id = $1 AND closed_at IS NULL",
                &[&format!("maintenance-plan:{plan}")],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(still, 0, "round {round}");
        assert_eq!(
            closes, 4,
            "round {round}: four opens, each window closed once"
        );
        let sealed: i64 = su
            .query_one(
                "SELECT count(DISTINCT closed_seq) FROM firmware_windows WHERE plan_id = $1",
                &[&format!("maintenance-plan:{plan}")],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(sealed, 4, "round {round}: no window shares a sealed close");
    }
}

/// Four signed POSTs of one body at once; the statuses.
async fn futures_join(
    addr: SocketAddr,
    who: &Person,
    path: &str,
    body: &str,
    _n: usize,
) -> Vec<String> {
    let one = || async { call(addr, who, "POST", path, body.as_bytes()).await.0 };
    let (a, b, c, d) = tokio::join!(one(), one(), one(), one());
    vec![a, b, c, d]
}

#[tokio::test]
async fn a_firmware_holder_opening_windows_over_and_over_cannot_crowd_out_the_stewards_download_history(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let scope = a_scope(&pool, &estate).await;
    let holder = a_member_with(&pool, &ring, &estate, "opener", Some(Capability::Firmware)).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let bytes = an_image(20_000);
    let image = stage(addr, &estate.steward, org, scope, "a.tgz", &bytes).await;
    let (status, link) = issue_url(addr, &estate.steward, org, &image).await;
    assert_eq!(status, "200");
    let (status, got) = raw_request(addr, "GET", &fetch_path_of(&link), &[], b"").await;
    assert_eq!((status.as_str(), got == bytes), ("200", true));

    let windows = format!("/organisations/{org}/firmware/windows");
    let body = "{\"design\":\"01P00000000000000000000777\",\"plan\":\"maintenance-plan:X\"}\n";
    for _ in 0..101 {
        let (status, _) = call(addr, &holder, "POST", &windows, body.as_bytes()).await;
        assert_eq!(status, "200");
    }
    let (status, activity) = call(
        addr,
        &estate.steward,
        "GET",
        &format!("/organisations/{org}/firmware/activity"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&activity).into_owned();
    for kept in [
        "firmware_staged",
        "firmware_fetch_issued",
        "firmware_fetch_redeemed",
        "firmware_window_opened",
        "firmware_window_closed",
    ] {
        assert!(
            text.contains(kept),
            "{kept} is still listed after 101 opens"
        );
    }
    assert!(
        text.matches("firmware_window_").count() <= 50,
        "window entries keep to their own limit"
    );
}

#[tokio::test]
async fn a_link_needs_a_list_no_range_is_everyone_and_a_refused_fetch_is_logged_with_its_reason() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let addr = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let image = stage(
        addr,
        &estate.steward,
        org,
        scope,
        "a.tgz",
        &an_image(20_000),
    )
    .await;
    let window = a_window(addr, &estate.steward, org).await;
    let path = format!("/organisations/{org}/firmware/{image}/fetch-urls");
    let post = |extra: &str| {
        let body = format!("{{{extra}\"window\":\"{window}\"}}\n");
        let path = path.clone();
        let steward = &estate.steward;
        async move { call(addr, steward, "POST", &path, body.as_bytes()).await }
    };
    for (what, extra) in [
        ("no list", ""),
        ("an empty list", "\"allowed_sources\":[],"),
        ("0.0.0.0/0", "\"allowed_sources\":[\"0.0.0.0/0\"],"),
        (
            "two halves",
            "\"allowed_sources\":[\"0.0.0.0/1\",\"128.0.0.0/1\"],",
        ),
        ("a /15", "\"allowed_sources\":[\"10.0.0.0/15\"],"),
        ("an IPv6 /47", "\"allowed_sources\":[\"2001:db8::/47\"],"),
        ("a mapped range", "\"allowed_sources\":[\"::ffff:0:0/96\"],"),
    ] {
        let (status, _) = post(extra).await;
        assert_eq!(status, "400", "{what}");
    }
    for (what, extra) in [
        ("a /16", "\"allowed_sources\":[\"10.0.0.0/16\"],"),
        ("an IPv6 /48", "\"allowed_sources\":[\"2001:db8:1::/48\"],"),
    ] {
        let (status, _) = post(extra).await;
        assert_eq!(status, "200", "{what}");
    }

    // A fetch from another address is the same 401 as ever, and the operator's log says why.
    let (_, link) = post("\"allowed_sources\":[\"203.0.113.7\"],").await;
    let fetch = fetch_path_of(&link);
    let token_id = json_str(&link, "fetch_token_id");
    let from = [(TEST_SOURCE_HEADER, "198.51.100.9".to_string())];
    let (status, refused) = raw_request(addr, "GET", &fetch, &from, b"").await;
    assert_eq!(status, "401");
    let (_, unknown) = raw_request(
        addr,
        "GET",
        &format!("/firmware/fetch/{}", "ab".repeat(32)),
        &[],
        b"",
    )
    .await;
    assert_eq!(
        refused, unknown,
        "the caller is told nothing that tells the causes apart"
    );
    let logged = logs().text();
    let line = logged
        .lines()
        .find(|l| l.contains("firmware fetch refused") && l.contains(&token_id))
        .unwrap_or_else(|| panic!("a refusal line naming the link in:\n{logged}"));
    assert!(line.contains("198.51.100.9"), "{line}");
    assert!(line.contains("not on the link's list"), "{line}");
    assert!(
        !logged.contains(fetch.rsplit('/').next().unwrap()),
        "the token is never logged"
    );
}

// ---- the opt-in SCP/SFTP add-on, Fathom's side (migration 0311) ----

fn a_spool() -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(unique("fathom-ssh"));
    let (spool, info) = (base.join("spool"), base.join("info"));
    std::fs::create_dir_all(&spool).expect("spool");
    std::fs::create_dir_all(&info).expect("info");
    std::fs::write(
        info.join("host-key.sha256"),
        "SHA256:abcDEF0123456789abcDEF0123456789abcDEF01234\n",
    )
    .expect("fingerprint");
    (spool, info)
}

fn ssh_config(spool: &Path, info: &Path, org_max: i64) -> fathom_server::firmware::SshFetchConfig {
    fathom_server::firmware::SshFetchConfig {
        spool: spool.to_path_buf(),
        info: info.to_path_buf(),
        host: "fathom.test.invalid".to_string(),
        port: 2222,
        org_max,
    }
}

async fn ssh_app(
    pool: &Pool,
    ring: Arc<KeyRing>,
    directory: PathBuf,
    spool: &Path,
    info: &Path,
) -> axum::Router {
    ssh_app_with(
        pool,
        ring,
        directory,
        spool,
        info,
        fathom_server::firmware::ssh::DEFAULT_MAX_LIVE_GRANTS_PER_ORG,
    )
    .await
}

async fn ssh_app_with(
    pool: &Pool,
    ring: Arc<KeyRing>,
    directory: PathBuf,
    spool: &Path,
    info: &Path,
    org_max: i64,
) -> axum::Router {
    let config = ssh_config(spool, info, org_max);
    app_with(pool, ring, directory, |store| {
        store.with_ssh_fetch(Some(config))
    })
    .await
}

fn grant_path(org: OrganisationId, image: &impl std::fmt::Display) -> String {
    format!("/organisations/{org}/firmware/{image}/ssh-grants")
}

#[tokio::test]
async fn an_ssh_grant_shows_its_password_once_and_keeps_it_nowhere() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let (spool, info) = a_spool();
    let addr =
        serve(ssh_app(&pool, Arc::clone(&ring), directory.clone(), &spool, &info).await).await;
    let image = stage(
        addr,
        &estate.steward,
        org,
        scope,
        "junos-23.4R2.tgz",
        &an_image(20_000),
    )
    .await;
    let window = a_window(addr, &estate.steward, org).await;

    let body =
        format!("{{\"allowed_sources\":[\"10.0.0.5\",\"10.1.0.0/24\"],\"window\":\"{window}\"}}\n");
    let (status, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&answer));
    let password = json_str(&answer, "password");
    let grant = json_str(&answer, "grant");
    let (sftp, scp) = (
        json_str(&answer, "sftp_user"),
        json_str(&answer, "scp_user"),
    );
    assert_eq!(password.len(), 20);
    assert_ne!(sftp, scp);
    assert_eq!(
        json_str(&answer, "sftp_url"),
        format!("sftp://{sftp}@fathom.test.invalid:2222/junos-23.4R2.tgz")
    );
    assert_eq!(
        json_str(&answer, "scp_url"),
        format!("scp://{scp}@fathom.test.invalid:2222/junos-23.4R2.tgz")
    );
    assert!(json_str(&answer, "host_key_sha256").starts_with("SHA256:"));

    // The spool file: eight lines, the hash and not the password, readable by its owner only.
    let file = spool.join(format!("{grant}.grant"));
    let text = std::fs::read_to_string(&file).expect("spool file");
    assert_eq!(text.lines().count(), 10, "{text}");
    assert!(text.contains("size=20000\n"), "{text}");
    assert!(
        !text.contains(&password),
        "the password is not in the spool file"
    );
    let hash = text
        .lines()
        .find_map(|l| l.strip_prefix("hash="))
        .expect("hash line");
    let salt = hash.split('$').nth(2).expect("salt");
    assert_eq!(
        hash,
        fathom_server::firmware::sha512_crypt(password.as_bytes(), salt)
    );
    assert!(text.contains("sources=10.0.0.5/32,10.1.0.0/24\n"), "{text}");
    assert!(text.contains(&format!("image={image}.img\n")), "{text}");
    assert!(text.contains("file=junos-23.4R2.tgz\n"), "{text}");
    // Fathom's own hash of the image, which the helper checks its copy against.
    let want_sha: String = {
        use sha2::{Digest, Sha256};
        Sha256::digest(an_image(20_000))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    assert!(text.contains(&format!("sha256={want_sha}\n")), "{text}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640,
        "the owner and its group (the sidecar's), nobody else"
    );
    assert!(
        std::fs::read_dir(&spool).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".tmp")),
        "no half-written file is left"
    );

    // No log line holds the password or its hash.
    let logged = logs().text();
    assert!(
        !logged.contains(&password) && !logged.contains(hash),
        "logs"
    );

    // No table holds either, and the sealed entry (read through the Steward's activity list) does not.
    let su = support::superuser_client_on_test_database().await;
    let tables = su
        .query("SELECT table_name FROM information_schema.tables WHERE table_schema = 'public' AND table_type = 'BASE TABLE'", &[])
        .await
        .expect("tables");
    for t in tables {
        let name: String = t.get(0);
        let found: i64 = su
            .query_one(
                &format!(
                    "SELECT count(*) FROM \"{name}\" t WHERE t::text LIKE $1 OR t::text LIKE $2"
                ),
                &[&format!("%{password}%"), &format!("%{hash}%")],
            )
            .await
            .expect("scan")
            .get(0);
        assert_eq!(found, 0, "table {name} holds the password or its hash");
    }
    let row: String = su
        .query_one(
            "SELECT t::text FROM firmware_ssh_grants t WHERE id = $1",
            &[&grant],
        )
        .await
        .expect("grant row")
        .get(0);
    assert!(row.contains(&sftp) && row.contains(&scp), "{row}");
    let (_, activity) = call(
        addr,
        &estate.steward,
        "GET",
        &format!("/organisations/{org}/firmware/activity"),
        b"",
    )
    .await;
    let activity = String::from_utf8_lossy(&activity).into_owned();
    assert!(
        activity.contains("firmware_ssh_grant_issued") && activity.contains(&grant),
        "{activity}"
    );
    assert!(
        !activity.contains(&password) && !activity.contains(hash),
        "the chain entry"
    );

    // Access answers with the host, port and the fingerprint, to a reader.
    let reader = a_member_with(&pool, &ring, &estate, "readera", Some(Capability::Read)).await;
    let (status, access) = call(
        addr,
        &reader,
        "GET",
        &format!("/organisations/{org}/firmware/ssh-access"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&access).contains("\"enabled\":true"));
    assert!(json_str(&access, "host_key_sha256").starts_with("SHA256:"));
}

#[tokio::test]
async fn an_ssh_grant_is_refused_without_sources_without_a_window_and_without_firmware_on_the_folder(
) {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let a = a_scope(&pool, &estate).await;
    let b = a_scope(&pool, &estate).await;
    let design_b = fathom_server::designs::create_design(&pool, org, estate.steward.account, b)
        .await
        .expect("design b")
        .to_string();
    let holder_a =
        scoped_member(&pool, &ring, &estate, "sshholdera", a, Capability::Firmware).await;
    let reader = a_member_with(&pool, &ring, &estate, "sshreader", Some(Capability::Read)).await;
    let directory = a_staging_directory();
    let (spool, info) = a_spool();
    let addr =
        serve(ssh_app(&pool, Arc::clone(&ring), directory.clone(), &spool, &info).await).await;
    let image_a = stage(addr, &estate.steward, org, a, "a.tgz", &an_image(20_000)).await;
    let window = a_window(addr, &estate.steward, org).await;
    let path = grant_path(org, &image_a);
    let spooled = || std::fs::read_dir(&spool).unwrap().count();

    for (what, body) in [
        ("no sources", format!("{{\"window\":\"{window}\"}}\n")),
        (
            "an empty list",
            format!("{{\"allowed_sources\":[],\"window\":\"{window}\"}}\n"),
        ),
        (
            "everything",
            format!("{{\"allowed_sources\":[\"0.0.0.0/0\"],\"window\":\"{window}\"}}\n"),
        ),
        (
            "everything in v6",
            format!("{{\"allowed_sources\":[\"::/0\"],\"window\":\"{window}\"}}\n"),
        ),
        (
            "a dead mapped range",
            format!("{{\"allowed_sources\":[\"::ffff:0:0/96\"],\"window\":\"{window}\"}}\n"),
        ),
        (
            "a name",
            format!("{{\"allowed_sources\":[\"example.com\"],\"window\":\"{window}\"}}\n"),
        ),
        (
            "a newline",
            format!("{{\"allowed_sources\":[\"10.0.0.5\\nMatch all\"],\"window\":\"{window}\"}}\n"),
        ),
    ] {
        let (status, _) = call(addr, &estate.steward, "POST", &path, body.as_bytes()).await;
        assert_eq!(status, "400", "{what}");
    }
    let ok = format!("{{\"allowed_sources\":[\"10.0.0.5\"],\"window\":\"{window}\"}}\n");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &path,
        "{\"allowed_sources\":[\"10.0.0.5\"]}\n".as_bytes(),
    )
    .await;
    assert_eq!(status, "409", "no window named");
    let (status, _) = call(addr, &reader, "POST", &path, ok.as_bytes()).await;
    assert_eq!(status, "403", "a reader");
    // An A-only holder cannot use a window of B's maintenance.
    let (_, opened) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/firmware/windows"),
        format!("{{\"design\":\"{design_b}\",\"plan\":\"maintenance-plan:P\"}}\n").as_bytes(),
    )
    .await;
    let window_b = json_str(&opened, "window");
    let borrowed = format!("{{\"allowed_sources\":[\"10.0.0.5\"],\"window\":\"{window_b}\"}}\n");
    let (status, _) = call(addr, &holder_a, "POST", &path, borrowed.as_bytes()).await;
    assert_eq!(status, "403", "another folder's window");
    assert_eq!(spooled(), 0, "nothing was spooled by any refusal");

    // The add-on off: the route answers 404 and writes nothing.
    let plain = serve(app(&pool, Arc::clone(&ring), directory.clone()).await).await;
    let (status, _) = call(plain, &estate.steward, "POST", &path, ok.as_bytes()).await;
    assert_eq!(status, "404");
    let (status, access) = call(
        plain,
        &estate.steward,
        "GET",
        &format!("/organisations/{org}/firmware/ssh-access"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&access).contains("\"enabled\":false"));
}

#[tokio::test]
async fn closing_the_window_takes_its_ssh_grants_away_and_a_window_holds_only_so_many() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let scope = a_scope(&pool, &estate).await;
    let directory = a_staging_directory();
    let (spool, info) = a_spool();
    let addr =
        serve(ssh_app(&pool, Arc::clone(&ring), directory.clone(), &spool, &info).await).await;
    let image = stage(
        addr,
        &estate.steward,
        org,
        scope,
        "a.tgz",
        &an_image(20_000),
    )
    .await;
    let plan = "01P00000000000000000000311";
    let windows = format!("/organisations/{org}/firmware/windows");
    let open = format!("{{\"design\":\"{plan}\",\"plan\":\"maintenance-plan:{plan}\"}}\n");
    let (_, opened) = call(addr, &estate.steward, "POST", &windows, open.as_bytes()).await;
    let window = json_str(&opened, "window");
    let body = format!("{{\"allowed_sources\":[\"10.0.0.5\"],\"window\":\"{window}\"}}\n");
    let mut grants = Vec::new();
    for _ in 0..10 {
        let (status, answer) = call(
            addr,
            &estate.steward,
            "POST",
            &grant_path(org, &image),
            body.as_bytes(),
        )
        .await;
        assert_eq!(status, "200");
        grants.push(json_str(&answer, "grant"));
    }
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "409", "the eleventh");
    assert!(grants
        .iter()
        .all(|g| spool.join(format!("{g}.grant")).exists()));

    // Done: every spool file goes and every row says it ended.
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{windows}/close"),
        open.as_bytes(),
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        grants
            .iter()
            .all(|g| !spool.join(format!("{g}.grant")).exists()),
        "spool files removed"
    );
    let su = support::superuser_client_on_test_database().await;
    let live: i64 = su
        .query_one(
            "SELECT count(*) FROM firmware_ssh_grants WHERE window_id = $1 AND ended_at IS NULL",
            &[&window],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(live, 0);
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "409", "a closed window grants nothing");
}

// ---- the add-on's review of 2026-12-22: ending a grant has to end access ----

async fn an_open_grant_setup(
    pool: &Pool,
    ring: &Arc<KeyRing>,
) -> (SocketAddr, Estate, String, String, PathBuf, String) {
    an_open_grant_setup_with(
        pool,
        ring,
        fathom_server::firmware::ssh::DEFAULT_MAX_LIVE_GRANTS_PER_ORG,
    )
    .await
}

async fn an_open_grant_setup_with(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    org_max: i64,
) -> (SocketAddr, Estate, String, String, PathBuf, String) {
    let estate = bootstrap(pool, ring).await;
    let org = estate.organisation;
    let scope = a_scope(pool, &estate).await;
    let directory = a_staging_directory();
    let (spool, info) = a_spool();
    let addr = serve(
        ssh_app_with(
            pool,
            Arc::clone(ring),
            directory.clone(),
            &spool,
            &info,
            org_max,
        )
        .await,
    )
    .await;
    let image = stage(
        addr,
        &estate.steward,
        org,
        scope,
        "a.tgz",
        &an_image(20_000),
    )
    .await;
    let window = a_window(addr, &estate.steward, org).await;
    let body = format!("{{\"allowed_sources\":[\"10.0.0.5\"],\"window\":\"{window}\"}}\n");
    (addr, estate, image, window, spool, body)
}

#[tokio::test]
async fn retiring_an_image_ends_every_grant_for_it_and_no_new_one_can_be_made() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, _window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let mut grants = Vec::new();
    for _ in 0..2 {
        let (status, answer) = call(
            addr,
            &estate.steward,
            "POST",
            &grant_path(org, &image),
            body.as_bytes(),
        )
        .await;
        assert_eq!(status, "200");
        grants.push(json_str(&answer, "grant"));
    }
    assert!(grants
        .iter()
        .all(|g| spool.join(format!("{g}.grant")).exists()));

    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/firmware/{image}/retire"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(
        grants.iter().all(|g| !spool.join(format!("{g}.grant")).exists()),
        "retiring the image took its grants' spool files away, so the sidecar closes their accounts"
    );
    let su = support::superuser_client_on_test_database().await;
    let live: i64 = su
        .query_one(
            "SELECT count(*) FROM firmware_ssh_grants WHERE image_id = $1 AND ended_at IS NULL",
            &[&image],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(live, 0, "and the rows say they ended");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "409", "a retired image is granted to nobody");
}

#[tokio::test]
async fn the_cap_holds_under_a_crowd_counts_only_live_grants_and_a_steward_can_end_one() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let path = grant_path(org, &image);

    // Twenty-four at once against a cap of ten: exactly ten are made, on disk and in the table.
    let who = &estate.steward;
    let one = || async { call(addr, who, "POST", &path, body.as_bytes()).await };
    let four = || async { tokio::join!(one(), one(), one(), one()) };
    let (a, b, c, d, e, f) = tokio::join!(four(), four(), four(), four(), four(), four());
    let mut made = Vec::new();
    let mut refused = 0;
    for group in [a, b, c, d, e, f] {
        for (status, answer) in [group.0, group.1, group.2, group.3] {
            match status.as_str() {
                "200" => made.push(json_str(&answer, "grant")),
                "409" => refused += 1,
                other => panic!("unexpected {other}: {}", String::from_utf8_lossy(&answer)),
            }
        }
    }
    assert_eq!(
        (made.len(), refused),
        (10, 14),
        "a crowd makes exactly the cap"
    );
    let on_disk = std::fs::read_dir(&spool)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".grant")
        })
        .count();
    assert_eq!(on_disk, 10);

    // One past its own time is over: it no longer counts, so another can be made.
    let su = support::superuser_client_on_test_database().await;
    su.execute(
        "UPDATE firmware_ssh_grants SET issued_at = now() - interval '2 hours', \
         expires_at = now() - interval '1 hour' WHERE id = $1",
        &[&made[0]],
    )
    .await
    .expect("age one");
    let (status, answer) = call(addr, who, "POST", &path, body.as_bytes()).await;
    assert_eq!(
        status,
        "200",
        "an expired grant does not hold a place: {}",
        String::from_utf8_lossy(&answer)
    );
    let (status, _) = call(addr, who, "POST", &path, body.as_bytes()).await;
    assert_eq!(status, "409", "but the cap is still the cap");

    // A Steward sees the live ones and ends one; the file goes, the act is sealed, the place is free.
    let (status, listed) = call(
        addr,
        who,
        "GET",
        &format!("/organisations/{org}/firmware/ssh-grants/{window}"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let text = String::from_utf8_lossy(&listed).to_string();
    assert!(
        text.contains(&made[1]) && !text.contains(&made[0]),
        "{text}"
    );
    assert!(
        !text.contains("password") && !text.contains("$6$"),
        "never a secret: {text}"
    );
    let (status, ended) = call(
        addr,
        who,
        "POST",
        &format!("/organisations/{org}/firmware/ssh-grants/{}/end", made[1]),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&ended).contains("\"ended\":true"));
    assert!(!spool.join(format!("{}.grant", made[1])).exists());
    let (status, again) = call(
        addr,
        who,
        "POST",
        &format!("/organisations/{org}/firmware/ssh-grants/{}/end", made[1]),
        b"",
    )
    .await;
    assert_eq!(
        (
            status.as_str(),
            String::from_utf8_lossy(&again).contains("\"ended\":false")
        ),
        ("200", true),
        "ending twice is not an error and seals nothing"
    );
    let (status, _) = call(addr, who, "POST", &path, body.as_bytes()).await;
    assert_eq!(status, "200", "a place was freed");
    let (_, activity) = call(
        addr,
        who,
        "GET",
        &format!("/organisations/{org}/firmware/activity"),
        b"",
    )
    .await;
    let activity = String::from_utf8_lossy(&activity).to_string();
    assert_eq!(
        activity.matches("firmware_ssh_grant_ended").count(),
        1,
        "one act, one entry"
    );
}

#[tokio::test]
async fn only_a_steward_lists_or_ends_grants() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let holder = a_member_with(
        &pool,
        &ring,
        &estate,
        "fwholder",
        Some(Capability::Firmware),
    )
    .await;
    let (_, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let grant = json_str(&answer, "grant");
    let (status, _) = call(
        addr,
        &holder,
        "GET",
        &format!("/organisations/{org}/firmware/ssh-grants/{window}"),
        b"",
    )
    .await;
    assert_eq!(status, "403", "listing names accounts and addresses");
    let (status, _) = call(
        addr,
        &holder,
        "POST",
        &format!("/organisations/{org}/firmware/ssh-grants/{grant}/end"),
        b"",
    )
    .await;
    assert_eq!(status, "403");
    assert!(
        spool.join(format!("{grant}.grant")).exists(),
        "and nothing was ended"
    );
}

#[tokio::test]
async fn an_image_the_recheck_found_changed_gets_no_ssh_grant() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, _window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let su = support::superuser_client_on_test_database().await;
    su.execute(
        "UPDATE firmware_images SET changed_at = now() WHERE id = $1",
        &[&image],
    )
    .await
    .expect("mark it changed");
    let (status, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "409", "{}", String::from_utf8_lossy(&answer));
    assert_eq!(
        std::fs::read_dir(&spool).unwrap().count(),
        0,
        "no grant file was written"
    );
}

#[tokio::test]
async fn a_failed_spool_removal_leaves_the_grant_live_and_listed_so_end_can_be_pressed_again() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let (_, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let grant = json_str(&answer, "grant");
    // A file that cannot be taken away: a non-empty directory where its `.ending` name has to go.
    let stuck = spool.join(format!("{grant}.ending"));
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("stuck"), b"x").unwrap();
    let end = format!("/organisations/{org}/firmware/ssh-grants/{grant}/end");
    let list = format!("/organisations/{org}/firmware/ssh-grants/{window}");
    let (status, _) = call(addr, &estate.steward, "POST", &end, b"").await;
    assert_eq!(
        status, "500",
        "an end that could not take the file away says so"
    );
    let (_, listed) = call(addr, &estate.steward, "GET", &list, b"").await;
    assert!(
        String::from_utf8_lossy(&listed).contains(&grant),
        "and the grant is still listed, because it is still live"
    );
    assert!(
        spool.join(format!("{grant}.grant")).exists(),
        "and the grant's file is exactly where it was"
    );
    // The obstacle is cleared away by hand; End now works the second time.
    std::fs::remove_dir_all(&stuck).unwrap();
    let (status, ended) = call(addr, &estate.steward, "POST", &end, b"").await;
    assert_eq!(status, "200");
    assert!(String::from_utf8_lossy(&ended).contains("\"ended\":true"));
    let (_, listed) = call(addr, &estate.steward, "GET", &list, b"").await;
    assert!(!String::from_utf8_lossy(&listed).contains(&grant));
}

#[tokio::test]
async fn done_replace_and_retire_are_never_held_up_by_a_stuck_spool_file_and_the_grant_is_retried()
{
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let (_, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let grant = json_str(&answer, "grant");
    let (_, other) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let fine = json_str(&other, "grant");
    // One grant's file cannot be taken away: a non-empty directory sits where its `.ending` name must go.
    let stuck = spool.join(format!("{grant}.ending"));
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("stuck"), b"x").unwrap();
    let su = support::superuser_client_on_test_database().await;
    let plan: String = su
        .query_one(
            "SELECT design_id FROM firmware_windows WHERE id = $1",
            &[&window],
        )
        .await
        .expect("the window")
        .get(0);
    let windows = format!("/organisations/{org}/firmware/windows");
    let close = format!("{{\"design\":\"{plan}\",\"plan\":\"maintenance-plan:{plan}\"}}\n");
    let (status, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("{windows}/close"),
        close.as_bytes(),
    )
    .await;
    assert_eq!(
        status, "200",
        "Done is not held up by a file that will not go"
    );
    let answer = String::from_utf8_lossy(&answer).to_string();
    assert!(answer.contains("\"closed\":true"), "{answer}");
    assert!(answer.contains("\"ssh_still_ending\":1"), "{answer}");
    assert!(
        !spool.join(format!("{fine}.grant")).exists(),
        "the other grant's file went"
    );
    assert!(
        !spool.join(format!("{fine}.ending")).exists(),
        "and its .ending was unlinked after the commit"
    );
    let live = |id: String| {
        let su = &su;
        async move {
            su.query_one(
                "SELECT count(*) FROM firmware_ssh_grants WHERE id = $1 AND ended_at IS NULL",
                &[&id],
            )
            .await
            .expect("count")
            .get::<_, i64>(0)
        }
    };
    assert_eq!(
        live(grant.clone()).await,
        1,
        "the stuck grant is still live"
    );
    assert_eq!(live(fine.clone()).await, 0, "the other is over");
    assert!(
        spool.join(format!("{grant}.grant")).exists(),
        "and its file is intact: nothing half-done"
    );
    let list = format!("/organisations/{org}/firmware/ssh-grants/{window}");
    let (_, listed) = call(addr, &estate.steward, "GET", &list, b"").await;
    let listed = String::from_utf8_lossy(&listed).to_string();
    assert!(
        listed.contains(&grant) && listed.contains("\"ending\":true"),
        "shown as still ending: {listed}"
    );
    assert!(!listed.contains(&fine), "{listed}");
    // The obstacle goes; reading the list retries the grant and it is over.
    std::fs::remove_dir_all(&stuck).unwrap();
    let (_, listed) = call(addr, &estate.steward, "GET", &list, b"").await;
    assert!(
        !String::from_utf8_lossy(&listed).contains(&grant),
        "retried and ended"
    );
    assert_eq!(live(grant.clone()).await, 0);
    assert!(
        !spool.join(format!("{grant}.grant")).exists()
            && !spool.join(format!("{grant}.ending")).exists()
    );
}

#[tokio::test]
async fn a_retire_and_a_replacement_are_not_held_up_by_a_stuck_file_either() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let (_, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let grant = json_str(&answer, "grant");
    let stuck = spool.join(format!("{grant}.ending"));
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("stuck"), b"x").unwrap();
    let su = support::superuser_client_on_test_database().await;
    let plan: String = su
        .query_one(
            "SELECT design_id FROM firmware_windows WHERE id = $1",
            &[&window],
        )
        .await
        .expect("the window")
        .get(0);
    let open = format!("{{\"design\":\"{plan}\",\"plan\":\"maintenance-plan:{plan}\"}}\n");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/firmware/windows"),
        open.as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "a replacement goes ahead");
    let still: i64 = su
        .query_one(
            "SELECT count(*) FROM firmware_ssh_grants WHERE id = $1 AND ended_at IS NULL",
            &[&grant],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(still, 1, "and the stuck grant stays live");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/firmware/{image}/retire"),
        b"",
    )
    .await;
    assert_eq!(status, "200", "a retire goes ahead too");
    assert!(spool.join(format!("{grant}.grant")).exists());
}

#[tokio::test]
async fn the_server_takes_no_more_than_sixty_four_live_grants_and_says_so() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, _window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    // Sixty-four grants already held for other windows and organisations: their files are in the spool.
    for i in 0..64 {
        std::fs::write(
            spool.join(format!("01ARZ3NDEKTSV4RRFFQ69G{i:04}.grant")),
            b"x",
        )
        .unwrap();
    }
    let (status, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "409", "{}", String::from_utf8_lossy(&answer));
    assert!(String::from_utf8_lossy(&answer).contains("limit of 64 live grants"));
    std::fs::remove_file(spool.join("01ARZ3NDEKTSV4RRFFQ69G0000.grant")).unwrap();
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "one place freed, one grant made");
}

#[tokio::test]
async fn a_grant_the_helper_could_not_make_is_listed_as_failed_not_live() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let (_, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let grant = json_str(&answer, "grant");
    let info = spool.parent().unwrap().join("info");
    let list = format!("/organisations/{org}/firmware/ssh-grants/{window}");
    let (_, listed) = call(addr, &estate.steward, "GET", &list, b"").await;
    assert!(!String::from_utf8_lossy(&listed).contains("failed"));
    std::fs::write(
        info.join(format!("grant-{grant}.status")),
        "failed: image could not be copied\n",
    )
    .unwrap();
    let (_, listed) = call(addr, &estate.steward, "GET", &list, b"").await;
    assert!(
        String::from_utf8_lossy(&listed).contains("\"failed\":\"image could not be copied\""),
        "{}",
        String::from_utf8_lossy(&listed)
    );
}

// ---- Round 6 (review of round 5, 2026-12-22) ----

#[tokio::test]
async fn expired_spool_files_never_count_toward_the_limit_and_are_swept_away() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, _window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    // Sixty-four grants whose own time has passed (their `expires` line says so) and that nobody ever ended.
    for i in 0..64 {
        std::fs::write(
            spool.join(format!("01ARZ3NDEKTSV4RRFFQ69G{i:04}.grant")),
            b"grant=x\nexpires=1\n",
        )
        .unwrap();
    }
    let (status, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(
        status,
        "200",
        "an expired file takes nobody's place: {}",
        String::from_utf8_lossy(&answer)
    );
    let left = std::fs::read_dir(&spool)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".grant"))
        .count();
    assert_eq!(
        left, 1,
        "and the expired files were swept away, leaving only the new grant"
    );
}

#[tokio::test]
async fn one_organisation_cannot_use_up_the_servers_room_and_ending_one_frees_a_place() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, _window, _spool, body) =
        an_open_grant_setup_with(&pool, &ring, 2).await;
    let org = estate.organisation;
    let mut made = Vec::new();
    for _ in 0..2 {
        let (status, answer) = call(
            addr,
            &estate.steward,
            "POST",
            &grant_path(org, &image),
            body.as_bytes(),
        )
        .await;
        assert_eq!(status, "200");
        made.push(json_str(&answer, "grant"));
    }
    let (status, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "409", "{}", String::from_utf8_lossy(&answer));
    assert!(
        String::from_utf8_lossy(&answer).contains("organisation already holds its limit of 2"),
        "{}",
        String::from_utf8_lossy(&answer)
    );
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/firmware/ssh-grants/{}/end", made[0]),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    assert_eq!(status, "200", "an ended grant no longer counts");
}

#[tokio::test]
async fn the_sweep_decides_every_spool_file_from_the_database_not_from_a_requests_outcome() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let cfg = ssh_config(&spool, &spool.parent().unwrap().join("info"), 16);
    let mut ids = Vec::new();
    for _ in 0..3 {
        let (_, answer) = call(
            addr,
            &estate.steward,
            "POST",
            &grant_path(org, &image),
            body.as_bytes(),
        )
        .await;
        ids.push(json_str(&answer, "grant"));
    }
    let (live, ended, restored) = (&ids[0], &ids[1], &ids[2]);
    // `ended` is ended in the database, but its file comes back: a commit that was applied and reported as failed
    // put the file back (the request's outcome was wrong, the database is right).
    let text = std::fs::read(spool.join(format!("{ended}.grant"))).unwrap();
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/firmware/ssh-grants/{ended}/end"),
        b"",
    )
    .await;
    assert_eq!(status, "200");
    std::fs::write(spool.join(format!("{ended}.grant")), &text).unwrap();
    // `restored` is live, but a request that renamed it to `.ending` never committed (the client went away).
    std::fs::rename(
        spool.join(format!("{restored}.grant")),
        spool.join(format!("{restored}.ending")),
    )
    .unwrap();
    // A file for a grant that never existed in the database.
    let orphan = "01ARZ3NDEKTSV4RRFFQ69GOR01";
    std::fs::write(
        spool.join(format!("{orphan}.grant")),
        b"grant=x\nexpires=99999999999\n",
    )
    .unwrap();

    // A file changed a moment ago may belong to a request still running: left alone.
    let swept = fathom_server::firmware::ssh::sweep(&pool, &cfg, 3600)
        .await
        .unwrap();
    assert_eq!(swept, fathom_server::firmware::ssh::Swept::default());
    assert!(spool.join(format!("{ended}.grant")).exists());
    assert!(spool.join(format!("{restored}.ending")).exists());

    let swept = fathom_server::firmware::ssh::sweep(&pool, &cfg, 0)
        .await
        .unwrap();
    assert_eq!(swept.removed, 2, "{swept:?}");
    assert_eq!(swept.restored, 1, "{swept:?}");
    assert!(
        !spool.join(format!("{ended}.grant")).exists(),
        "an ended grant's file does not stay"
    );
    assert!(!spool.join(format!("{orphan}.grant")).exists());
    assert!(
        spool.join(format!("{restored}.grant")).exists()
            && !spool.join(format!("{restored}.ending")).exists(),
        "a live grant's `.ending` file is put back"
    );
    assert!(
        spool.join(format!("{live}.grant")).exists(),
        "a live grant is not touched"
    );
    let _ = window;
}

#[tokio::test]
async fn a_closed_windows_stuck_grant_is_retried_by_the_sweep_and_listed_by_plan_until_then() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let cfg = ssh_config(&spool, &spool.parent().unwrap().join("info"), 16);
    let (_, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let grant = json_str(&answer, "grant");
    let stuck = spool.join(format!("{grant}.ending"));
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("stuck"), b"x").unwrap();
    let su = support::superuser_client_on_test_database().await;
    let design: String = su
        .query_one(
            "SELECT design_id FROM firmware_windows WHERE id = $1",
            &[&window],
        )
        .await
        .expect("the window")
        .get(0);
    let plan = format!("maintenance-plan:{design}");
    let (status, _) = call(
        addr,
        &estate.steward,
        "POST",
        &format!("/organisations/{org}/firmware/windows/close"),
        format!("{{\"design\":\"{design}\",\"plan\":\"{plan}\"}}\n").as_bytes(),
    )
    .await;
    assert_eq!(status, "200");
    // After Done the window is closed, and the plan's list still shows the grant that would not end.
    let by_plan = format!("/organisations/{org}/firmware/ssh-grants/plan/{design}/{plan}");
    let (status, listed) = call(addr, &estate.steward, "GET", &by_plan, b"").await;
    let listed = String::from_utf8_lossy(&listed).to_string();
    assert_eq!(status, "200", "{listed}");
    assert!(
        listed.contains(&grant) && listed.contains("\"ending\":true"),
        "still ending, listed by plan after Done: {listed}"
    );
    // With the obstacle still there the sweep cannot end it: it stays live and listed.
    let swept = fathom_server::firmware::ssh::sweep(&pool, &cfg, 0)
        .await
        .unwrap();
    assert_eq!(swept.ended, 0, "{swept:?}");
    let (_, listed) = call(addr, &estate.steward, "GET", &by_plan, b"").await;
    assert!(String::from_utf8_lossy(&listed).contains(&grant));
    // The obstacle goes; the timer's sweep (nobody pressed anything) ends it.
    std::fs::remove_dir_all(&stuck).unwrap();
    let swept = fathom_server::firmware::ssh::sweep(&pool, &cfg, 0)
        .await
        .unwrap();
    assert_eq!(swept.ended, 1, "{swept:?}");
    assert!(!spool.join(format!("{grant}.grant")).exists());
    assert!(!spool.join(format!("{grant}.ending")).exists());
    let live: i64 = su
        .query_one(
            "SELECT count(*) FROM firmware_ssh_grants WHERE id = $1 AND ended_at IS NULL",
            &[&grant],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(live, 0, "ended in the database by the sweep");
    let (_, listed) = call(addr, &estate.steward, "GET", &by_plan, b"").await;
    assert!(!String::from_utf8_lossy(&listed).contains(&grant));
}

// ---- Round 7 (review of round 6, 2026-12-22) ----

#[tokio::test]
async fn an_organisations_cap_holds_under_concurrent_grants_in_different_windows() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, _first, _spool, _body) =
        an_open_grant_setup_with(&pool, &ring, 2).await;
    let org = estate.organisation;
    let mut bodies = Vec::new();
    for _ in 0..6 {
        let window = a_window(addr, &estate.steward, org).await;
        bodies.push(format!(
            "{{\"allowed_sources\":[\"10.0.0.5\"],\"window\":\"{window}\"}}\n"
        ));
    }
    let path = grant_path(org, &image);
    let one = |i: usize| {
        let (steward, path, body) = (&estate.steward, path.clone(), bodies[i].clone());
        async move { call(addr, steward, "POST", &path, body.as_bytes()).await.0 }
    };
    // The server-wide lock is held by someone else while all six arrive, so every request is waiting at it
    // together: whatever they counted before it (the bug) they would all have counted as zero.
    let mut su = support::superuser_client_on_test_database().await;
    let held = su.transaction().await.unwrap();
    held.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('firmware-ssh-grants:all', 0))",
        &[],
    )
    .await
    .unwrap();
    let release = async {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        held.commit().await.unwrap();
    };
    let ((a, b, c, d, e, f), ()) = tokio::join!(
        async { tokio::join!(one(0), one(1), one(2), one(3), one(4), one(5)) },
        release
    );
    let made = [a, b, c, d, e, f]
        .iter()
        .filter(|s| s.as_str() == "200")
        .count();
    assert_eq!(made, 2, "a cap of two admits two, however many ask at once");
}

#[tokio::test]
async fn the_sweep_waits_for_a_done_that_is_running_and_never_restores_a_file_under_it() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, window, spool, body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let cfg = ssh_config(&spool, &spool.parent().unwrap().join("info"), 16);
    let (_, answer) = call(
        addr,
        &estate.steward,
        "POST",
        &grant_path(org, &image),
        body.as_bytes(),
    )
    .await;
    let grant = json_str(&answer, "grant");
    // Done is part-way: it has taken the window's row lock and renamed the file, and has not committed.
    std::fs::rename(
        spool.join(format!("{grant}.grant")),
        spool.join(format!("{grant}.ending")),
    )
    .unwrap();
    let mut su = support::superuser_client_on_test_database().await;
    let done = su.transaction().await.unwrap();
    done.query_one(
        "SELECT id FROM firmware_windows WHERE id = $1 FOR UPDATE",
        &[&window],
    )
    .await
    .unwrap();
    let swept = {
        let (pool, cfg) = (pool.clone(), cfg.clone());
        tokio::spawn(async move { fathom_server::firmware::ssh::sweep(&pool, &cfg, 0).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    assert!(
        spool.join(format!("{grant}.ending")).exists()
            && !spool.join(format!("{grant}.grant")).exists(),
        "while Done holds the window, the sweep does not put the file back"
    );
    done.execute(
        "UPDATE firmware_windows SET closed_at = now(), closed_by = opened_by, closed_seq = opened_seq WHERE id = $1",
        &[&window],
    )
    .await
    .unwrap();
    done.commit().await.unwrap();
    let swept = swept.await.unwrap().unwrap();
    assert_eq!(swept.restored, 0, "{swept:?}");
    assert_eq!(
        swept.ended, 1,
        "Done won, and the sweep finished what it started: {swept:?}"
    );
    assert!(!spool.join(format!("{grant}.grant")).exists());
    assert!(!spool.join(format!("{grant}.ending")).exists());
}

// ---- Round 8 (review of round 7, 2026-12-22) ----

#[tokio::test]
async fn done_and_end_pressed_together_never_deadlock_and_done_always_closes_the_window() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let (addr, estate, image, _first, _spool, _body) = an_open_grant_setup(&pool, &ring).await;
    let org = estate.organisation;
    let su = support::superuser_client_on_test_database().await;
    for round in 0..16 {
        let window = a_window(addr, &estate.steward, org).await;
        let body = format!("{{\"allowed_sources\":[\"10.0.0.5\"],\"window\":\"{window}\"}}\n");
        let (status, answer) = call(
            addr,
            &estate.steward,
            "POST",
            &grant_path(org, &image),
            body.as_bytes(),
        )
        .await;
        assert_eq!(status, "200");
        let grant = json_str(&answer, "grant");
        let design: String = su
            .query_one(
                "SELECT design_id FROM firmware_windows WHERE id = $1",
                &[&window],
            )
            .await
            .expect("the window")
            .get(0);
        let close = format!("{{\"design\":\"{design}\",\"plan\":\"maintenance-plan:{design}\"}}\n");
        let end_path = format!("/organisations/{org}/firmware/ssh-grants/{grant}/end");
        let close_path = format!("/organisations/{org}/firmware/windows/close");
        let ((end_status, _), (done_status, done_body)) = tokio::join!(
            call(addr, &estate.steward, "POST", &end_path, b""),
            call(addr, &estate.steward, "POST", &close_path, close.as_bytes()),
        );
        assert_eq!(
            done_status,
            "200",
            "round {round}: Done must not fail: {}",
            String::from_utf8_lossy(&done_body)
        );
        assert_eq!(end_status, "200", "round {round}: End must not fail");
        let open: i64 = su
            .query_one(
                "SELECT count(*) FROM firmware_windows WHERE id = $1 AND closed_at IS NULL",
                &[&window],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(open, 0, "round {round}: Done left the window open");
        let live: i64 = su
            .query_one(
                "SELECT count(*) FROM firmware_ssh_grants WHERE id = $1 AND ended_at IS NULL",
                &[&grant],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(live, 0, "round {round}: the grant is over either way");
    }
}
