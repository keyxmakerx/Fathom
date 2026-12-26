//! What the Purchases tests share: organisations, people and teams made through the real paths,
//! and a signed-in browser against the real router.

#![allow(dead_code)]

use crate::support;
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

use deadpool_postgres::Pool;

use fathom_canon::Json;
use fathom_server::api::{
    HEADER_COUNTER, HEADER_NONCE, HEADER_SESSION, HEADER_SIGNATURE, HEADER_TIMESTAMP, HEADER_TOKEN,
};
use fathom_server::authority::{self, Capability, SoftwareKey};
use fathom_server::chains;
use fathom_server::client_address::ClientAddress;
use fathom_server::crypto::{now_unix, Key32};
use fathom_server::design_api::{self, DesignApiState};
use fathom_server::grants::{self, Authority, AuthorityError, EpochWatch};
use fathom_server::keys::{self, DataKey, KeyRing};
use fathom_server::purchase_access::{self, Need};
use fathom_server::purchase_grants::{self, GrantRequest, Level, Sort};
use fathom_server::repo::{self, AccountId, OrganisationId, ScopeId};
use fathom_server::sessions::{self, SessionStore, SignInLimits};
use fathom_server::teams::{self, NewTeam, TeamActRequest};

pub const MASTER: [u8; 32] = [21; 32];

pub fn ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::from_keys(
        Key32::from_bytes(MASTER),
        Key32::from_bytes(support::SITE_CHAIN_MASTER),
    ))
}

pub fn unique(prefix: &str) -> String {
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

pub struct Person {
    pub account: AccountId,
    pub address: String,
    pub key: SoftwareKey,
}

pub struct Org {
    pub id: OrganisationId,
    pub stewards: Vec<Person>,
}

pub async fn an_account(pool: &Pool, name: &str) -> Person {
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

pub async fn acting<'a>(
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
pub async fn an_org(pool: &Pool, ring: &KeyRing, n: usize) -> Org {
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

pub async fn join(pool: &Pool, organisation: OrganisationId, by: &Person, who: &Person) {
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

pub async fn enrol(pool: &Pool, ring: &KeyRing, organisation: OrganisationId, who: &Person) {
    run!(pool, ring, organisation, who.account, |tx, auth| {
        grants::enrol_software_key(&tx, &auth, &who.key.public_key())
    })
    .expect("enrol");
}

/// A member of the organisation, with a key, holding no grant.
pub async fn a_member(pool: &Pool, ring: &KeyRing, org: &Org, name: &str) -> Person {
    let person = an_account(pool, name).await;
    join(pool, org.id, &org.stewards[0], &person).await;
    enrol(pool, ring, org.id, &person).await;
    person
}

pub fn team_request(team: Option<&str>, act: &str, by: &str) -> TeamActRequest {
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
pub async fn team_act(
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

pub async fn a_team(pool: &Pool, ring: &KeyRing, org: &Org) -> String {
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
pub async fn staff(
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
pub async fn unstaff(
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

pub async fn make_lead(pool: &Pool, ring: &KeyRing, org: &Org, team: &str, who: &Person) {
    let mut r = team_request(Some(team), teams::ACT_ROLE_SET, teams::BY_STEWARD);
    r.subject = Some(who.account.to_string());
    r.role = Some(teams::ROLE_LEAD.to_string());
    team_act(pool, ring, org, &org.stewards[0], &r, None).await;
}

// ---------------------------------------------------------------------------
// Purchase grants and access
// ---------------------------------------------------------------------------

pub fn levels(of: &[Level]) -> BTreeSet<Level> {
    of.iter().copied().collect()
}

pub struct Give<'a> {
    pub subject: String,
    pub sort: Sort,
    pub level: &'a [Level],
    pub ends_unix: i64,
    pub covers: Vec<String>,
}

impl<'a> Give<'a> {
    pub fn person(who: &Person, level: &'a [Level]) -> Self {
        Give {
            subject: who.account.to_string(),
            sort: Sort::Person,
            level,
            ends_unix: 0,
            covers: Vec::new(),
        }
    }

    pub fn team(team: &str, level: &'a [Level], covers: Vec<String>) -> Self {
        Give {
            subject: team.to_string(),
            sort: Sort::Team,
            level,
            ends_unix: 0,
            covers,
        }
    }

    pub fn request(&self) -> GrantRequest {
        GrantRequest {
            subject: self.subject.clone(),
            sort: self.sort,
            level: levels(self.level),
            ends_unix: self.ends_unix,
            covers: self.covers.clone(),
        }
    }
}

/// Steward of folder `scope` and of nothing above it. With two root Stewards it takes both: one
/// signs, the other seconds, and until then it gives nothing.
pub async fn folder_steward(pool: &Pool, ring: &KeyRing, org: &Org, scope: ScopeId, who: &Person) {
    let [first, second, ..] = &org.stewards[..] else {
        panic!("a folder Steward's grant takes two Stewards")
    };
    let proposal = run!(pool, ring, org.id, first.account, |tx, auth| {
        async {
            let proposal = grants::propose_grant(
                &tx,
                &auth,
                &grants::GrantRequest {
                    scope: Some(scope),
                    subject: who.account,
                    capability: Capability::Steward,
                    expires_at_unix: now_unix() + 30 * 24 * 3600,
                },
            )
            .await?;
            let signature = first.key.sign(&proposal.bytes);
            let id = grants::sign_grant(&tx, &auth, &proposal, &signature).await?;
            Ok::<_, AuthorityError>((id, proposal.bytes))
        }
    });
    let (grant, bytes) = proposal.expect("a folder grant signed");
    let granter = authority::key_fingerprint(&first.key.public_key());
    let signature = second.key.sign(&authority::second_bytes(&bytes, &granter));
    run!(pool, ring, org.id, second.account, |tx, auth| {
        grants::second_grant(&tx, &auth, &grant, &signature)
    })
    .expect("seconded");
    // It counts now, or a refusal to them would prove nothing.
    run!(pool, ring, org.id, who.account, |tx, auth| {
        grants::authorise_account(&tx, &auth, Some(scope), Capability::Steward)
    })
    .expect("a Steward of the folder");
}

/// Propose, sign with `by`'s key and commit a purchase grant.
pub async fn give(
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
pub async fn holds(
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

pub const TEST_SOURCE_HEADER: &str = "x-fathom-test-source";

pub async fn serve(pool: &Pool, ring: Arc<KeyRing>) -> SocketAddr {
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
        picture_count_budget: fathom_server::picture_count::Budget::STANDARD,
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

pub async fn raw_request(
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

pub fn lp(out: &mut Vec<u8>, field: &[u8]) {
    out.extend_from_slice(&(field.len() as u32).to_le_bytes());
    out.extend_from_slice(field);
}

pub fn read_lp(bytes: &[u8]) -> (&[u8], &[u8]) {
    let len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    (&bytes[4..4 + len], &bytes[4 + len..])
}

pub fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A signed-in person: one session, its requests signed in turn.
pub struct Browser {
    pub addr: SocketAddr,
    pub session: String,
    pub token: Vec<u8>,
    pub key: SoftwareKey,
    pub counter: AtomicI64,
}

pub async fn sign_in(addr: SocketAddr, person: &Person) -> Browser {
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
    pub async fn call(&self, method: &str, path: &str, body: &[u8]) -> (String, Vec<u8>) {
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

    pub async fn get(&self, path: &str) -> (String, Vec<u8>) {
        self.call("GET", path, b"").await
    }

    pub async fn post(&self, path: &str, body: Json) -> (String, Vec<u8>) {
        self.call("POST", path, &body.to_canonical_bytes()).await
    }

    /// A post that must succeed, parsed.
    pub async fn made(&self, path: &str, body: Json) -> Json {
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

pub fn obj(fields: &[(&str, Json)]) -> Json {
    Json::Obj(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}

pub fn s(text: &str) -> Json {
    Json::Str(text.to_string())
}

pub fn n(number: i64) -> Json {
    Json::Int(number)
}

pub fn at<'a>(json: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(json, |j, key| match j {
        Json::Obj(m) => m.get(*key).unwrap_or_else(|| panic!("no {key}")),
        Json::Arr(a) => &a[key.parse::<usize>().expect("an index")],
        _ => panic!("no {key}"),
    })
}

pub fn text_at(json: &Json, path: &[&str]) -> String {
    match at(json, path) {
        Json::Str(s) => s.clone(),
        other => panic!("{path:?} is {other:?}"),
    }
}

/// A supplier, a purchase of it and one line, made through the routes.
pub struct Seeded {
    pub base: String,
    pub supplier: String,
    pub purchase: String,
    pub line: String,
}

pub async fn seed(editor: &Browser, org: &Org) -> Seeded {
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
    pub fn purchase_path(&self) -> String {
        format!("{}/purchases/{}", self.base, self.purchase)
    }

    pub fn price_path(&self) -> String {
        format!("{}/lines/{}/price", self.purchase_path(), self.line)
    }

    pub async fn price(&self, editor: &Browser, if_version: i64, amount: &str) -> Json {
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
