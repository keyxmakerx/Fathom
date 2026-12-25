//! Purchases (ADR-0111, migrations 0320, 0323, 0324) against a real PostgreSQL.
//!
//! Each name is the claim. Teams and grants go through the real propose-sign-commit path with
//! real keys; the access table and what a receiver is sent are asked of the real router.
//! Every name, number and price here is made up.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

use deadpool_postgres::Pool;

use fathom_canon::Json;
use fathom_server::api::{
    HEADER_COUNTER, HEADER_NONCE, HEADER_SESSION, HEADER_SIGNATURE, HEADER_TIMESTAMP, HEADER_TOKEN,
};
use fathom_server::authority::{self, Capability, SoftwareKey};
use fathom_server::chain::{self, ChainRef, EntryType};
use fathom_server::chains;
use fathom_server::client_address::ClientAddress;
use fathom_server::crypto::{now_unix, Key32};
use fathom_server::design_api::{self, DesignApiState};
use fathom_server::grants::{self, Authority, AuthorityError, EpochWatch};
use fathom_server::keys::{self, DataKey, KeyRing};
use fathom_server::purchase_access::{self, Need};
use fathom_server::purchase_grants::{self, GrantRequest, Level, Sort};
use fathom_server::purchases::{self, Clash, Header, LineText, Price, PurchaseError, Turn};
use fathom_server::repo::{self, AccountId, OrganisationId, ScopeKind};
use fathom_server::sessions::{self, SessionStore, SignInLimits};
use fathom_server::teams::{self, NewTeam, TeamActRequest};

const MASTER: [u8; 32] = [21; 32];

fn ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::from_keys(
        Key32::from_bytes(MASTER),
        Key32::from_bytes(support::SITE_CHAIN_MASTER),
    ))
}

fn unique(prefix: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{prefix}-{}-{}-{}",
        std::process::id(),
        now_unix(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

// ---------------------------------------------------------------------------
// Organisations, people and teams (the helpers of `team_roles.rs`)
// ---------------------------------------------------------------------------

struct Person {
    account: AccountId,
    address: String,
    key: SoftwareKey,
}

struct Org {
    id: OrganisationId,
    stewards: Vec<Person>,
}

async fn an_account(pool: &Pool, name: &str) -> Person {
    let address = format!("{}@example.org", unique(name));
    Person {
        account: repo::create_account(pool, &address, name)
            .await
            .expect("create account")
            .id,
        address,
        key: SoftwareKey::random().unwrap(),
    }
}

async fn acting<'a>(
    client: &'a mut deadpool_postgres::Client,
    ring: &'a KeyRing,
    organisation: OrganisationId,
    account: AccountId,
) -> (
    deadpool_postgres::Transaction<'a>,
    repo::TenantContext,
    DataKey,
) {
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, organisation, account)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.expect("tenant key");
    (tx, ctx, tenant_key)
}

/// Run one call as `$who` in a transaction of its own, committed only when it succeeds.
macro_rules! run {
    ($pool:expr, $ring:expr, $org:expr, $who:expr, |$tx:ident, $auth:ident| $call:expr) => {{
        let mut client = $pool.get().await.unwrap();
        let ($tx, ctx, tenant_key) = acting(&mut client, $ring, $org, $who).await;
        let watch = EpochWatch::new();
        let $auth = Authority {
            ring: $ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let out = $call.await;
        if out.is_ok() {
            $tx.commit().await.unwrap();
        } else {
            $tx.rollback().await.unwrap();
        }
        out
    }};
}

/// §6.1's genesis with `n` root stewards, each with an enrolled key.
async fn an_org(pool: &Pool, ring: &KeyRing, n: usize) -> Org {
    use fathom_server::authority::GrantFacts;
    use fathom_server::grants::GenesisGrant;
    let root = SoftwareKey::random().unwrap();
    let salt = [0x5au8; 16];
    let organisation_id = authority::derive_organisation_id(&root.public_key(), &salt);
    let root_fpr = authority::key_fingerprint(&root.public_key());
    let mut stewards = Vec::new();
    for i in 0..n {
        stewards.push(an_account(pool, &format!("steward{i}")).await);
    }
    let now = now_unix();
    let year = now + 365 * 24 * 3600;
    let requests: Vec<GenesisGrant> = stewards
        .iter()
        .map(|s| {
            let subject_key_fpr = authority::key_fingerprint(&s.key.public_key());
            let facts = GrantFacts {
                organisation: &organisation_id,
                root_pubkey_fpr: &root_fpr,
                scope: "",
                subject: &s.account.to_string(),
                subject_key_fpr: &subject_key_fpr,
                capability: Capability::Steward,
                granter: None,
                granter_key_fpr: &root_fpr,
                effective_from_unix: now,
                expires_at_unix: year,
                sole_steward_appointment: false,
                auth_epoch: 1,
            };
            GenesisGrant {
                subject: s.account,
                subject_key_fpr,
                capability: Capability::Steward,
                effective_from_unix: now,
                expires_at_unix: year,
                signature: root.sign(&authority::grant_bytes(&facts)),
            }
        })
        .collect();
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let genesis = grants::bootstrap_organisation(
        &tx,
        ring,
        stewards[0].account,
        &unique("Org"),
        &root.public_key(),
        &salt,
        &requests,
    )
    .await
    .expect("genesis");
    tx.commit().await.unwrap();
    for (i, s) in stewards.iter().enumerate() {
        if i > 0 {
            join(pool, genesis.organisation, &stewards[0], s).await;
        }
        enrol(pool, ring, genesis.organisation, s).await;
    }
    Org {
        id: genesis.organisation,
        stewards,
    }
}

async fn join(pool: &Pool, organisation: OrganisationId, by: &Person, who: &Person) {
    repo::add_member(
        pool,
        organisation,
        by.account,
        who.account,
        repo::Role::Member,
    )
    .await
    .expect("membership");
}

async fn enrol(pool: &Pool, ring: &KeyRing, organisation: OrganisationId, who: &Person) {
    run!(pool, ring, organisation, who.account, |tx, auth| {
        grants::enrol_software_key(&tx, &auth, &who.key.public_key())
    })
    .expect("enrol");
}

/// A member of the organisation, with a key, holding no grant.
async fn a_member(pool: &Pool, ring: &KeyRing, org: &Org, name: &str) -> Person {
    let person = an_account(pool, name).await;
    join(pool, org.id, &org.stewards[0], &person).await;
    enrol(pool, ring, org.id, &person).await;
    person
}

fn team_request(team: Option<&str>, act: &str, by: &str) -> TeamActRequest {
    TeamActRequest {
        team: team.map(str::to_string),
        act: act.to_string(),
        subject: None,
        role: None,
        scope: None,
        capability: None,
        undoes: None,
        signer_authority: by.to_string(),
    }
}

/// Propose, sign and commit a team act; answers `(team, act id)`.
async fn team_act(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    who: &Person,
    req: &TeamActRequest,
    new_team: Option<&NewTeam>,
) -> (String, String) {
    let mut client = pool.get().await.unwrap();
    let (tx, ctx, tenant_key) = acting(&mut client, ring, org.id, who.account).await;
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let fpr = authority::key_fingerprint(&who.key.public_key());
    let proposal = teams::propose_act(&tx, &auth, req, new_team, &fpr)
        .await
        .unwrap_or_else(|e| panic!("{} as {} proposed: {e:?}", req.act, req.signer_authority));
    let signature = who.key.sign(&proposal.bytes);
    let id = teams::commit_act(&tx, &auth, &proposal, new_team, &signature)
        .await
        .expect("team act committed");
    tx.commit().await.unwrap();
    (proposal.team, id)
}

async fn a_team(pool: &Pool, ring: &KeyRing, org: &Org) -> String {
    team_act(
        pool,
        ring,
        org,
        &org.stewards[0],
        &team_request(None, teams::ACT_CREATE, teams::BY_STEWARD),
        Some(&NewTeam {
            slug: "stores".to_string(),
            name: "Stores".to_string(),
        }),
    )
    .await
    .0
}

/// Add or remove a member; answers the act's id.
async fn staff(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    team: &str,
    (by, as_): (&Person, &str),
    act: &str,
    who: &Person,
) -> String {
    let mut r = team_request(Some(team), act, as_);
    r.subject = Some(who.account.to_string());
    team_act(pool, ring, org, by, &r, None).await.1
}

/// Take a member out again, undoing the act that added them.
async fn unstaff(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    team: &str,
    (by, as_): (&Person, &str),
    who: &Person,
    added: &str,
) {
    let mut r = team_request(Some(team), teams::ACT_MEMBER_REMOVE, as_);
    r.subject = Some(who.account.to_string());
    r.undoes = Some(added.to_string());
    team_act(pool, ring, org, by, &r, None).await;
}

async fn make_lead(pool: &Pool, ring: &KeyRing, org: &Org, team: &str, who: &Person) {
    let mut r = team_request(Some(team), teams::ACT_ROLE_SET, teams::BY_STEWARD);
    r.subject = Some(who.account.to_string());
    r.role = Some(teams::ROLE_LEAD.to_string());
    team_act(pool, ring, org, &org.stewards[0], &r, None).await;
}

// ---------------------------------------------------------------------------
// Purchase grants and access
// ---------------------------------------------------------------------------

fn levels(of: &[Level]) -> BTreeSet<Level> {
    of.iter().copied().collect()
}

struct Give<'a> {
    subject: String,
    sort: Sort,
    level: &'a [Level],
    ends_unix: i64,
    covers: Vec<String>,
}

impl<'a> Give<'a> {
    fn person(who: &Person, level: &'a [Level]) -> Self {
        Give {
            subject: who.account.to_string(),
            sort: Sort::Person,
            level,
            ends_unix: 0,
            covers: Vec::new(),
        }
    }

    fn team(team: &str, level: &'a [Level], covers: Vec<String>) -> Self {
        Give {
            subject: team.to_string(),
            sort: Sort::Team,
            level,
            ends_unix: 0,
            covers,
        }
    }

    fn request(&self) -> GrantRequest {
        GrantRequest {
            subject: self.subject.clone(),
            sort: self.sort,
            level: levels(self.level),
            ends_unix: self.ends_unix,
            covers: self.covers.clone(),
        }
    }
}

/// Propose, sign with `by`'s key and commit a purchase grant.
async fn give(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    by: &Person,
    what: &Give<'_>,
) -> Result<String, AuthorityError> {
    let mut client = pool.get().await.unwrap();
    let (tx, ctx, tenant_key) = acting(&mut client, ring, org.id, by.account).await;
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let fpr = authority::key_fingerprint(&by.key.public_key());
    let proposal = purchase_grants::propose(&tx, &auth, &what.request(), &fpr).await?;
    let signature = by.key.sign(&proposal.bytes);
    let id = purchase_grants::commit(&tx, &auth, &proposal, &signature).await?;
    tx.commit().await.unwrap();
    Ok(id)
}

/// What `who` holds in Purchases now; empty when refused.
async fn holds(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    who: &Person,
) -> Result<BTreeSet<Level>, AuthorityError> {
    let answer = run!(pool, ring, org.id, who.account, |tx, auth| {
        purchase_access::require(&tx, &auth, Need::See)
    });
    match answer {
        Ok(access) => Ok(access.levels),
        Err(AuthorityError::NotAuthorised) => Ok(BTreeSet::new()),
        Err(e) => Err(e),
    }
}

// ---------------------------------------------------------------------------
// Speaking HTTP (the pattern of `design_api.rs`)
// ---------------------------------------------------------------------------

const TEST_SOURCE_HEADER: &str = "x-fathom-test-source";

async fn serve(pool: &Pool, ring: Arc<KeyRing>) -> SocketAddr {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped");
    drop(client);
    let limits = SignInLimits {
        window: std::time::Duration::from_secs(900),
        max_per_account: 10_000,
        max_per_source: 10_000,
    };
    let sessions = Arc::new(SessionStore::new(
        pool.clone(),
        Arc::clone(&ring),
        deployment,
        limits,
    ));
    let watch = Arc::new(EpochWatch::new());
    let api_state = fathom_server::api::ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::clone(&watch),
        ring: Arc::clone(&ring),
        client_address: ClientAddress::header(TEST_SOURCE_HEADER),
    };
    let design_state = DesignApiState {
        sessions,
        watch,
        ring,
        fathom_key: None,
        outside: Arc::new(fathom_server::vault_outside::Outside::refusing()),
        catalogue: Arc::new(Vec::new()),
        explainers: Arc::new(
            design_api::load_explainers(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            )
            .expect("the corpus explainers"),
        ),
        client_address: ClientAddress::header(TEST_SOURCE_HEADER),
        live: fathom_server::live::Live::new(1, 64 * 1024 * 1024),
        invitation_limits: fathom_server::invitations::Limits::STANDARD,
        ai_connector: None,
        termix: None,
        device_reader: None,
        engines: None,
        log_ship: Default::default(),
    };
    let router = fathom_server::api::router(api_state).merge(design_api::router(design_state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("address");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    addr
}

async fn raw_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> (String, Vec<u8>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.expect("head");
    stream.write_all(body).await.expect("body");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("response");
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a blank line");
    let status = String::from_utf8_lossy(&buf[..split])
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    (status, buf[split + 4..].to_vec())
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

/// A signed-in person: one session, its requests signed in turn.
struct Browser {
    addr: SocketAddr,
    session: String,
    token: Vec<u8>,
    key: SoftwareKey,
    counter: AtomicI64,
}

async fn sign_in(addr: SocketAddr, person: &Person) -> Browser {
    let key = SoftwareKey::random().unwrap();
    let pubkey = key.public_key();
    let source = vec![(TEST_SOURCE_HEADER, unique("source"))];
    let mut chal = Vec::new();
    lp(&mut chal, b"steward");
    lp(&mut chal, person.address.as_bytes());
    lp(&mut chal, &pubkey);
    let (status, answer) = raw_request(addr, "POST", "/session/challenge", &source, &chal).await;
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
    let (status, answer) = raw_request(addr, "POST", "/session", &source, &signin).await;
    assert_eq!(status, "200", "sign-in");
    let (session, rest) = read_lp(&answer);
    let (token, _) = read_lp(rest);
    Browser {
        addr,
        session: String::from_utf8(session.to_vec()).unwrap(),
        token: token.to_vec(),
        key,
        counter: AtomicI64::new(0),
    }
}

impl Browser {
    async fn call(&self, method: &str, path: &str, body: &[u8]) -> (String, Vec<u8>) {
        let (status, answer) = raw_request(
            self.addr,
            "POST",
            "/session/nonce",
            &[
                (HEADER_SESSION, self.session.clone()),
                (HEADER_TOKEN, hex(&self.token)),
            ],
            b"",
        )
        .await;
        assert_eq!(status, "200", "nonce");
        let (nonce, _) = read_lp(&answer);
        let nonce: [u8; 32] = nonce.try_into().unwrap();
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let counter = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let message = sessions::request_bytes(
            &self.session,
            method,
            path,
            &sessions::body_digest(body),
            &nonce,
            unix_ms,
            counter,
        );
        raw_request(
            self.addr,
            method,
            path,
            &[
                (HEADER_SESSION, self.session.clone()),
                (HEADER_NONCE, hex(nonce)),
                (HEADER_TIMESTAMP, unix_ms.to_string()),
                (HEADER_COUNTER, counter.to_string()),
                (HEADER_SIGNATURE, hex(self.key.sign(&message))),
            ],
            body,
        )
        .await
    }

    async fn get(&self, path: &str) -> (String, Vec<u8>) {
        self.call("GET", path, b"").await
    }

    async fn post(&self, path: &str, body: Json) -> (String, Vec<u8>) {
        self.call("POST", path, &body.to_canonical_bytes()).await
    }

    /// A post that must succeed, parsed.
    async fn made(&self, path: &str, body: Json) -> Json {
        let (status, answer) = self.post(path, body).await;
        assert_eq!(
            status,
            "200",
            "{path}: {}",
            String::from_utf8_lossy(&answer)
        );
        Json::parse_canonical(&answer).expect("a canonical answer")
    }
}

fn obj(fields: &[(&str, Json)]) -> Json {
    Json::Obj(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}

fn s(text: &str) -> Json {
    Json::Str(text.to_string())
}

fn n(number: i64) -> Json {
    Json::Int(number)
}

fn at<'a>(json: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(json, |j, key| match j {
        Json::Obj(m) => m.get(*key).unwrap_or_else(|| panic!("no {key}")),
        Json::Arr(a) => &a[key.parse::<usize>().expect("an index")],
        _ => panic!("no {key}"),
    })
}

fn text_at(json: &Json, path: &[&str]) -> String {
    match at(json, path) {
        Json::Str(s) => s.clone(),
        other => panic!("{path:?} is {other:?}"),
    }
}

/// A supplier, a purchase of it and one line, made through the routes.
struct Seeded {
    base: String,
    supplier: String,
    purchase: String,
    line: String,
}

async fn seed(editor: &Browser, org: &Org) -> Seeded {
    let base = format!("/organisations/{}", org.id);
    let supplier = editor
        .made(
            &format!("{base}/purchase-suppliers"),
            obj(&[("name", s(&unique("Seeded Supplies")))]),
        )
        .await;
    let supplier = text_at(&supplier, &["supplier", "id"]);
    let made = editor
        .made(
            &format!("{base}/purchases"),
            obj(&[
                ("supplier", s(&supplier)),
                ("poNumber", s("PS-104")),
                ("deliverTo", s("Made Up Depot, bay 4")),
                ("contact", s("Ask at the front desk")),
            ]),
        )
        .await;
    let purchase = text_at(&made, &["purchase", "id"]);
    let made = editor
        .made(
            &format!("{base}/purchases/{purchase}/lines"),
            obj(&[
                ("ifVersion", n(1)),
                ("part", s("MU-48P-4X")),
                ("description", s("Made up access switch")),
                ("quantity", n(6)),
            ]),
        )
        .await;
    let line = text_at(&made, &["purchase", "lines", "0", "id"]);
    Seeded {
        base,
        supplier,
        purchase,
        line,
    }
}

impl Seeded {
    fn purchase_path(&self) -> String {
        format!("{}/purchases/{}", self.base, self.purchase)
    }

    fn price_path(&self) -> String {
        format!("{}/lines/{}/price", self.purchase_path(), self.line)
    }

    async fn price(&self, editor: &Browser, if_version: i64, amount: &str) -> Json {
        editor
            .made(
                &self.price_path(),
                obj(&[
                    ("ifPriceVersion", n(if_version)),
                    ("amount", s(amount)),
                    ("currency", s("XTS")),
                ]),
            )
            .await
    }
}

// ---------------------------------------------------------------------------
// The table of decision 2.1
// ---------------------------------------------------------------------------

/// Every route that reads: who may see a purchase.
fn read_routes(f: &Seeded) -> Vec<String> {
    vec![
        format!("{}/purchase-suppliers", f.base),
        format!("{}/purchases", f.base),
        f.purchase_path(),
    ]
}

/// Every route that changes a record, with a well-formed body. In an order an editor can run.
fn write_routes(f: &Seeded) -> Vec<(String, Json)> {
    let purchase = f.purchase_path();
    let line = obj(&[
        ("ifVersion", n(1)),
        ("part", s("MU-1")),
        ("model", s("")),
        ("description", s("")),
        ("quantity", n(1)),
        ("useAt", s("")),
        ("note", s("")),
    ]);
    vec![
        (
            format!("{}/purchase-suppliers", f.base),
            obj(&[("name", s(&unique("Another Supplier")))]),
        ),
        (
            format!("{}/purchase-suppliers/{}/rename", f.base, f.supplier),
            obj(&[("name", s(&unique("Renamed"))), ("ifVersion", n(1))]),
        ),
        (
            format!("{}/purchases", f.base),
            obj(&[("supplier", s(&f.supplier))]),
        ),
        (
            purchase.clone(),
            obj(&[
                ("ifVersion", n(1)),
                ("supplier", s(&f.supplier)),
                ("poNumber", s("PS-105")),
                ("deliverTo", s("")),
                ("contact", s("")),
            ]),
        ),
        (format!("{purchase}/lines"), line.clone()),
        (format!("{purchase}/lines/{}", f.line), line),
        (
            f.price_path(),
            obj(&[
                ("ifPriceVersion", n(0)),
                ("amount", s("12.5")),
                ("currency", s("XTS")),
            ]),
        ),
        (format!("{purchase}/close"), obj(&[("ifVersion", n(1))])),
        (format!("{purchase}/reopen"), obj(&[("ifVersion", n(1))])),
        (format!("{purchase}/void"), obj(&[("ifVersion", n(1))])),
    ]
}

/// The three grant routes, with well-formed bodies.
fn grant_routes(f: &Seeded, subject: &Person, key: &SoftwareKey) -> Vec<(String, Option<Json>)> {
    let base = format!("{}/purchase-grants", f.base);
    let fpr = hex(authority::key_fingerprint(&key.public_key()));
    let fields = [
        ("subject", s(&subject.account.to_string())),
        ("sort", s("person")),
        ("level", Json::Arr(vec![s("edit")])),
        ("ends", n(0)),
        ("covers", Json::Arr(Vec::new())),
    ];
    let mut propose = fields.to_vec();
    propose.push(("key", s(&fpr)));
    let mut sign = fields.to_vec();
    sign.extend([
        ("act_id", s("01JQZ0000000000000000000AA")),
        ("signer", s(&subject.account.to_string())),
        ("signer_key_fpr", s(&fpr)),
        ("at", n(now_unix())),
        ("auth_epoch", n(1)),
        ("root_fpr", s(&fpr)),
        ("signature", s(&"11".repeat(64))),
    ]);
    vec![
        (base.clone(), None),
        (format!("{base}/propose"), Some(obj(&propose))),
        (format!("{base}/sign"), Some(obj(&sign))),
    ]
}

const REFUSED: &[u8] = b"not authorised\n";

async fn refused_everywhere(who: &Browser, f: &Seeded, person: &Person, label: &str) {
    for path in read_routes(f) {
        let (status, body) = who.get(&path).await;
        assert_eq!(
            (status.as_str(), body.as_slice()),
            ("403", REFUSED),
            "{label} GET {path}"
        );
    }
    refused_writes(who, f, person, label).await;
}

async fn refused_writes(who: &Browser, f: &Seeded, person: &Person, label: &str) {
    for (path, body) in write_routes(f) {
        let (status, answer) = who.post(&path, body).await;
        assert_eq!(
            (status.as_str(), answer.as_slice()),
            ("403", REFUSED),
            "{label} POST {path}"
        );
    }
    refused_grants(who, f, person, label).await;
}

async fn refused_grants(who: &Browser, f: &Seeded, person: &Person, label: &str) {
    for (path, body) in grant_routes(f, person, &person.key) {
        let (status, answer) = match body {
            None => who.get(&path).await,
            Some(body) => who.post(&path, body).await,
        };
        assert_eq!(
            (status.as_str(), answer.as_slice()),
            ("403", REFUSED),
            "{label} {path}"
        );
    }
}

/// Every write succeeds, each at the version the record then has.
async fn walk_every_write(who: &Browser, f: &Seeded, label: &str) {
    for (path, mut body) in write_routes(f) {
        if let (true, Json::Obj(m)) = (path.starts_with(&f.purchase_path()), &mut body) {
            if m.contains_key("ifVersion") {
                let (_, now) = who.get(&f.purchase_path()).await;
                let now = Json::parse_canonical(&now).unwrap();
                m.insert(
                    "ifVersion".to_string(),
                    at(&now, &["purchase", "version"]).clone(),
                );
            }
        }
        let (status, answer) = who.post(&path, body).await;
        assert_eq!(
            status,
            "200",
            "{label} POST {path}: {}",
            String::from_utf8_lossy(&answer)
        );
    }
}

/// The answer to each read route shows prices or does not, as the level says.
async fn reads_with(who: &Browser, f: &Seeded, level: &[&str], prices: bool, label: &str) {
    for path in read_routes(f) {
        let (status, body) = who.get(&path).await;
        assert_eq!(status, "200", "{label} GET {path}");
        let answer = Json::parse_canonical(&body).unwrap();
        assert_eq!(
            at(&answer, &["level"]),
            &Json::Arr(level.iter().map(|l| s(l)).collect()),
            "{label}"
        );
    }
    let (_, body) = who.get(&f.purchase_path()).await;
    let text = String::from_utf8(body).unwrap();
    assert_eq!(text.contains("7531.25"), prices, "{label}: {text}");
    assert_eq!(text.contains("\"price"), prices, "{label}: {text}");
}

#[tokio::test]
async fn each_cell_of_the_access_table_is_allowed_or_refused_as_it_says() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = &org.stewards[0];

    let receiver = a_member(&pool, &ring, &org, "receiver").await;
    let reader = a_member(&pool, &ring, &org, "reader").await;
    let both = a_member(&pool, &ring, &org, "both").await;
    let editor = a_member(&pool, &ring, &org, "editor").await;
    let in_team = a_member(&pool, &ring, &org, "in-team").await;
    let former = a_member(&pool, &ring, &org, "former").await;
    let disabled = a_member(&pool, &ring, &org, "disabled").await;
    let folder = a_member(&pool, &ring, &org, "folder-steward").await;
    let nobody = a_member(&pool, &ring, &org, "nobody").await;
    let elsewhere = an_org(&pool, &ring, 1).await;
    let outsider = &elsewhere.stewards[0];

    let team = a_team(&pool, &ring, &org).await;
    let by = (steward, teams::BY_STEWARD);
    let a = staff(
        &pool,
        &ring,
        &org,
        &team,
        by,
        teams::ACT_MEMBER_ADD,
        &in_team,
    )
    .await;
    let b = staff(
        &pool,
        &ring,
        &org,
        &team,
        by,
        teams::ACT_MEMBER_ADD,
        &former,
    )
    .await;
    let former_added = b.clone();

    for (who, level) in [
        (&receiver, &[Level::Receive][..]),
        (&reader, &[Level::Read][..]),
        (&both, &[Level::Receive, Level::Read][..]),
        (&editor, &[Level::Edit][..]),
        (&disabled, &[Level::Edit][..]),
    ] {
        give(&pool, &ring, &org, steward, &Give::person(who, level))
            .await
            .expect("granted");
    }
    give(
        &pool,
        &ring,
        &org,
        steward,
        &Give::team(&team, &[Level::Receive], vec![a, b]),
    )
    .await
    .expect("team granted");
    assert_eq!(
        holds(&pool, &ring, &org, &former).await.unwrap(),
        levels(&[Level::Receive])
    );
    unstaff(&pool, &ring, &org, &team, by, &former, &former_added).await;

    // A Steward of a folder, and of nothing above it.
    let scope = repo::create_scope(
        &pool,
        org.id,
        steward.account,
        None,
        ScopeKind::Network,
        &unique("folder"),
    )
    .await
    .expect("a folder");
    let mut client = pool.get().await.unwrap();
    let (tx, ctx, tenant_key) = acting(&mut client, &ring, org.id, steward.account).await;
    let watch = EpochWatch::new();
    let auth = Authority {
        ring: &ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let proposal = grants::propose_grant(
        &tx,
        &auth,
        &grants::GrantRequest {
            scope: Some(scope.id),
            subject: folder.account,
            capability: Capability::Steward,
            expires_at_unix: now_unix() + 30 * 24 * 3600,
        },
    )
    .await
    .expect("a folder grant proposed");
    let signature = steward.key.sign(&proposal.bytes);
    grants::sign_grant(&tx, &auth, &proposal, &signature)
        .await
        .expect("a folder grant signed");
    tx.commit().await.unwrap();
    drop(client);

    let addr = serve(&pool, Arc::clone(&ring)).await;
    let steward_browser = sign_in(addr, steward).await;
    let f = seed(&steward_browser, &org).await;
    f.price(&steward_browser, 0, "7531.25").await;

    for (who, level, prices, label) in [
        (&receiver, &["receive"][..], false, "receive"),
        (&in_team, &["receive"][..], false, "team member"),
        (&reader, &["read"][..], true, "read"),
        (&both, &["receive", "read"][..], true, "receive and read"),
    ] {
        let browser = sign_in(addr, who).await;
        reads_with(&browser, &f, level, prices, label).await;
        refused_writes(&browser, &f, who, label).await;
    }
    for (who, label) in [
        (&former, "former team member"),
        (&folder, "folder Steward"),
        (&nobody, "member with no grant"),
    ] {
        let browser = sign_in(addr, who).await;
        refused_everywhere(&browser, &f, who, label).await;
    }

    // Disabled after signing in: the session no longer gets anything, and neither does the
    // access check itself.
    let disabled_browser = sign_in(addr, &disabled).await;
    reads_with(&disabled_browser, &f, &["edit"], true, "before").await;
    support::superuser_client_on_test_database()
        .await
        .execute(
            "UPDATE accounts SET disabled_at = now() WHERE id = $1",
            &[&disabled.account.to_string()],
        )
        .await
        .unwrap();
    for path in read_routes(&f) {
        let (status, body) = disabled_browser.get(&path).await;
        assert!(status == "401" || status == "403", "{status} {path}");
        assert!(!String::from_utf8_lossy(&body).contains("7531"));
    }
    assert!(holds(&pool, &ring, &org, &disabled)
        .await
        .unwrap()
        .is_empty());

    // Someone from another organisation: the same answer for this organisation's records as
    // for an organisation that does not exist.
    let other = sign_in(addr, outsider).await;
    let nowhere = Seeded {
        base: format!("/organisations/{}", fathom_server::ids::new_ulid()),
        supplier: f.supplier.clone(),
        purchase: f.purchase.clone(),
        line: f.line.clone(),
    };
    for (real, unreal) in read_routes(&f).into_iter().zip(read_routes(&nowhere)) {
        let real = other.get(&real).await;
        let unreal = other.get(&unreal).await;
        assert_ne!(real.0, "200");
        assert_eq!(real, unreal);
    }
    for ((real, body), (unreal, _)) in write_routes(&f).into_iter().zip(write_routes(&nowhere)) {
        let real = other.post(&real, body.clone()).await;
        let unreal = other.post(&unreal, body).await;
        assert_ne!(real.0, "200");
        assert_eq!(real, unreal);
    }
    // Their own organisation's editor rights reach none of this one's records.
    let theirs = format!("/organisations/{}", elsewhere.id);
    let (status, body) = other
        .get(&format!("{theirs}/purchases/{}", f.purchase))
        .await;
    assert_eq!((status.as_str(), body.as_slice()), ("403", REFUSED));
    let (status, body) = other.get(&format!("{theirs}/purchases")).await;
    assert_eq!(status, "200");
    assert!(!String::from_utf8_lossy(&body).contains(&f.purchase));

    // An editor: every route but the grants. A record that is not there reads as not yours.
    let editor_browser = sign_in(addr, &editor).await;
    reads_with(&editor_browser, &f, &["edit"], true, "editor").await;
    let missing = fathom_server::ids::new_ulid().to_string();
    for path in [
        format!("{}/purchases/{missing}", f.base),
        format!("{}/purchases/not-an-id", f.base),
    ] {
        let (status, body) = editor_browser.get(&path).await;
        assert_eq!(
            (status.as_str(), body.as_slice()),
            ("403", REFUSED),
            "{path}"
        );
    }
    refused_grants(&editor_browser, &f, &editor, "editor").await;
    for (who, label) in [(&editor_browser, "editor"), (&steward_browser, "Steward")] {
        walk_every_write(who, &seed(who, &org).await, label).await;
    }
    let (status, _) = steward_browser
        .get(&format!("{}/purchase-grants", f.base))
        .await;
    assert_eq!(status, "200");
}

// ---------------------------------------------------------------------------
// What a receiver is sent
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_receiver_is_sent_no_price_and_cannot_tell_when_one_is_set_or_changed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = &org.stewards[0];
    let receiver = a_member(&pool, &ring, &org, "receiver").await;
    give(
        &pool,
        &ring,
        &org,
        steward,
        &Give::person(&receiver, &[Level::Receive]),
    )
    .await
    .unwrap();

    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, steward).await;
    let receiving = sign_in(addr, &receiver).await;
    let f = seed(&editor, &org).await;

    let seen = |label: &'static str| {
        let (receiving, f) = (&receiving, &f);
        async move {
            let mut bodies = Vec::new();
            for path in read_routes(f) {
                let (status, body) = receiving.get(&path).await;
                assert_eq!(status, "200", "{label} {path}");
                bodies.push(body);
            }
            bodies
        }
    };

    let unpriced = seen("no price").await;
    let (_, before) = editor.get(&f.purchase_path()).await;
    let before = Json::parse_canonical(&before).unwrap();

    let priced = f.price(&editor, 0, "987654.3201").await;
    assert_eq!(
        text_at(&priced, &["purchase", "lines", "0", "price", "amount"]),
        "987654.3201"
    );
    assert_eq!(seen("priced").await, unpriced);
    let changed = f.price(&editor, 1, "876543.2109").await;
    assert_eq!(seen("price changed").await, unpriced);

    // The side everyone sees did not move; the price side has its own version.
    for key in ["version", "updatedAt", "updatedBy"] {
        assert_eq!(
            at(&before, &["purchase", key]),
            at(&changed, &["purchase", key]),
            "{key}"
        );
    }
    assert_eq!(at(&changed, &["purchase", "priceVersion"]), &n(2));

    for body in &unpriced {
        let text = String::from_utf8_lossy(body).to_lowercase();
        for word in [
            "price", "total", "currency", "amount", "xts", "987654", "876543", "file", "hidden",
        ] {
            assert!(!text.contains(word), "{word}: {text}");
        }
    }
    // A write a receiver may not make says nothing of the price either.
    for (path, body) in write_routes(&f) {
        let (status, answer) = receiving.post(&path, body).await;
        assert_eq!((status.as_str(), answer.as_slice()), ("403", REFUSED));
    }

    // The older price is kept, not rewritten.
    let kept: i64 = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT count(*) FROM purchase_prices WHERE organisation_id = $1 AND line_id = $2",
            &[&org.id.to_string(), &f.line],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(kept, 2);
}

// ---------------------------------------------------------------------------
// The newest row for a subject decides
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_newest_row_decides_and_an_older_edit_row_never_comes_back() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = &org.stewards[0];
    let who = a_member(&pool, &ring, &org, "subject").await;
    let team = a_team(&pool, &ring, &org).await;
    let act = staff(
        &pool,
        &ring,
        &org,
        &team,
        (steward, teams::BY_STEWARD),
        teams::ACT_MEMBER_ADD,
        &who,
    )
    .await;
    let now_holds = |label: &'static str, expected: &'static [Level]| {
        let (pool, ring, org, who) = (&pool, &ring, &org, &who);
        async move {
            assert_eq!(
                holds(pool, ring, org, who).await.unwrap(),
                levels(expected),
                "{label}"
            );
        }
    };
    let own = |level: &'static [Level], ends_unix: i64| {
        let mut what = Give::person(&who, level);
        what.ends_unix = ends_unix;
        what
    };

    // None was ever signed.
    now_holds("nothing signed", &[]).await;
    give(
        &pool,
        &ring,
        &org,
        steward,
        &Give::team(&team, &[Level::Receive], vec![act]),
    )
    .await
    .unwrap();
    now_holds("no own row, the team", &[Level::Receive]).await;

    // A set, and it counts: that set, and the team's receive.
    give(&pool, &ring, &org, steward, &own(&[Level::Edit], 0))
        .await
        .unwrap();
    now_holds("edit and the team", &[Level::Receive, Level::Edit]).await;

    // A newer set replaces it whole.
    give(&pool, &ring, &org, steward, &own(&[Level::Read], 0))
        .await
        .unwrap();
    now_holds("read and the team", &[Level::Receive, Level::Read]).await;

    // A set whose end date has passed: nothing of its own, the team still.
    give(
        &pool,
        &ring,
        &org,
        steward,
        &own(&[Level::Edit], now_unix() + 2),
    )
    .await
    .unwrap();
    now_holds("edit until a moment", &[Level::Receive, Level::Edit]).await;
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    now_holds("ended", &[Level::Receive]).await;

    // The empty set: nothing, and nothing from a team.
    give(&pool, &ring, &org, steward, &own(&[], 0))
        .await
        .unwrap();
    now_holds("empty", &[]).await;

    // An end date already passed is not signed at all.
    let refused = give(&pool, &ring, &org, steward, &own(&[Level::Edit], 1)).await;
    assert!(
        matches!(refused, Err(AuthorityError::NotAuthorised)),
        "{refused:?}"
    );
    now_holds("still empty", &[]).await;

    // The team's own newest row decides for the team in the same way.
    give(&pool, &ring, &org, steward, &own(&[Level::Read], 0))
        .await
        .unwrap();
    now_holds("read again, team back", &[Level::Receive, Level::Read]).await;
    give(
        &pool,
        &ring,
        &org,
        steward,
        &Give::team(&team, &[], Vec::new()),
    )
    .await
    .unwrap();
    now_holds("team emptied", &[Level::Read]).await;

    // A root Steward has Edit without a row, and an empty set does not remove it.
    assert_eq!(
        holds(&pool, &ring, &org, steward).await.unwrap(),
        levels(&[Level::Edit])
    );
    give(&pool, &ring, &org, steward, &Give::person(steward, &[]))
        .await
        .unwrap();
    assert_eq!(
        holds(&pool, &ring, &org, steward).await.unwrap(),
        levels(&[Level::Edit])
    );

    // Only a root Steward signs.
    let refused = give(
        &pool,
        &ring,
        &org,
        &who,
        &Give::person(&who, &[Level::Edit]),
    )
    .await;
    assert!(
        matches!(refused, Err(AuthorityError::NotAuthorised)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn an_edited_removed_or_copied_grant_row_refuses_the_authority_and_grants_nothing() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let su = support::superuser_client_on_test_database().await;
    for case in ["edited", "removed", "copied"] {
        let org = an_org(&pool, &ring, 1).await;
        let steward = &org.stewards[0];
        let who = a_member(&pool, &ring, &org, "subject").await;
        let first = give(
            &pool,
            &ring,
            &org,
            steward,
            &Give::person(&who, &[Level::Edit]),
        )
        .await
        .unwrap();
        let last = give(
            &pool,
            &ring,
            &org,
            steward,
            &Give::person(&who, &[Level::Read]),
        )
        .await
        .unwrap();
        let changed = match case {
            "edited" => {
                support::tamper(
                    &su,
                    "purchase_grants",
                    "UPDATE purchase_grants SET level = 'edit' WHERE id = $1",
                    &[&last],
                )
                .await
            }
            // Removing the newer row must not bring the older Edit row back.
            "removed" => {
                support::tamper(
                    &su,
                    "purchase_grants",
                    "DELETE FROM purchase_grants WHERE id = $1",
                    &[&last],
                )
                .await
            }
            _ => {
                support::tamper(
                    &su,
                    "purchase_grants",
                    "INSERT INTO purchase_grants \
                         (organisation_id, id, subject_id, subject_sort, level, covers, \
                          ends_unix, signed_by, signer_key_fpr, signature, at_unix, auth_epoch, \
                          chain_seq, row_seal) \
                     SELECT organisation_id, '01JQZ0000000000000000000ZZ', subject_id, \
                            subject_sort, level, covers, ends_unix, signed_by, signer_key_fpr, \
                            signature, at_unix, auth_epoch, chain_seq + 1000, row_seal \
                       FROM purchase_grants WHERE id = $1",
                    &[&first],
                )
                .await
            }
        };
        assert_eq!(changed, 1, "{case}");
        for person in [&who, steward] {
            let answer = holds(&pool, &ring, &org, person).await;
            assert!(
                matches!(answer, Err(AuthorityError::Unverifiable(_))),
                "{case}: {answer:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Teams
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_member_a_lead_adds_after_the_teams_act_has_no_purchases_access() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = &org.stewards[0];
    let lead = a_member(&pool, &ring, &org, "lead").await;
    let shown = a_member(&pool, &ring, &org, "shown").await;
    let unshown = a_member(&pool, &ring, &org, "unshown").await;
    let later = a_member(&pool, &ring, &org, "later").await;
    let by_steward = a_member(&pool, &ring, &org, "by-steward").await;
    let team = a_team(&pool, &ring, &org).await;
    make_lead(&pool, &ring, &org, &team, &lead).await;
    let by_lead = (&lead, teams::BY_LEAD);
    let add = teams::ACT_MEMBER_ADD;
    let act = staff(&pool, &ring, &org, &team, by_lead, add, &shown).await;
    let shown_added = act.clone();
    staff(&pool, &ring, &org, &team, by_lead, add, &unshown).await;

    // Read and Edit are never given to a team.
    for level in [&[Level::Read][..], &[Level::Receive, Level::Edit][..]] {
        let what = Give::team(&team, level, Vec::new());
        let refused = give(&pool, &ring, &org, steward, &what).await;
        assert!(
            matches!(refused, Err(AuthorityError::NotAuthorised)),
            "{refused:?}"
        );
    }
    // Nor does an act cover a membership that is not one.
    let what = Give::team(
        &team,
        &[Level::Receive],
        vec!["01JQZ0000000000000000000AA".to_string()],
    );
    let refused = give(&pool, &ring, &org, steward, &what).await;
    assert!(
        matches!(refused, Err(AuthorityError::Stale(_))),
        "{refused:?}"
    );

    give(
        &pool,
        &ring,
        &org,
        steward,
        &Give::team(&team, &[Level::Receive], vec![act]),
    )
    .await
    .unwrap();
    staff(&pool, &ring, &org, &team, by_lead, add, &later).await;
    staff(
        &pool,
        &ring,
        &org,
        &team,
        (steward, teams::BY_STEWARD),
        add,
        &by_steward,
    )
    .await;

    let receive = levels(&[Level::Receive]);
    let nothing = BTreeSet::new();
    for (who, expected, label) in [
        (&shown, &receive, "on the signed list"),
        (&by_steward, &receive, "added by a Steward"),
        (&unshown, &nothing, "not on the list"),
        (&later, &nothing, "added by a lead later"),
    ] {
        assert_eq!(
            &holds(&pool, &ring, &org, who).await.unwrap(),
            expected,
            "{label}"
        );
    }

    let list = run!(&pool, &ring, org.id, steward.account, |tx, auth| {
        purchase_grants::list(&tx, &auth)
    })
    .unwrap();
    let covered: BTreeMap<&str, bool> = list[0]
        .members
        .iter()
        .map(|m| (m.account.as_str(), m.covered))
        .collect();
    assert!(covered[shown.account.to_string().as_str()]);
    assert!(!covered[later.account.to_string().as_str()]);

    // Removed and added again by the lead is a new act, on no list.
    unstaff(&pool, &ring, &org, &team, by_lead, &shown, &shown_added).await;
    staff(&pool, &ring, &org, &team, by_lead, add, &shown).await;
    assert_eq!(holds(&pool, &ring, &org, &shown).await.unwrap(), nothing);
}

// ---------------------------------------------------------------------------
// Two acts at once
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_access_prepared_before_an_empty_set_and_committed_at_the_same_moment_is_refused() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 2).await;
    let (first, second) = (&org.stewards[0], &org.stewards[1]);
    let who = a_member(&pool, &ring, &org, "subject").await;
    let watcher = support::superuser_client_on_test_database().await;

    let mut client = pool.get().await.unwrap();
    let (tx, ctx, tenant_key) = acting(&mut client, &ring, org.id, first.account).await;
    let watch = EpochWatch::new();
    let auth = Authority {
        ring: &ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let fpr = authority::key_fingerprint(&first.key.public_key());
    let prepared = purchase_grants::propose(
        &tx,
        &auth,
        &Give::person(&who, &[Level::Edit]).request(),
        &fpr,
    )
    .await
    .expect("an edit access is prepared");
    let signature = first.key.sign(&prepared.bytes);
    let pid = support::backend_pid(&tx).await;

    // The other Steward's empty set: written, and not yet committed.
    let mut other_client = pool.get().await.unwrap();
    let (other_tx, other_ctx, other_key) =
        acting(&mut other_client, &ring, org.id, second.account).await;
    let other_watch = EpochWatch::new();
    let other_auth = Authority {
        ring: &ring,
        ctx: &other_ctx,
        tenant_key: &other_key,
        watch: &other_watch,
    };
    let other_fpr = authority::key_fingerprint(&second.key.public_key());
    let empty = purchase_grants::propose(
        &other_tx,
        &other_auth,
        &Give::person(&who, &[]).request(),
        &other_fpr,
    )
    .await
    .expect("the empty set is prepared");
    let other_signature = second.key.sign(&empty.bytes);
    purchase_grants::commit(&other_tx, &other_auth, &empty, &other_signature)
        .await
        .expect("the empty set is written");

    let holder = support::backend_pid(&other_tx).await;
    let (answer, ()) = tokio::join!(
        purchase_grants::commit(&tx, &auth, &prepared, &signature),
        async {
            support::waits_on_a_lock(&watcher, pid, holder).await;
            other_tx.commit().await.expect("the empty set commits");
        }
    );
    assert!(
        matches!(answer, Err(AuthorityError::Stale(_))),
        "{answer:?}"
    );
    tx.rollback().await.unwrap();
    assert!(holds(&pool, &ring, &org, &who).await.unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Duplicates, states and caps
// ---------------------------------------------------------------------------

fn po(number: &str) -> Header {
    Header {
        po_number: number.to_string(),
        ..Header::default()
    }
}

fn a_line(description: &str) -> LineText {
    LineText {
        description: description.to_string(),
        quantity: 1,
        ..LineText::default()
    }
}

fn clash_with<T: std::fmt::Debug>(answer: Result<T, PurchaseError>, what: Clash, id: &str) {
    match answer {
        Err(PurchaseError::Clash { what: w, id: i }) => assert_eq!((w, i.as_str()), (what, id)),
        other => panic!("expected a clash, got {other:?}"),
    }
}

async fn a_supplier(pool: &Pool, ring: &KeyRing, org: &Org, name: &str) -> String {
    run!(pool, ring, org.id, org.stewards[0].account, |tx, auth| {
        purchases::create_supplier(&tx, &auth, name)
    })
    .expect("a supplier")
    .body
    .id
}

/// Create a purchase as the Steward; answers its id.
async fn a_purchase(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    supplier: &str,
    number: &str,
) -> Result<String, PurchaseError> {
    run!(pool, ring, org.id, org.stewards[0].account, |tx, auth| {
        purchases::create(&tx, &auth, supplier, &po(number))
    })
    .map(|a| a.body.seen().id.clone())
}

#[tokio::test]
async fn one_supplier_takes_a_po_number_once_however_it_is_typed() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = org.stewards[0].account;
    let north = a_supplier(&pool, &ring, &org, "North Made Up Supplies").await;
    let south = a_supplier(&pool, &ring, &org, "South Made Up Supplies").await;

    let first = a_purchase(&pool, &ring, &org, &north, "PS-104")
        .await
        .unwrap();
    for spelling in ["ps 104", "Ps.104", " PS104 ", "\u{ff30}\u{ff33}-104"] {
        let again = a_purchase(&pool, &ring, &org, &north, spelling).await;
        clash_with(again, Clash::PoNumber, &first);
    }
    // Another supplier's numbers are its own; no number, or punctuation, is never a duplicate.
    let theirs = a_purchase(&pool, &ring, &org, &south, "PS-104")
        .await
        .unwrap();
    for none in ["", "", "--", "--", "/"] {
        a_purchase(&pool, &ring, &org, &north, none).await.unwrap();
    }

    // Moving a purchase to a supplier that holds its number, or renumbering into one, clashes.
    let moved = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::change(&tx, &auth, &theirs, 1, &north, &po("PS-104"))
    });
    clash_with(moved, Clash::PoNumber, &first);
    let other = a_purchase(&pool, &ring, &org, &north, "PS-200")
        .await
        .unwrap();
    let renumbered = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::change(&tx, &auth, &other, 1, &north, &po("ps104"))
    });
    clash_with(renumbered, Clash::PoNumber, &first);

    // A closed purchase keeps its number; a voided one gives it up.
    run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &first, 1, Turn::Close)
    })
    .unwrap();
    clash_with(
        a_purchase(&pool, &ring, &org, &north, "PS-104").await,
        Clash::PoNumber,
        &first,
    );
    run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &first, 2, Turn::Void)
    })
    .unwrap();
    a_purchase(&pool, &ring, &org, &north, "PS-104")
        .await
        .unwrap();
}

#[tokio::test]
async fn two_saves_of_one_po_number_at_the_same_moment_make_one_purchase() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 2).await;
    let supplier = a_supplier(&pool, &ring, &org, "Made Up Supplies").await;
    // The organisation's purchases key and first purchase exist before the race.
    a_purchase(&pool, &ring, &org, &supplier, "PS-1")
        .await
        .unwrap();
    let watcher = support::superuser_client_on_test_database().await;

    let mut client = pool.get().await.unwrap();
    let (tx, ctx, tenant_key) = acting(&mut client, &ring, org.id, org.stewards[0].account).await;
    let watch = EpochWatch::new();
    let auth = Authority {
        ring: &ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    let held = purchases::create(&tx, &auth, &supplier, &po("PS-104"))
        .await
        .expect("the first save, not yet committed");
    let held = held.body.seen().id.clone();

    let mut other_client = pool.get().await.unwrap();
    let (other_tx, other_ctx, other_key) =
        acting(&mut other_client, &ring, org.id, org.stewards[1].account).await;
    let other_watch = EpochWatch::new();
    let other_auth = Authority {
        ring: &ring,
        ctx: &other_ctx,
        tenant_key: &other_key,
        watch: &other_watch,
    };
    let pid = support::backend_pid(&other_tx).await;
    let holder = support::backend_pid(&tx).await;
    let number = po("ps 104");
    let (second, ()) = tokio::join!(
        purchases::create(&other_tx, &other_auth, &supplier, &number),
        async {
            support::waits_on_a_lock(&watcher, pid, holder).await;
            tx.commit().await.expect("the first commits");
        }
    );
    clash_with(second, Clash::PoNumber, &held);
    other_tx.rollback().await.unwrap();
}

#[tokio::test]
async fn a_supplier_name_is_one_supplier_and_a_rename_finds_the_clash() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = org.stewards[0].account;
    let first = a_supplier(&pool, &ring, &org, "Made-Up Supplies").await;
    let second = a_supplier(&pool, &ring, &org, "Other Supplies").await;
    let again = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::create_supplier(&tx, &auth, "MADE UP SUPPLIES")
    });
    clash_with(again, Clash::Supplier, &first);
    let renamed = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::rename_supplier(&tx, &auth, &second, 1, "made up supplies.")
    });
    clash_with(renamed, Clash::Supplier, &first);
    let punctuation = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::create_supplier(&tx, &auth, "--")
    });
    assert!(
        matches!(punctuation, Err(PurchaseError::Invalid(_))),
        "{punctuation:?}"
    );
    // Its own name respelt is not a clash, and a stale version is refused.
    run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::rename_supplier(&tx, &auth, &first, 1, "Made Up Supplies")
    })
    .unwrap();
    let stale = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::rename_supplier(&tx, &auth, &first, 1, "Something Else")
    });
    assert!(
        matches!(stale, Err(PurchaseError::Changed { current: 2 })),
        "{stale:?}"
    );
    // Another organisation may have the same name: the hashes are keyed per organisation.
    let elsewhere = an_org(&pool, &ring, 1).await;
    a_supplier(&pool, &ring, &elsewhere, "Made Up Supplies").await;
    let hashes: i64 = support::superuser_client_on_test_database()
        .await
        .query_one(
            "SELECT count(DISTINCT name_hash) FROM purchase_suppliers \
              WHERE organisation_id = ANY($1) AND id <> $2",
            &[&vec![org.id.to_string(), elsewhere.id.to_string()], &second],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(hashes, 2);
}

#[tokio::test]
async fn a_voided_purchase_takes_no_change_but_emptying_its_contact_line() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = org.stewards[0].account;
    let supplier = a_supplier(&pool, &ring, &org, "Made Up Supplies").await;
    let header = Header {
        po_number: "PS-104".to_string(),
        deliver_to: "Made Up Depot".to_string(),
        contact: "Ask at the desk".to_string(),
    };
    let made = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::create(&tx, &auth, &supplier, &header)
    })
    .unwrap();
    let id = made.body.seen().id.clone();
    let added = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::add_line(&tx, &auth, &id, 1, &a_line("Made up switch"))
    })
    .unwrap();
    let line = added.body.seen().lines[0].id.clone();
    let price = Price {
        amount: "1".to_string(),
        currency: "XTS".to_string(),
    };

    // A stale version is refused, on either side.
    let stale = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::add_line(&tx, &auth, &id, 1, &a_line("Another"))
    });
    assert!(matches!(stale, Err(PurchaseError::Changed { current: 2 })));
    let stale = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::set_price(&tx, &auth, &id, &line, 7, &price)
    });
    assert!(matches!(stale, Err(PurchaseError::Changed { current: 0 })));

    let refused = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &id, 2, Turn::Reopen)
    });
    assert!(matches!(refused, Err(PurchaseError::State(_))));
    run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &id, 2, Turn::Close)
    })
    .unwrap();
    let refused = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::add_line(&tx, &auth, &id, 3, &a_line("Late"))
    });
    assert!(matches!(refused, Err(PurchaseError::State(_))));
    run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &id, 3, Turn::Reopen)
    })
    .unwrap();
    run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &id, 4, Turn::Void)
    })
    .unwrap();

    for turn in [Turn::Close, Turn::Reopen, Turn::Void] {
        let refused = run!(&pool, &ring, org.id, steward, |tx, auth| {
            purchases::turn(&tx, &auth, &id, 5, turn)
        });
        assert!(matches!(refused, Err(PurchaseError::State(_))), "{turn:?}");
    }
    let refused = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::change_line(&tx, &auth, &id, &line, 5, &a_line("Changed"))
    });
    assert!(matches!(refused, Err(PurchaseError::State(_))));
    let refused = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::set_price(&tx, &auth, &id, &line, 0, &price)
    });
    assert!(matches!(refused, Err(PurchaseError::State(_))));
    let mut emptied = header.clone();
    emptied.contact.clear();
    let mut more = emptied.clone();
    more.deliver_to.clear();
    let refused = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::change(&tx, &auth, &id, 5, &supplier, &more)
    });
    assert!(matches!(refused, Err(PurchaseError::State(_))));
    let after = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::change(&tx, &auth, &id, 5, &supplier, &emptied)
    })
    .unwrap();
    assert_eq!(after.body.seen().header, emptied);
    assert_eq!(after.body.seen().state, purchases::State::Voided);
}

#[tokio::test]
async fn the_501st_line_is_refused() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = org.stewards[0].account;
    let supplier = a_supplier(&pool, &ring, &org, "Made Up Supplies").await;
    let id = a_purchase(&pool, &ring, &org, &supplier, "").await.unwrap();
    // Filler rows: the cap counts rows and opens none of them.
    support::superuser_client_on_test_database()
        .await
        .execute(
            "INSERT INTO purchase_lines \
                 (organisation_id, id, purchase_id, created_by, updated_by, key_epoch, nonce, \
                  ciphertext) \
             SELECT $1, 'filler-' || lpad(n::text, 19, '0'), $2, 'x', 'x', 1, \
                    '\\x000000000000000000000000', '\\x00' \
               FROM generate_series(1, 500) n",
            &[&org.id.to_string(), &id],
        )
        .await
        .unwrap();
    let refused = run!(&pool, &ring, org.id, steward, |tx, auth| {
        purchases::add_line(&tx, &auth, &id, 1, &a_line("One too many"))
    });
    assert!(
        matches!(refused, Err(PurchaseError::Full(_))),
        "{refused:?}"
    );
}

// ---------------------------------------------------------------------------
// Text, what is stored, and what leaves
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_password_in_any_typed_field_is_refused_and_not_echoed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &org.stewards[0]).await;
    let f = seed(&editor, &org).await;
    let secret = "password Harbour-Winter-2026!";

    let purchase = |field: &str| {
        let mut body = vec![("supplier", s(&f.supplier))];
        body.push(match field {
            "poNumber" => ("poNumber", s(secret)),
            "deliverTo" => ("deliverTo", s(secret)),
            _ => ("contact", s(secret)),
        });
        obj(&body)
    };
    let line = |field: &str| {
        let mut m = BTreeMap::from([
            ("ifVersion".to_string(), n(2)),
            ("description".to_string(), s("Made up switch")),
            ("quantity".to_string(), n(1)),
        ]);
        m.insert(field.to_string(), s(secret));
        Json::Obj(m)
    };
    let mut tries = vec![
        (
            format!("{}/purchase-suppliers", f.base),
            obj(&[("name", s(secret))]),
        ),
        (
            format!("{}/purchase-suppliers/{}/rename", f.base, f.supplier),
            obj(&[("name", s(secret)), ("ifVersion", n(1))]),
        ),
    ];
    for field in ["poNumber", "deliverTo", "contact"] {
        tries.push((format!("{}/purchases", f.base), purchase(field)));
    }
    for field in ["part", "model", "description", "useAt", "note"] {
        tries.push((format!("{}/lines", f.purchase_path()), line(field)));
    }
    for (path, body) in tries {
        let (status, answer) = editor.post(&path, body.clone()).await;
        let answer = String::from_utf8_lossy(&answer);
        assert_eq!(status, "422", "{path} {body:?}: {answer}");
        assert!(!answer.contains("Harbour"), "{answer}");
    }
}

#[tokio::test]
async fn what_a_person_typed_is_stored_sealed_and_the_chain_records_ids_only() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = &org.stewards[0];
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, steward).await;
    let base = format!("/organisations/{}", org.id);
    let supplier = editor
        .made(
            &format!("{base}/purchase-suppliers"),
            obj(&[("name", s("Zqv-Seeded Supplier"))]),
        )
        .await;
    let supplier = text_at(&supplier, &["supplier", "id"]);
    let made = editor
        .made(
            &format!("{base}/purchases"),
            obj(&[
                ("supplier", s(&supplier)),
                ("poNumber", s("Zqv-Seeded-PO")),
                ("deliverTo", s("Zqv-Seeded depot")),
                ("contact", s("Zqv-Seeded desk")),
            ]),
        )
        .await;
    let purchase = text_at(&made, &["purchase", "id"]);
    let made = editor
        .made(
            &format!("{base}/purchases/{purchase}/lines"),
            obj(&[
                ("ifVersion", n(1)),
                ("part", s("Zqv-Seeded-part")),
                ("model", s("Zqv-Seeded-model")),
                ("description", s("Zqv-Seeded description")),
                ("useAt", s("Zqv-Seeded room")),
                ("note", s("Zqv-Seeded note")),
                ("quantity", n(2)),
            ]),
        )
        .await;
    let line = text_at(&made, &["purchase", "lines", "0", "id"]);
    editor
        .made(
            &format!("{base}/purchases/{purchase}/lines/{line}/price"),
            obj(&[
                ("ifPriceVersion", n(0)),
                ("amount", s("918273645.5")),
                ("currency", s("XTS")),
            ]),
        )
        .await;

    // Every row of every table, as text: bytea columns read as hex, so both forms are sought.
    let su = support::superuser_client_on_test_database().await;
    let tables = su
        .query(
            "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public'",
            &[],
        )
        .await
        .unwrap();
    for table in &tables {
        let table: String = table.get(0);
        for seeded in ["Zqv-Seeded", "zqvseeded", "918273645"] {
            let found: i64 = su
                .query_one(
                    &format!(
                        "SELECT count(*) FROM \"{table}\" t \
                          WHERE t::text ILIKE '%' || $1 || '%' OR t::text ILIKE '%' || $2 || '%'"
                    ),
                    &[&seeded, &hex(seeded)],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(found, 0, "{seeded} in {table}");
        }
    }

    let entries = run!(&pool, &ring, org.id, steward.account, |tx, auth| {
        chains::recent_org_entries(&tx, &ring, auth.ctx, &[EntryType::PurchaseChanged], 20)
    })
    .unwrap();
    assert_eq!(entries.len(), 4, "supplier, purchase, line, price");
    for entry in &entries {
        let text = String::from_utf8_lossy(&entry.metadata).to_lowercase();
        for word in ["zqv", "918273645", "xts", "price", "amount"] {
            assert!(!text.contains(word), "{word}: {text}");
        }
    }
}

#[tokio::test]
async fn the_app_role_cannot_delete_a_purchase_row_and_every_key_names_the_organisation() {
    let _pool = support::migrated_pool().await;
    let su = support::superuser_client_on_test_database().await;
    let tables = [
        "purchase_keys",
        "purchase_suppliers",
        "purchases",
        "purchase_lines",
        "purchase_prices",
        "purchase_grants",
    ];
    for table in tables {
        let row = su
            .query_one(
                "SELECT relrowsecurity, relforcerowsecurity, \
                        has_table_privilege('fathom_app', oid, 'DELETE'), \
                        has_table_privilege('fathom_app', oid, 'TRUNCATE'), \
                        has_table_privilege('fathom_app', oid, 'UPDATE') \
                   FROM pg_class WHERE oid = to_regclass($1)",
                &[&table],
            )
            .await
            .unwrap();
        let held: Vec<bool> = (0..5).map(|i| row.get(i)).collect();
        assert_eq!(held, [true, true, false, false, false], "{table}");
        // Every primary key, unique index and foreign key includes the organisation.
        let without: i64 = su
            .query_one(
                "SELECT (SELECT count(*) FROM pg_index i \
                          WHERE i.indrelid = to_regclass($1) AND i.indisunique \
                            AND NOT EXISTS (SELECT 1 FROM pg_attribute a \
                                 WHERE a.attrelid = i.indrelid \
                                   AND a.attnum = ANY(i.indkey) \
                                   AND a.attname = 'organisation_id')) \
                      + (SELECT count(*) FROM pg_constraint c \
                          WHERE c.conrelid = to_regclass($1) AND c.contype = 'f' \
                            AND NOT EXISTS (SELECT 1 FROM pg_attribute a \
                                 WHERE a.attrelid = c.conrelid \
                                   AND a.attnum = ANY(c.conkey) \
                                   AND a.attname = 'organisation_id'))",
                &[&table],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(without, 0, "{table}");
    }
    let any_grant_column: i64 = su
        .query_one(
            "SELECT count(*) FROM information_schema.column_privileges \
              WHERE grantee = 'fathom_app' AND table_name = 'purchase_grants' \
                AND privilege_type = 'UPDATE'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(any_grant_column, 0);
}

/// Decision 6 by the source: no AI reading, view link, mail or shipped log names a purchase.
#[test]
fn no_ai_reading_view_link_mail_or_shipped_log_code_names_a_purchase() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut looked_at = 0;
    for file in files {
        let name = file.to_string_lossy().replace('\\', "/");
        let name = name.rsplit_once("/src/").expect("under src").1;
        if !["ai", "mcp", "view_link", "mail", "log_ship"]
            .iter()
            .any(|p| name.starts_with(p) || name.starts_with(&format!("design_api/{p}")))
        {
            continue;
        }
        looked_at += 1;
        let source = std::fs::read_to_string(&file).unwrap().to_lowercase();
        for word in ["purchase_", "purchases::", "purchasegrant"] {
            assert!(!source.contains(word), "{name} names {word}");
        }
    }
    assert!(looked_at >= 8, "only {looked_at} files looked at");
}

// ---------------------------------------------------------------------------
// The authority head
// ---------------------------------------------------------------------------

#[tokio::test]
async fn with_no_purchase_grant_the_heads_digest_is_what_it_was_and_a_grant_changes_it() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let org = an_org(&pool, &ring, 1).await;
    let steward = &org.stewards[0];
    let who = a_member(&pool, &ring, &org, "subject").await;
    a_team(&pool, &ring, &org).await;
    let su = support::superuser_client_on_test_database().await;
    let organisation = org.id.to_string();
    let row_key = authority::row_key(&chain::chain_key(
        &Key32::from_bytes(support::SITE_CHAIN_MASTER),
        ChainRef::Org {
            organisation: &organisation,
        },
        chains::CHAIN_KEY_EPOCH,
    ));

    // The head's digest over the tables that existed before, from their stored seals.
    let digest = |with_purchases: bool| {
        let (su, organisation, row_key) = (&su, &organisation, &row_key);
        async move {
            let mut tables = vec!["scope_grants", "team_acts"];
            if with_purchases {
                tables.push("purchase_grants");
            }
            let mut state = Vec::new();
            for table in tables {
                for row in su
                    .query(
                        &format!("SELECT id, row_seal FROM {table} WHERE organisation_id = $1"),
                        &[organisation],
                    )
                    .await
                    .unwrap()
                {
                    let id: String = row.get(0);
                    let seal: Vec<u8> = row.get(1);
                    state.push((format!("{table}/{id}"), <[u8; 32]>::try_from(seal).unwrap()));
                }
            }
            let head = su
                .query_one(
                    "SELECT auth_epoch, live_digest FROM organisation_auth_head \
                      WHERE organisation_id = $1",
                    &[organisation],
                )
                .await
                .unwrap();
            let stored: Vec<u8> = head.get(1);
            (
                authority::live_digest(row_key, organisation, head.get(0), &state).to_vec(),
                stored,
            )
        }
    };

    let (computed, stored) = digest(false).await;
    assert_eq!(computed, stored, "no purchase grant: the digest as before");
    give(
        &pool,
        &ring,
        &org,
        steward,
        &Give::person(&who, &[Level::Read]),
    )
    .await
    .unwrap();
    let (without, stored) = digest(false).await;
    assert_ne!(without, stored, "a grant is in the digest");
    let (with, stored) = digest(true).await;
    assert_eq!(with, stored);
}
