//! Purchases' slips, units and files (ADR-0111 decisions 3, 4 and 8; migrations 0321, 0322)
//! against a real PostgreSQL. Each name is the claim. Every name, number and price here is made
//! up; the photo is `tests/photos` (`SOURCE.md` says where it came from).

mod support;
#[macro_use]
mod purchase_support;

use std::collections::BTreeSet;
use std::sync::Arc;

use deadpool_postgres::Pool;

use fathom_canon::Json;
use fathom_server::chain::EntryType;
use fathom_server::chains;
use fathom_server::grants::{Authority, EpochWatch};
use fathom_server::ids::new_ulid;
use fathom_server::keys::KeyRing;
use fathom_server::purchase_files::{self, Kind};
use fathom_server::purchase_grants::Level;
use fathom_server::purchase_slips::{
    self, Backorder, Delivery, NewUnit, Receive, Start, StartLine, StartUnit, UnitEdit,
};
use fathom_server::purchases::{self, Header, LineText, PurchaseError, Turn};
use fathom_server::repo::{self, ScopeKind};
use fathom_server::teams;

use purchase_support::*;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Two acts at once: the first is held uncommitted until the second waits on it.
macro_rules! race {
    ($pool:expr, $ring:expr, $org:expr, $a:expr, $b:expr,
     |$tx:ident, $auth:ident| $first:expr, $second:expr) => {{
        let watcher = support::superuser_client_on_test_database().await;
        let mut one = $pool.get().await.unwrap();
        let mut two = $pool.get().await.unwrap();
        let (tx_one, ctx_one, key_one) = acting(&mut one, $ring, $org, $a).await;
        let (tx_two, ctx_two, key_two) = acting(&mut two, $ring, $org, $b).await;
        let (watch_one, watch_two) = (EpochWatch::new(), EpochWatch::new());
        let first = {
            let $tx = &tx_one;
            let $auth = Authority {
                ring: $ring,
                ctx: &ctx_one,
                tenant_key: &key_one,
                watch: &watch_one,
            };
            $first.await
        };
        let pid = support::backend_pid(&tx_two).await;
        let holder = support::backend_pid(&tx_one).await;
        let (second, ()) = tokio::join!(
            async {
                let $tx = &tx_two;
                let $auth = Authority {
                    ring: $ring,
                    ctx: &ctx_two,
                    tenant_key: &key_two,
                    watch: &watch_two,
                };
                $second.await
            },
            async {
                support::waits_on_a_lock(&watcher, pid, holder).await;
                tx_one.commit().await.expect("the first commits");
            }
        );
        if second.is_ok() {
            tx_two.commit().await.unwrap();
        } else {
            tx_two.rollback().await.unwrap();
        }
        (first, second)
    }};
}

fn id() -> String {
    new_ulid().to_string()
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    let mut covered = kind.to_vec();
    covered.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for &b in &covered {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    out.extend_from_slice(&covered);
    out.extend_from_slice(&(!crc).to_be_bytes());
    out
}

/// A one-pixel PNG with `comment` in a text chunk.
fn png(comment: &str) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    out.extend(png_chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]));
    out.extend(png_chunk(b"tEXt", format!("Comment\0{comment}").as_bytes()));
    out.extend(png_chunk(
        b"IDAT",
        &[0x78, 1, 1, 2, 0, 0xfd, 0xff, 0, 0, 0, 2, 0, 1],
    ));
    out.extend(png_chunk(b"IEND", &[]));
    out
}

fn pdf(body: &str) -> Vec<u8> {
    format!("%PDF-1.7\n{body}\n%%EOF\n").into_bytes()
}

fn upload_body(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = (name.len() as u32).to_le_bytes().to_vec();
    body.extend_from_slice(name.as_bytes());
    body.extend_from_slice(bytes);
    body
}

async fn upload(
    who: &Browser,
    purchase_path: &str,
    kind: &str,
    name: &str,
    bytes: &[u8],
) -> (String, Vec<u8>) {
    who.call(
        "POST",
        &format!("{purchase_path}/files?kind={kind}"),
        &upload_body(name, bytes),
    )
    .await
}

fn parsed((status, body): (String, Vec<u8>)) -> Json {
    assert_eq!(status, "200", "{}", String::from_utf8_lossy(&body));
    Json::parse_canonical(&body).expect("a canonical answer")
}

async fn read_json(who: &Browser, path: &str) -> Json {
    parsed(who.get(path).await)
}

async fn version(who: &Browser, purchase_path: &str) -> i64 {
    match at(
        &read_json(who, purchase_path).await,
        &["purchase", "version"],
    ) {
        Json::Int(v) => *v,
        other => panic!("{other:?}"),
    }
}

fn int(json: &Json, path: &[&str]) -> i64 {
    match at(json, path) {
        Json::Int(n) => *n,
        other => panic!("{path:?} is {other:?}"),
    }
}

fn unit_list(line: &str, serials: &[&str]) -> Json {
    Json::Arr(
        serials
            .iter()
            .map(|serial| obj(&[("line", s(line)), ("serial", s(serial))]))
            .collect(),
    )
}

fn receive_body(line: &str, number: &str, if_version: i64) -> Json {
    obj(&[
        ("receiveId", s(&id())),
        ("ifVersion", n(if_version)),
        ("number", s(number)),
        ("units", unit_list(line, &["ZZQ2449X0AB"])),
    ])
}

fn start_body(supplier: &str, number: &str) -> Json {
    obj(&[
        ("receiveId", s(&id())),
        ("supplierName", s(supplier)),
        ("number", s(number)),
        (
            "lines",
            Json::Arr(vec![obj(&[("part", s("MU-48P-4X")), ("backorder", n(2))])]),
        ),
        (
            "units",
            Json::Arr(vec![obj(&[("line", n(0)), ("serial", s("FNX26320G7Q2"))])]),
        ),
    ])
}

/// A correction of a slip's number, with nothing said of the delivery.
fn number_body(if_version: i64, number: &str) -> Json {
    obj(&[
        ("ifVersion", n(if_version)),
        ("number", s(number)),
        ("shippedOn", s("")),
        ("receivedOn", s("")),
        ("carrier", s("")),
    ])
}

fn receive(line: &str, number: &str, if_version: i64) -> Receive {
    Receive {
        new_lines: Vec::new(),
        receive_id: id(),
        if_version,
        number: number.to_string(),
        units: vec![NewUnit {
            new_line: None,
            line: line.to_string(),
            serial: String::new(),
        }],
        ..Receive::default()
    }
}

fn start(supplier: &str, number: &str) -> Start {
    Start {
        receive_id: id(),
        supplier_name: supplier.to_string(),
        number: number.to_string(),
        lines: vec![StartLine {
            part: "MU-48P-4X".to_string(),
            ..StartLine::default()
        }],
        units: vec![StartUnit {
            line: 0,
            serial: String::new(),
        }],
        ..Start::default()
    }
}

/// An organisation with a supplier, a purchase and one line, made as its Steward.
struct Stock {
    org: Org,
    supplier: String,
    purchase: String,
    line: String,
}

async fn stock(pool: &Pool, ring: &KeyRing, org: Org) -> Stock {
    let steward = org.stewards[0].account;
    let supplier = run!(pool, ring, org.id, steward, |tx, auth| {
        purchases::create_supplier(&tx, &auth, "Made Up Supplies")
    })
    .unwrap()
    .body
    .id;
    let (purchase, line) = another_purchase(pool, ring, &org, &supplier).await;
    Stock {
        org,
        supplier,
        purchase,
        line,
    }
}

async fn another_purchase(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    supplier: &str,
) -> (String, String) {
    let steward = org.stewards[0].account;
    let purchase = run!(pool, ring, org.id, steward, |tx, auth| {
        purchases::create(&tx, &auth, supplier, &Header::default())
    })
    .unwrap()
    .body
    .seen()
    .id
    .clone();
    let line = LineText {
        part: "MU-48P-4X".to_string(),
        quantity: 6,
        ..LineText::default()
    };
    let view = run!(pool, ring, org.id, steward, |tx, auth| {
        purchases::add_line(&tx, &auth, &purchase, 1, &line)
    })
    .unwrap()
    .body;
    let line = view.seen().lines[0].id.clone();
    (purchase, line)
}

async fn member_with(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    name: &str,
    level: &[Level],
) -> Person {
    let who = a_member(pool, ring, org, name).await;
    give(
        pool,
        ring,
        org,
        &org.stewards[0],
        &Give::person(&who, level),
    )
    .await
    .expect("granted");
    who
}

/// The slip a function call made.
macro_rules! recorded {
    ($pool:expr, $ring:expr, $org:expr, $who:expr, $purchase:expr, $receive:expr) => {{
        let receive = $receive;
        run!($pool, $ring, $org, $who, |tx, auth| {
            purchase_slips::record(&tx, &auth, $purchase, &receive)
        })
        .expect("a slip")
        .body
        .slip
    }};
}

async fn version_of(pool: &Pool, ring: &KeyRing, org: &Org, purchase: &str) -> i64 {
    run!(pool, ring, org.id, org.stewards[0].account, |tx, auth| {
        purchases::read(&tx, &auth, purchase)
    })
    .unwrap()
    .body
    .seen()
    .version
}

/// The slips a question lists.
fn asked<T: std::fmt::Debug>(answer: Result<T, PurchaseError>) -> Vec<String> {
    match answer {
        Err(PurchaseError::Question(found)) => found.into_iter().map(|c| c.slip).collect(),
        other => panic!("expected the question, got {other:?}"),
    }
}

/// The slip a refusal names.
fn already<T: std::fmt::Debug>(answer: Result<T, PurchaseError>) -> String {
    match answer {
        Err(PurchaseError::SlipRecorded(found)) => found.slip,
        other => panic!("expected a recorded slip, got {other:?}"),
    }
}

fn full<T: std::fmt::Debug>(answer: Result<T, PurchaseError>, words: &str) {
    match answer {
        Err(PurchaseError::Full(why)) => assert!(why.contains(words), "{why}"),
        other => panic!("expected full ({words}), got {other:?}"),
    }
}

fn state<T: std::fmt::Debug>(answer: Result<T, PurchaseError>, words: &str) {
    match answer {
        Err(PurchaseError::State(why)) => assert!(why.contains(words), "{why}"),
        other => panic!("expected a refusal ({words}), got {other:?}"),
    }
}

async fn count_of(sql: &str, of: &str) -> i64 {
    support::superuser_client_on_test_database()
        .await
        .query_one(sql, &[&of])
        .await
        .unwrap()
        .get(0)
}

async fn superuser(sql: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> u64 {
    support::superuser_client_on_test_database()
        .await
        .execute(sql, params)
        .await
        .unwrap()
}

// ---------------------------------------------------------------------------
// The table of decision 2.1
// ---------------------------------------------------------------------------

/// What one person may do here.
#[derive(Clone, Copy)]
struct May {
    see: bool,
    prices: bool,
    receive: bool,
    edit: bool,
}

/// Every new route, tried by `who`, against a purchase that holds a slip of the Steward's and
/// one file of each kind.
async fn try_every_route(
    editor: &Browser,
    who: &Browser,
    pool: &Pool,
    ring: &KeyRing,
    f: &Stock,
    may: May,
    label: &str,
) {
    let base = format!("/organisations/{}", f.org.id);
    let (purchase, line) = another_purchase(pool, ring, &f.org, &f.supplier).await;
    let path = format!("{base}/purchases/{purchase}");
    let theirs = editor
        .made(
            &format!("{path}/slips"),
            receive_body(&line, &unique("ST"), version(editor, &path).await),
        )
        .await;
    let theirs = text_at(&theirs, &["received", "slip"]);
    let mut files = Vec::new();
    for (kind, bytes) in [
        ("slip", png("a")),
        ("order", pdf("order")),
        ("slip_priced", png("b")),
    ] {
        let added = parsed(upload(editor, &path, kind, "", &bytes).await);
        files.push(text_at(&added, &["added", "file"]));
    }

    // Reading.
    let code = |allowed: bool| if allowed { "200" } else { "403" };
    for (route, allowed) in [
        (path.clone(), may.see),
        (format!("{path}/slips/{theirs}"), may.see),
        (format!("{path}/files/{}", files[0]), may.see),
        (format!("{path}/files/{}", files[1]), may.prices),
        (format!("{path}/files/{}", files[2]), may.prices),
    ] {
        assert_eq!(
            who.get(&route).await.0,
            code(allowed),
            "{label} GET {route}"
        );
    }

    let at_now = |v: i64| v;
    let now = || async { at_now(version(editor, &path).await) };

    // Recording and starting.
    let (status, answer) = who
        .post(
            &format!("{base}/purchase-slips"),
            start_body(&unique("Typed Supplier"), &unique("SS")),
        )
        .await;
    // A start may be asked about other slips of the last day only when numberless: none here.
    assert_eq!(
        status,
        code(may.receive),
        "{label} start: {}",
        String::from_utf8_lossy(&answer)
    );
    let number = unique("SR");
    let (status, answer) = who
        .post(
            &format!("{path}/slips"),
            receive_body(&line, &number, now().await),
        )
        .await;
    assert_eq!(
        status,
        code(may.receive),
        "{label} record: {}",
        String::from_utf8_lossy(&answer)
    );
    let mine = may.receive.then(|| {
        let answer = Json::parse_canonical(&answer).unwrap();
        text_at(&answer, &["received", "slip"])
    });

    // Files.
    for (kind, bytes, expected) in [
        ("slip", png("c"), code(may.receive)),
        ("slip_priced", png("d"), code(may.receive)),
        (
            "slip",
            pdf("e"),
            match (may.receive, may.edit) {
                (_, true) => "200",
                (true, false) => "422",
                _ => "403",
            },
        ),
        ("order", pdf("f"), code(may.edit)),
        ("order", png("g"), code(may.edit)),
    ] {
        let (status, answer) = upload(who, &path, kind, "", &bytes).await;
        assert_eq!(
            status,
            expected,
            "{label} upload {kind}: {}",
            String::from_utf8_lossy(&answer)
        );
    }

    // Correcting and voiding: their own with Receive, any with Edit.
    let slips = mine
        .iter()
        .map(|slip| (slip.clone(), true))
        .chain([(theirs.clone(), may.edit)]);
    for (slip, allowed) in slips {
        let expected = code(allowed && may.receive);
        let route = format!("{path}/slips/{slip}");
        let (status, _) = who
            .post(
                &format!("{route}/number"),
                number_body(now().await, &unique("SC")),
            )
            .await;
        assert_eq!(status, expected, "{label} correct number of {slip}");
        let (status, _) = who
            .post(
                &format!("{route}/units"),
                obj(&[
                    ("ifVersion", n(now().await)),
                    ("units", unit_list(&line, &["FNX26320G7Q2"])),
                ]),
            )
            .await;
        assert_eq!(status, expected, "{label} correct units of {slip}");
        let (status, _) = who
            .post(
                &format!("{route}/void"),
                obj(&[("ifVersion", n(now().await))]),
            )
            .await;
        assert_eq!(status, expected, "{label} void {slip}");
    }

    // Changing a file's kind and deleting it for good: Edit.
    let (status, _) = who
        .post(
            &format!("{path}/files/{}/kind", files[0]),
            obj(&[("ifRevision", n(1)), ("kind", s("slip_priced"))]),
        )
        .await;
    assert_eq!(status, code(may.edit), "{label} change kind");
    let (status, _) = who
        .post(
            &format!("{path}/files/{}/delete", files[1]),
            obj(&[("ifRevision", n(1))]),
        )
        .await;
    assert_eq!(status, code(may.edit), "{label} delete");
}

#[tokio::test]
async fn each_cell_of_the_access_table_for_slips_and_files_is_allowed_or_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 2).await).await;
    let (org, steward) = (&f.org, &f.org.stewards[0]);

    let receiver = member_with(&pool, &ring, org, "receiver", &[Level::Receive]).await;
    let reader = member_with(&pool, &ring, org, "reader", &[Level::Read]).await;
    let both = member_with(&pool, &ring, org, "both", &[Level::Receive, Level::Read]).await;
    let editor = member_with(&pool, &ring, org, "editor", &[Level::Edit]).await;
    let disabled = member_with(&pool, &ring, org, "disabled", &[Level::Edit]).await;
    let in_team = a_member(&pool, &ring, org, "in-team").await;
    let former = a_member(&pool, &ring, org, "former").await;
    let folder = a_member(&pool, &ring, org, "folder-steward").await;
    let nobody = a_member(&pool, &ring, org, "nobody").await;
    let elsewhere = an_org(&pool, &ring, 1).await;

    let team = a_team(&pool, &ring, org).await;
    let by = (steward, teams::BY_STEWARD);
    let add = teams::ACT_MEMBER_ADD;
    let a = staff(&pool, &ring, org, &team, by, add, &in_team).await;
    let b = staff(&pool, &ring, org, &team, by, add, &former).await;
    give(
        &pool,
        &ring,
        org,
        steward,
        &Give::team(&team, &[Level::Receive], vec![a, b.clone()]),
    )
    .await
    .expect("team granted");
    unstaff(&pool, &ring, org, &team, by, &former, &b).await;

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
    folder_steward(&pool, &ring, org, scope.id, &folder).await;

    let addr = serve(&pool, Arc::clone(&ring)).await;
    let steward_browser = sign_in(addr, steward).await;
    let receive_only = May {
        see: true,
        prices: false,
        receive: true,
        edit: false,
    };
    let read_only = May {
        prices: true,
        receive: false,
        ..receive_only
    };
    let receive_and_read = May {
        prices: true,
        ..receive_only
    };
    let may_edit = May {
        see: true,
        prices: true,
        receive: true,
        edit: true,
    };
    let nothing = May {
        see: false,
        prices: false,
        receive: false,
        edit: false,
    };
    for (who, may, label) in [
        (&receiver, receive_only, "receive"),
        (&in_team, receive_only, "team member"),
        (&reader, read_only, "read"),
        (&both, receive_and_read, "receive and read"),
        (&editor, may_edit, "editor"),
        (&former, nothing, "former team member"),
        (&folder, nothing, "folder Steward"),
        (&nobody, nothing, "member with no grant"),
    ] {
        let browser = sign_in(addr, who).await;
        try_every_route(&steward_browser, &browser, &pool, &ring, &f, may, label).await;
    }

    let base = format!("/organisations/{}", org.id);
    let path = format!("{base}/purchases/{}", f.purchase);
    let disabled_browser = sign_in(addr, &disabled).await;
    superuser(
        "UPDATE accounts SET disabled_at = now() WHERE id = $1",
        &[&disabled.account.to_string()],
    )
    .await;
    let (status, _) = disabled_browser
        .post(&format!("{path}/slips"), receive_body(&f.line, "SD-1", 2))
        .await;
    assert!(status == "401" || status == "403", "{status}");
    let (status, _) = upload(&disabled_browser, &path, "slip", "", &png("x")).await;
    assert!(status == "401" || status == "403", "{status}");

    // Another organisation: the same answer as for one that does not exist.
    let other = sign_in(addr, &elsewhere.stewards[0]).await;
    let nowhere = format!("/organisations/{}/purchases/{}", id(), f.purchase);
    let real = other
        .post(&format!("{path}/slips"), receive_body(&f.line, "SO-1", 2))
        .await;
    let unreal = other
        .post(
            &format!("{nowhere}/slips"),
            receive_body(&f.line, "SO-1", 2),
        )
        .await;
    assert_ne!(real.0, "200");
    assert_eq!(real, unreal);
    assert_eq!(
        upload(&other, &path, "slip", "", &png("x")).await,
        upload(&other, &nowhere, "slip", "", &png("x")).await
    );
    let real = other
        .post(
            &format!("{base}/purchase-slips"),
            start_body("Elsewhere", "SO-2"),
        )
        .await;
    let unreal = other
        .post(
            &format!("/organisations/{}/purchase-slips", id()),
            start_body("Elsewhere", "SO-2"),
        )
        .await;
    assert_ne!(real.0, "200");
    assert_eq!(real, unreal);
}

// ---------------------------------------------------------------------------
// What a receiver is sent
// ---------------------------------------------------------------------------

/// The answer with what differs between two organisations taken out: ids and times.
fn alike(json: &Json) -> Json {
    match json {
        Json::Str(s) if s.len() == 26 && fathom_id::Ulid::decode(s).is_ok() => {
            Json::Str("id".to_string())
        }
        Json::Arr(a) => Json::Arr(a.iter().map(alike).collect()),
        Json::Obj(m) => Json::Obj(
            m.iter()
                .map(|(k, v)| {
                    let timed = [
                        "createdAt",
                        "updatedAt",
                        "addedAt",
                        "deletedAt",
                        "voidedAt",
                        "at",
                    ];
                    let v = match v {
                        Json::Int(_) if timed.contains(&k.as_str()) => Json::Int(0),
                        other => alike(other),
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// One organisation of the pair: its receiver's answers, in order.
struct Side {
    f: Stock,
    receiver: Browser,
    editor: Browser,
    heard: Vec<(String, Vec<u8>)>,
}

impl Side {
    fn path(&self) -> String {
        format!(
            "/organisations/{}/purchases/{}",
            self.f.org.id, self.f.purchase
        )
    }

    fn hear(&mut self, answer: (String, Vec<u8>)) -> Option<Json> {
        let json = Json::parse_canonical(&answer.1).ok();
        self.heard.push(answer);
        json
    }

    async fn get(&mut self, path: &str) -> Option<Json> {
        let answer = self.receiver.get(path).await;
        self.hear(answer)
    }

    async fn post(&mut self, path: &str, body: Json) -> Option<Json> {
        let answer = self.receiver.post(path, body).await;
        self.hear(answer)
    }

    async fn upload(&mut self, kind: &str, bytes: &[u8]) -> Option<Json> {
        let path = self.path();
        let answer = upload(&self.receiver, &path, kind, "My own name", bytes).await;
        self.hear(answer)
    }
}

async fn a_side(pool: &Pool, ring: &Arc<KeyRing>, priced: bool) -> Side {
    let f = stock(pool, ring, an_org(pool, ring, 1).await).await;
    let who = member_with(pool, ring, &f.org, "receiver", &[Level::Receive]).await;
    let addr = serve(pool, Arc::clone(ring)).await;
    let receiver = sign_in(addr, &who).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let side = Side {
        f,
        receiver,
        editor,
        heard: Vec::new(),
    };
    if priced {
        let path = side.path();
        side.editor
            .made(
                &format!("{path}/lines/{}/price", side.f.line),
                obj(&[
                    ("ifPriceVersion", n(0)),
                    ("amount", s("7531.25")),
                    ("currency", s("XTS")),
                ]),
            )
            .await;
        for (kind, name, bytes) in [
            ("order", "ORDERSECRET quote", pdf("ORDERSECRET 7531.25 XTS")),
            ("order", "ORDERSECRET scan", png("ORDERSECRET")),
            ("slip_priced", "ORDERSECRET slip", png("ORDERSECRET")),
        ] {
            parsed(upload(&side.editor, &path, kind, name, &bytes).await);
        }
    }
    side
}

async fn a_receivers_day(side: &mut Side) {
    let path = side.path();
    let base = format!("/organisations/{}", side.f.org.id);
    let line = side.f.line.clone();
    side.get(&format!("{base}/purchases")).await;
    side.get(&format!("{base}/purchase-suppliers")).await;
    side.get(&path).await;

    let first = receive_body(&line, "RS-1", 2);
    let made = side
        .post(&format!("{path}/slips"), first.clone())
        .await
        .unwrap();
    let slip = text_at(&made, &["received", "slip"]);
    // The same receive again, and the same number as another receive.
    side.post(&format!("{path}/slips"), first).await;
    side.post(&format!("{path}/slips"), receive_body(&line, "rs 1", 3))
        .await;
    side.get(&format!("{path}/slips/{slip}")).await;

    let photo = png("a photo");
    let added = side.upload("slip", &photo).await.unwrap();
    let file = text_at(&added, &["added", "file"]);
    side.upload("slip_priced", &photo).await;
    side.upload("slip", &pdf("a pdf")).await;
    side.upload("order", &photo).await;
    side.get(&format!("{path}/files/{file}")).await;
    // A file they may not have, and one that is not there, read the same.
    let hidden = run_hidden(side).await;
    side.get(&format!("{path}/files/{hidden}")).await;

    let version = |json: &Json| int(json, &["purchase", "version"]);
    let now = side.get(&path).await.unwrap();
    let made = side
        .post(
            &format!("{path}/slips/{slip}/number"),
            number_body(version(&now), "RS-2"),
        )
        .await
        .unwrap();
    let made = side
        .post(
            &format!("{path}/slips/{slip}/units"),
            obj(&[
                ("ifVersion", n(version(&made))),
                ("units", unit_list(&line, &["A1", "A2"])),
            ]),
        )
        .await
        .unwrap();
    let made = side
        .post(
            &format!("{path}/slips/{slip}/void"),
            obj(&[("ifVersion", n(version(&made)))]),
        )
        .await
        .unwrap();
    // No number: asked about the last day's slips.
    side.post(
        &format!("{path}/slips"),
        receive_body(&line, "", version(&made)),
    )
    .await;
    side.post(
        &format!("{base}/purchase-slips"),
        start_body("Typed Supplier", "RS-9"),
    )
    .await;
    side.post(
        &format!("{path}/files/{file}/kind"),
        obj(&[("ifRevision", n(1)), ("kind", s("order"))]),
    )
    .await;
    side.post(
        &format!("{path}/files/{file}/delete"),
        obj(&[("ifRevision", n(1))]),
    )
    .await;

    // Filling their own totals: the day's allowance, the organisation's, then the purchase's.
    set_size(&file, 500 * 1024 * 1024).await;
    side.upload("slip", &photo).await;
    set_size(&file, 2 * 1024 * 1024 * 1024).await;
    side.upload("slip", &photo).await;
    set_size(&file, 100).await;
    // One slip file is kept so far, so 49 more fill the purchase and the next is refused.
    for _ in 0..50 {
        side.upload("slip", &photo).await;
    }
    side.get(&path).await;
}

async fn set_size(file: &str, bytes: i64) {
    superuser(
        "UPDATE purchase_files SET size_bytes = $2 WHERE id = $1",
        &[&file, &bytes],
    )
    .await;
}

/// An order file's id where there is one, and an id of nothing where there is not.
async fn run_hidden(side: &Side) -> String {
    let answer = read_json(&side.editor, &side.path()).await;
    match at(&answer, &["purchase", "files"]) {
        Json::Arr(files) => files
            .iter()
            .find(|f| text_at(f, &["kind"]) == "order")
            .map_or_else(id, |f| text_at(f, &["id"])),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_receivers_bytes_are_the_same_with_and_without_order_files_and_prices() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let mut bare = a_side(&pool, &ring, false).await;
    let mut priced = a_side(&pool, &ring, true).await;
    a_receivers_day(&mut bare).await;
    a_receivers_day(&mut priced).await;

    assert_eq!(bare.heard.len(), priced.heard.len());
    for (i, (a, b)) in bare.heard.iter().zip(&priced.heard).enumerate() {
        assert_eq!(a.0, b.0, "answer {i}: {}", String::from_utf8_lossy(&b.1));
        let read = |bytes: &[u8]| Json::parse_canonical(bytes).ok().map(|j| alike(&j));
        match (read(&a.1), read(&b.1)) {
            (Some(a), Some(b)) => assert_eq!(a, b, "answer {i}"),
            _ => assert_eq!(a.1, b.1, "answer {i}"),
        }
    }
    for (i, (_, body)) in priced.heard.iter().enumerate() {
        let text = String::from_utf8_lossy(body);
        for sign in [
            // Quoted: an id or a time can hold either by chance.
            "\"7531",
            "\"XTS",
            "ORDERSECRET",
            "slip_priced",
            "\"price",
            "priced",
            "Priced",
            "Order file",
            "\"kind\"",
            "\"revision\"",
        ] {
            assert!(!text.contains(sign), "answer {i} holds {sign}: {text}");
        }
    }
    // The allowances filled: the day's, the organisation's and the purchase's were all met.
    let said = |words: &str| {
        priced
            .heard
            .iter()
            .filter(|(_, b)| String::from_utf8_lossy(b).contains(words))
            .count()
    };
    assert_eq!(said("500 MB in a day"), 1);
    assert_eq!(said("the space for slip files is full"), 1);
    assert_eq!(said("up to 50 slip files"), 1);
    // And an order file can still be added after.
    let path = priced.path();
    parsed(upload(&priced.editor, &path, "order", "", &pdf("after")).await);
}

// ---------------------------------------------------------------------------
// Two people at once, and duplicates
// ---------------------------------------------------------------------------

#[tokio::test]
async fn one_phone_retrying_makes_one_slip_and_the_id_takes_no_other_contents() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let base = format!("/organisations/{}", f.org.id);
    let path = format!("{base}/purchases/{}", f.purchase);

    for (route, body, field) in [
        (
            format!("{path}/slips"),
            receive_body(&f.line, "PS-104", 2),
            "number",
        ),
        (
            format!("{base}/purchase-slips"),
            start_body("Typed Supplier", "PS-104"),
            "supplierName",
        ),
    ] {
        // "PS-104" is already recorded under another name by the second turn: asked, and shown.
        let mut body = body;
        let first = editor.post(&route, body.clone()).await;
        let first = if first.0 == "409" {
            let question = Json::parse_canonical(&first.1).unwrap();
            let shown = text_at(&question, &["question", "0", "slip"]);
            if let Json::Obj(m) = &mut body {
                m.insert("shown".to_string(), Json::Arr(vec![s(&shown)]));
            }
            editor.post(&route, body.clone()).await
        } else {
            first
        };
        assert_eq!(first.0, "200", "{}", String::from_utf8_lossy(&first.1));
        assert_eq!(editor.post(&route, body.clone()).await, first, "a retry");
        if let Json::Obj(m) = &mut body {
            m.insert(field.to_string(), s("Something else"));
        }
        let (status, answer) = editor.post(&route, body).await;
        assert_eq!(status, "409");
        assert!(String::from_utf8_lossy(&answer).contains("already used"));
    }
    let slips = count_of(
        "SELECT count(*) FROM purchase_slips WHERE organisation_id = $1",
        &f.org.id.to_string(),
    )
    .await;
    assert_eq!(slips, 2);
}

#[tokio::test]
async fn two_phones_at_the_same_moment_record_one_slip_on_a_known_purchase() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 2).await).await;
    let (a, b) = (f.org.stewards[0].account, f.org.stewards[1].account);
    // The purchases key exists before the race: a slip has been recorded already.
    recorded!(
        &pool,
        &ring,
        f.org.id,
        a,
        &f.purchase,
        receive(&f.line, "PS-1", 2)
    );
    let (one, two) = (receive(&f.line, "PS-104", 3), receive(&f.line, "ps 104", 3));
    let (first, second) = race!(
        &pool,
        &ring,
        f.org.id,
        a,
        b,
        |tx, auth| purchase_slips::record(tx, &auth, &f.purchase, &one),
        purchase_slips::record(tx, &auth, &f.purchase, &two)
    );
    assert_eq!(already(second), first.unwrap().body.slip);
}

#[tokio::test]
async fn two_phones_at_the_same_moment_start_one_purchase_from_one_slip() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 2).await).await;
    let (a, b) = (f.org.stewards[0].account, f.org.stewards[1].account);
    recorded!(
        &pool,
        &ring,
        f.org.id,
        a,
        &f.purchase,
        receive(&f.line, "PS-1", 2)
    );
    let (one, two) = (
        start("Typed Supplier", "PS-104"),
        start("TYPED  supplier.", "ps 104"),
    );
    let (first, second) = race!(
        &pool,
        &ring,
        f.org.id,
        a,
        b,
        |tx, auth| purchase_slips::start_from_slip(tx, &auth, &one),
        purchase_slips::start_from_slip(tx, &auth, &two)
    );
    assert_eq!(already(second), first.unwrap().body.slip);
    let waiting = count_of(
        "SELECT count(*) FROM purchases WHERE organisation_id = $1 AND supplier_id IS NULL",
        &f.org.id.to_string(),
    )
    .await;
    assert_eq!(waiting, 1);
}

#[tokio::test]
async fn a_differently_typed_supplier_is_asked_about_and_again_when_a_slip_lands_between() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let known = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-104", 2)
    );

    let mut mine = start("Made Up Supply Co", "PS-104");
    let ask = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &mine)
    });
    assert_eq!(asked(ask), std::slice::from_ref(&known));
    // Before the answer comes back, another lands under a third name.
    let mut third = start("M.U. Supplies", "PS-104");
    third.shown = vec![known.clone()];
    let landed = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &third)
    })
    .unwrap()
    .body
    .slip;
    mine.shown = vec![known.clone()];
    let again = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &mine)
    });
    assert_eq!(asked(again), [landed.clone(), known.clone()]);
    let slips = "SELECT count(*) FROM purchase_slips WHERE organisation_id = $1";
    assert_eq!(count_of(slips, &org.to_string()).await, 2, "nothing saved");
    mine.shown = vec![known, landed];
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &mine)
    })
    .expect("answered, so saved");
}

#[tokio::test]
async fn with_over_twenty_candidates_naming_the_newest_twenty_saves() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let mut made = Vec::new();
    for i in 0..23 {
        let r = receive(&f.line, &format!("PS-{i}"), 2 + i);
        made.push(recorded!(&pool, &ring, org, steward, &f.purchase, r));
    }
    let mut numberless = receive(&f.line, "--", 25);
    let answer = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &numberless)
    });
    let shown = asked(answer);
    let newest: Vec<String> = made.iter().rev().take(20).cloned().collect();
    assert_eq!(shown, newest);
    numberless.shown = shown;
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &numberless)
    })
    .expect("the newest twenty were named");

    // A numbered slip is then asked about the one with no number, and not about the others.
    let next = receive(&f.line, "PS-NEW-77", 26);
    let answer = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &next)
    });
    assert_eq!(asked(answer).len(), 1);
    // One older than a day is not asked about.
    superuser(
        "UPDATE purchase_slips SET created_at = now() - interval '25 hours' \
          WHERE organisation_id = $1",
        &[&org.to_string()],
    )
    .await;
    recorded!(&pool, &ring, org, steward, &f.purchase, next);
}

#[tokio::test]
async fn only_edit_records_a_number_again_and_only_with_a_reason() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let first = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-104", 2)
    );

    let mut again = receive(&f.line, "ps104", 3);
    let refused = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &again)
    });
    match refused {
        Err(PurchaseError::SlipRecorded(found)) => {
            assert_eq!(found.slip, first);
            assert_eq!(found.by, steward.to_string());
            assert_eq!(found.number, "PS-104");
            assert_eq!(found.by_name, "steward0");
            assert!(found.at > 0);
        }
        other => panic!("{other:?}"),
    }
    again.reason = "A second delivery".to_string();
    let theirs = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &again)
    });
    assert!(
        matches!(theirs, Err(PurchaseError::Authority(_))),
        "{theirs:?}"
    );
    let slip = recorded!(&pool, &ring, org, steward, &f.purchase, again);
    let detail = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::read(&tx, &auth, None, &f.purchase, &slip)
    })
    .unwrap();
    assert_eq!(detail.body.summary.reason, "A second delivery");
    // A third is still refused, naming the first.
    let third = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &receive(&f.line, "PS-104", 4))
    });
    assert_eq!(already(third), first);
}

#[tokio::test]
async fn a_rename_a_join_and_a_corrected_number_each_find_a_clash() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let known = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-104", 2)
    );

    // Started from a slip under another name: the question, answered "no".
    let mut typed = start("Typed Supplier", "PS-104");
    typed.shown = vec![known.clone()];
    let started = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &typed)
    })
    .unwrap()
    .body;
    let (unjoined, slip) = (started.purchase.seen().id.clone(), started.slip);

    // A join to the supplier that holds the number.
    let joined = run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::change(
            &tx,
            &auth,
            &unjoined,
            1,
            &f.supplier,
            &Header::default(),
            "",
        )
    });
    assert_eq!(already(joined), known);

    // A rename of another supplier into the typed name, when it holds the number.
    let other = run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::create_supplier(&tx, &auth, "Other Supplies")
    })
    .unwrap()
    .body
    .id;
    let (on_other, its_line) = another_purchase(&pool, &ring, &f.org, &other).await;
    let mut theirs = receive(&its_line, "PS-104", 2);
    theirs.shown = vec![known.clone(), slip.clone()];
    recorded!(&pool, &ring, org, steward, &on_other, theirs);
    let renamed = run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::rename_supplier(&tx, &auth, &other, 1, "typed supplier")
    });
    assert_eq!(already(renamed), slip);
    // A rename that changes only the case changes nothing to compare.
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::rename_supplier(&tx, &auth, &other, 1, "OTHER SUPPLIES")
    })
    .expect("the same name in another case");

    // A corrected number.
    let next = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-200", 3)
    );
    let corrected = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_number(
            &tx,
            &auth,
            &f.purchase,
            &next,
            4,
            "ps 104",
            &Delivery::default(),
            "",
        )
    });
    assert_eq!(already(corrected), known);
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_number(
            &tx,
            &auth,
            &f.purchase,
            &next,
            4,
            "ps-200",
            &Delivery::default(),
            "",
        )
    })
    .expect("the same number written another way");

    // A join that clashes with nothing is taken, and the typed name goes.
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_number(
            &tx,
            &auth,
            &unjoined,
            &slip,
            1,
            "PS-300",
            &Delivery::default(),
            "",
        )
    })
    .unwrap();
    let view = run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::change(
            &tx,
            &auth,
            &unjoined,
            2,
            &f.supplier,
            &Header::default(),
            "",
        )
    })
    .unwrap()
    .body;
    assert_eq!(view.seen().typed_supplier, None);
    let clash = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &receive(&f.line, "PS-300", 5))
    });
    assert_eq!(already(clash), slip, "compared under the supplier now");
}

#[tokio::test]
async fn a_slip_number_of_punctuation_alone_counts_as_none() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let first = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "--/.", 2)
    );
    let hashless = "SELECT count(*) FROM purchase_slips \
                     WHERE organisation_id = $1 AND number_hash IS NULL";
    assert_eq!(count_of(hashless, &org.to_string()).await, 1);
    let mut second = receive(&f.line, "--/.", 3);
    let answer = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &second)
    });
    assert_eq!(
        asked(answer),
        std::slice::from_ref(&first),
        "asked, not refused"
    );
    second.shown = vec![first];
    recorded!(&pool, &ring, org, steward, &f.purchase, second);
}

#[tokio::test]
async fn a_voided_slip_or_purchase_no_longer_counts_as_a_duplicate() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let first = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-104", 2)
    );
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::void(&tx, &auth, &f.purchase, &first, 3)
    })
    .unwrap();
    recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-104", 4)
    );
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &f.purchase, 5, Turn::Void)
    })
    .unwrap();
    let (other, line) = another_purchase(&pool, &ring, &f.org, &f.supplier).await;
    recorded!(
        &pool,
        &ring,
        org,
        steward,
        &other,
        receive(&line, "PS-104", 2)
    );
    // A voided purchase takes no slip, and its slips are not changed.
    let late = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &receive(&f.line, "PS-9", 6))
    });
    state(late, "voided");
}

// ---------------------------------------------------------------------------
// Owed, starting from a slip, closing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn owed_is_worked_out_and_a_printed_back_order_that_differs_is_shown() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let line_now = || async {
        run!(&pool, &ring, org, steward, |tx, auth| {
            purchases::read(&tx, &auth, &f.purchase)
        })
        .unwrap()
        .body
        .to_json()
    };
    let mut two = receive(&f.line, "PS-1", 2);
    two.units.push(two.units[0].clone());
    two.backorders = vec![Backorder {
        line: f.line.clone(),
        count: 3,
    }];
    let slip = recorded!(&pool, &ring, org, steward, &f.purchase, two);
    let view = line_now().await;
    let at_line = |view: &Json, key: &str| at(view, &["lines", "0", key]).clone();
    assert_eq!(at_line(&view, "quantity"), n(6));
    assert_eq!(at_line(&view, "received"), n(2));
    assert_eq!(at_line(&view, "owed"), n(4));
    assert_eq!(at_line(&view, "backorder"), n(3));
    assert_eq!(at_line(&view, "backorderDiffers"), Json::Bool(true));
    // Nothing about what is owed is stored.
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::void(&tx, &auth, &f.purchase, &slip, 3)
    })
    .unwrap();
    let view = line_now().await;
    assert_eq!(at_line(&view, "received"), n(0));
    assert_eq!(at_line(&view, "owed"), n(6));
    assert_eq!(at_line(&view, "backorder"), Json::Null);

    // Closing stops new lines and slips, and nothing blocks it.
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &f.purchase, 4, Turn::Close)
    })
    .unwrap();
    let late = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &receive(&f.line, "PS-2", 5))
    });
    state(late, "closed");
}

#[tokio::test]
async fn a_slip_starts_a_purchase_with_no_order_quantity_price_or_po() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let browser = sign_in(addr, &receiver).await;
    let base = format!("/organisations/{}", f.org.id);
    let parts = ["MU-1", "MU-2", "MU-3", "MU-4", "MU-5"];
    let body = obj(&[
        ("receiveId", s(&id())),
        ("supplierName", s("Typed Supplier")),
        ("number", s("PS-104")),
        (
            "lines",
            Json::Arr(parts.iter().map(|p| obj(&[("part", s(p))])).collect()),
        ),
        (
            "units",
            Json::Arr(vec![obj(&[("line", n(2))]), obj(&[("line", n(2))])]),
        ),
    ]);
    let made = browser.made(&format!("{base}/purchase-slips"), body).await;
    let purchase = |key: &str| at(&made, &["received", "purchase", key]).clone();
    assert_eq!(purchase("supplier"), Json::Null);
    assert_eq!(purchase("typedSupplier"), s("Typed Supplier"));
    assert_eq!(purchase("poNumber"), s(""));
    for (i, part) in parts.iter().enumerate() {
        let line = |key: &str| {
            at(
                &made,
                &["received", "purchase", "lines", &i.to_string(), key],
            )
            .clone()
        };
        assert_eq!(line("part"), s(part), "the slip's order");
        assert_eq!(line("quantity"), Json::Null);
        assert_eq!(line("owed"), Json::Null);
        assert_eq!(line("received"), n(if i == 2 { 2 } else { 0 }));
    }
    let list = read_json(&browser, &format!("{base}/purchases")).await;
    assert!(Json::to_canonical_bytes(&list)
        .windows(14)
        .any(|w| w == b"Typed Supplier"));
}

// ---------------------------------------------------------------------------
// Units with a home, an offer or a claim (what part 3 will set)
// ---------------------------------------------------------------------------

/// A design of the organisation and one Unsorted entry on it, made through the real paths.
async fn an_entry(pool: &Pool, ring: &KeyRing, org: &Org) -> (String, String) {
    let steward = org.stewards[0].account;
    let scope = repo::create_scope(
        pool,
        org.id,
        steward,
        None,
        ScopeKind::Network,
        &unique("folder"),
    )
    .await
    .expect("a folder");
    let design = fathom_server::designs::create_design(pool, org.id, steward, scope.id)
        .await
        .expect("a design");
    let entry = run!(pool, ring, org.id, steward, |tx, auth| {
        fathom_server::unsorted::add(&tx, &auth, design, "FNX26320G7Q2", "", None, None)
    })
    .expect("an entry");
    (design.to_string(), entry.id)
}

async fn the_unit(slip: &str) -> String {
    support::superuser_client_on_test_database()
        .await
        .query_one("SELECT id FROM purchase_units WHERE slip_id = $1", &[&slip])
        .await
        .unwrap()
        .get(0)
}

async fn give_a_node_id(org: &Org, design: &str, unit: &str) -> String {
    let node = format!("stock-item:{}", id());
    superuser(
        "INSERT INTO purchase_node_ids (organisation_id, node_id, design_id, unit_id, claimed_by) \
         VALUES ($1, $2, $3, $4, $5)",
        &[
            &org.id.to_string(),
            &node,
            &design,
            &unit,
            &org.stewards[0].account.to_string(),
        ],
    )
    .await;
    node
}

#[tokio::test]
async fn a_slip_with_a_unit_that_has_a_home_cannot_be_voided_nor_can_its_purchase() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let slip = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-1", 2)
    );
    let (design, _) = an_entry(&pool, &ring, &f.org).await;
    let unit = the_unit(&slip).await;
    let node = give_a_node_id(&f.org, &design, &unit).await;
    superuser(
        "UPDATE purchase_units SET home_node = $2 WHERE id = $1",
        &[&unit, &node],
    )
    .await;

    let voided = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::void(&tx, &auth, &f.purchase, &slip, 3)
    });
    state(voided, "placed");
    let voided = run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &f.purchase, 3, Turn::Void)
    });
    state(voided, "placed");
    let corrected = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_units(
            &tx,
            &auth,
            &f.purchase,
            &slip,
            3,
            &[],
            &[Backorder {
                line: f.line.clone(),
                count: 0,
            }],
        )
    });
    state(corrected, "placed, offered or claimed");
    // Closing is not blocked, and touches no unit.
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &f.purchase, 3, Turn::Close)
    })
    .expect("closed");

    // The ids given out are only added to, even by the database's owner.
    let su = support::superuser_client_on_test_database().await;
    for sql in [
        "UPDATE purchase_node_ids SET claimed_by = claimed_by WHERE node_id = $1",
        "DELETE FROM purchase_node_ids WHERE node_id = $1",
    ] {
        let error = su.execute(sql, &[&node]).await.expect_err(sql);
        assert!(format!("{error:?}").contains("append-only"), "{error:?}");
    }
}

#[tokio::test]
async fn voiding_ends_offers_and_claims_and_closes_their_unsorted_entries() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    // One by the slip's own recorder with Receive alone, one with the whole purchase.
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    for (whole, number) in [(false, "PS-1"), (true, "PS-2")] {
        let (purchase, line) = another_purchase(&pool, &ring, &f.org, &f.supplier).await;
        let by = if whole { steward } else { receiver.account };
        let slip = recorded!(&pool, &ring, org, by, &purchase, receive(&line, number, 2));
        let (design, entry) = an_entry(&pool, &ring, &f.org).await;
        let unit = the_unit(&slip).await;
        let node = give_a_node_id(&f.org, &design, &unit).await;
        superuser(
            "UPDATE purchase_units SET offer_entry_id = $2, claim_node = $3, claim_by = $4, \
                    claim_until = now() + interval '15 minutes' WHERE id = $1",
            &[&unit, &entry, &node, &steward.to_string()],
        )
        .await;
        let corrected = run!(&pool, &ring, org, by, |tx, auth| {
            purchase_slips::correct_units(
                &tx,
                &auth,
                &purchase,
                &slip,
                3,
                &[UnitEdit {
                    id: Some(unit.clone()),
                    line: line.clone(),
                    serial: String::new(),
                }],
                &[],
            )
        });
        state(corrected, "placed, offered or claimed");
        if whole {
            run!(&pool, &ring, org, by, |tx, auth| {
                purchases::turn(&tx, &auth, &purchase, 3, Turn::Void)
            })
            .expect("voided");
        } else {
            run!(&pool, &ring, org, by, |tx, auth| {
                purchase_slips::void(&tx, &auth, &purchase, &slip, 3)
            })
            .expect("voided");
        }
        let held = "SELECT count(*) FROM purchase_units WHERE id = $1 \
                     AND offer_entry_id IS NULL AND claim_node IS NULL AND claim_by IS NULL \
                     AND claim_until IS NULL";
        assert_eq!(count_of(held, &unit).await, 1);
        let closed = "SELECT count(*) FROM unsorted_entries \
                       WHERE id = $1 AND state = 'discarded' AND decided_by IS NOT NULL";
        assert_eq!(count_of(closed, &entry).await, 1);
        // The id given out stays.
        let kept = "SELECT count(*) FROM purchase_node_ids WHERE unit_id = $1";
        assert_eq!(count_of(kept, &unit).await, 1);
    }
}

#[tokio::test]
async fn a_lapsed_claim_holds_nothing_and_a_unit_corrected_away_is_marked_not_removed() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let slip = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-1", 2)
    );
    let (design, _) = an_entry(&pool, &ring, &f.org).await;
    let unit = the_unit(&slip).await;
    let node = give_a_node_id(&f.org, &design, &unit).await;
    superuser(
        "UPDATE purchase_units SET claim_node = $2, claim_by = $3, \
                claim_until = now() - interval '1 second' WHERE id = $1",
        &[&unit, &node, &steward.to_string()],
    )
    .await;
    let fresh = [UnitEdit {
        id: None,
        line: f.line.clone(),
        serial: "ZZQ2449X0AB".to_string(),
    }];
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_units(&tx, &auth, &f.purchase, &slip, 3, &fresh, &[])
    })
    .expect("a lapsed claim holds nothing");
    let gone = "SELECT count(*) FROM purchase_units WHERE id = $1 AND removed_at IS NOT NULL \
                 AND claim_node IS NULL";
    assert_eq!(count_of(gone, &unit).await, 1);
    let detail = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::read(&tx, &auth, None, &f.purchase, &slip)
    })
    .unwrap()
    .body;
    assert_eq!(detail.units.len(), 1);
    assert_ne!(detail.units[0].id, unit);
    assert_eq!(detail.units[0].serial, "ZZQ2449X0AB");
    // A unit corrected away is not there to be named again.
    let back = [UnitEdit {
        id: Some(unit),
        line: f.line.clone(),
        serial: String::new(),
    }];
    let answer = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_units(&tx, &auth, &f.purchase, &slip, 4, &back, &[])
    });
    assert!(
        matches!(answer, Err(PurchaseError::Authority(_))),
        "{answer:?}"
    );
}

#[tokio::test]
async fn correcting_a_unit_named_by_its_id_keeps_the_id_and_takes_the_new_words_and_order() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let slip = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        Receive {
            units: ["ZZQ2449X0AA", "ZZQ2449X0AB"]
                .iter()
                .map(|serial| NewUnit {
                    new_line: None,
                    line: f.line.clone(),
                    serial: serial.to_string(),
                })
                .collect(),
            ..receive(&f.line, "PS-1", 2)
        }
    );
    let before = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::read(&tx, &auth, None, &f.purchase, &slip)
    })
    .unwrap()
    .body;
    let (first, second) = (before.units[0].id.clone(), before.units[1].id.clone());
    // The second unit goes to the top with a new serial number.
    let units = [
        UnitEdit {
            id: Some(second.clone()),
            line: f.line.clone(),
            serial: "ZZQ2449X0CD".to_string(),
        },
        UnitEdit {
            id: Some(first.clone()),
            line: f.line.clone(),
            serial: before.units[0].serial.clone(),
        },
    ];
    let version = version_of(&pool, &ring, &f.org, &f.purchase).await;
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_units(&tx, &auth, &f.purchase, &slip, version, &units, &[])
    })
    .expect("corrected");
    let after = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::read(&tx, &auth, None, &f.purchase, &slip)
    })
    .unwrap()
    .body;
    let ids: Vec<&String> = after.units.iter().map(|u| &u.id).collect();
    assert_eq!(ids, [&second, &first]);
    assert_eq!(after.units[0].serial, "ZZQ2449X0CD");
    assert_eq!(after.units[1].serial, before.units[0].serial);
}

// ---------------------------------------------------------------------------
// Caps
// ---------------------------------------------------------------------------

#[tokio::test]
async fn twenty_slip_started_purchases_wait_from_one_person_and_two_hundred_in_all() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 2).await).await;
    let (a, b) = (f.org.stewards[0].account, f.org.stewards[1].account);
    let org = f.org.id;
    let begin = |number: String| start("Typed Supplier", &number);
    for i in 0..19 {
        let mine = begin(format!("PS-{i}"));
        run!(&pool, &ring, org, a, |tx, auth| {
            purchase_slips::start_from_slip(&tx, &auth, &mine)
        })
        .expect("under the cap");
    }
    let (one, two) = (begin("PS-20".to_string()), begin("PS-21".to_string()));
    let (first, second) = race!(
        &pool,
        &ring,
        org,
        a,
        a,
        |tx, auth| purchase_slips::start_from_slip(tx, &auth, &one),
        purchase_slips::start_from_slip(tx, &auth, &two)
    );
    first.expect("the twentieth");
    full(second, "20 purchases started");
    // Another person has their own twenty, up to the organisation's two hundred.
    superuser(
        "INSERT INTO purchases (organisation_id, id, typed_name_hash, created_by, updated_by, \
                                key_epoch, nonce, ciphertext) \
         SELECT organisation_id, '01JQZ' || lpad(i::text, 21, '0'), typed_name_hash, \
                '01JQZ000000000000000000000', updated_by, key_epoch, nonce, ciphertext \
           FROM (SELECT * FROM purchases WHERE organisation_id = $1 AND supplier_id IS NULL \
                  LIMIT 1) one, generate_series(1, 180) i",
        &[&org.to_string()],
    )
    .await;
    // Only a purchase with a slip that is not voided is waiting.
    superuser(
        "INSERT INTO purchase_slips (organisation_id, id, purchase_id, receive_id, \
                                     receive_digest, created_by, updated_by, key_epoch, nonce, \
                                     ciphertext, created_at) \
         SELECT organisation_id, '01JQZ' || lpad(i::text, 21, '0'), \
                '01JQZ' || lpad(i::text, 21, '0'), '01JQZ' || lpad(i::text, 21, '0'), \
                receive_digest, created_by, updated_by, key_epoch, nonce, ciphertext, \
                timestamptz '2000-01-01' \
           FROM (SELECT * FROM purchase_slips WHERE organisation_id = $1 LIMIT 1) one, \
                generate_series(1, 180) i",
        &[&org.to_string()],
    )
    .await;
    let mine = begin("PS-22".to_string());
    let answer = run!(&pool, &ring, org, b, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &mine)
    });
    full(answer, "200 purchases");
}

#[tokio::test]
async fn the_201st_slip_and_the_1001st_unit_are_refused_also_at_the_same_moment() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 2).await).await;
    let (a, b) = (f.org.stewards[0].account, f.org.stewards[1].account);
    let org = f.org.id;
    let mut thousand = receive(&f.line, "PS-BIG", 2);
    thousand.units = vec![thousand.units[0].clone(); 1_001];
    let answer = run!(&pool, &ring, org, a, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &thousand)
    });
    full(answer, "1,000 units");
    thousand.units.truncate(1_000);
    recorded!(&pool, &ring, org, a, &f.purchase, thousand);

    for i in 1..199 {
        let r = receive(&f.line, &format!("PS-{i}"), 2 + i);
        recorded!(&pool, &ring, org, a, &f.purchase, r);
    }
    let now = version_of(&pool, &ring, &f.org, &f.purchase).await;
    let (one, two) = (receive(&f.line, "PS-X", now), receive(&f.line, "PS-Y", now));
    let (first, second) = race!(
        &pool,
        &ring,
        org,
        a,
        b,
        |tx, auth| purchase_slips::record(tx, &auth, &f.purchase, &one),
        purchase_slips::record(tx, &auth, &f.purchase, &two)
    );
    first.expect("the two hundredth");
    match second {
        // The version moved under the second; sent again at the new one, it is over the cap.
        Err(PurchaseError::Changed { current }) => {
            let again = receive(&f.line, "PS-Y", current);
            let answer = run!(&pool, &ring, org, b, |tx, auth| {
                purchase_slips::record(&tx, &auth, &f.purchase, &again)
            });
            full(answer, "200 slips");
        }
        other => full(other, "200 slips"),
    }
}

#[tokio::test]
async fn a_purchase_takes_fifty_slip_files_and_twenty_order_files_also_at_the_same_moment() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 2).await).await;
    let (a, b) = (f.org.stewards[0].account, f.org.stewards[1].account);
    let org = f.org.id;
    let photo = png("x");
    for (kind, cap) in [(Kind::Slip, 50), (Kind::Order, 20), (Kind::SlipPriced, 50)] {
        for _ in 0..cap - 1 {
            run!(&pool, &ring, org, a, |tx, auth| {
                purchase_files::add(&tx, &auth, &f.purchase, kind, "", &photo)
            })
            .expect("under the cap");
        }
        let (first, second) = race!(
            &pool,
            &ring,
            org,
            a,
            b,
            |tx, auth| purchase_files::add(tx, &auth, &f.purchase, kind, "", &photo),
            purchase_files::add(tx, &auth, &f.purchase, kind, "", &photo)
        );
        first.expect("the last one");
        full(second, &format!("up to {cap}"));
    }
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_file_moved_to_another_purchase_or_relabelled_in_the_database_does_not_open() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let (other, _) = another_purchase(&pool, &ring, &f.org, &f.supplier).await;
    let add = |name: &'static str| {
        let (pool, ring, purchase) = (&pool, &ring, &f.purchase);
        async move {
            run!(pool, ring, org, steward, |tx, auth| {
                purchase_files::add(&tx, &auth, purchase, Kind::Order, name, &pdf("secret"))
            })
            .unwrap()
            .body
            .file
            .unwrap()
        }
    };
    let moved = add("Moved").await;
    let relabelled = add("Relabelled").await;
    let read = |who, purchase: &str, file: &str| {
        let (pool, ring) = (&pool, &ring);
        let (purchase, file) = (purchase.to_string(), file.to_string());
        async move {
            run!(pool, ring, org, who, |tx, auth| {
                purchase_files::read(&tx, &auth, &purchase, &file)
            })
        }
    };
    assert_eq!(
        read(steward, &f.purchase, &moved).await.unwrap(),
        pdf("secret")
    );

    superuser(
        "UPDATE purchase_files SET purchase_id = $2 WHERE id = $1",
        &[&moved, &other],
    )
    .await;
    let answer = read(steward, &other, &moved).await;
    assert!(matches!(answer, Err(PurchaseError::Store(_))), "{answer:?}");

    superuser(
        "UPDATE purchase_files SET kind = 'slip' WHERE id = $1",
        &[&relabelled],
    )
    .await;
    let answer = read(receiver.account, &f.purchase, &relabelled).await;
    assert!(matches!(answer, Err(PurchaseError::Store(_))), "{answer:?}");
    // Nor is its name listed: the purchase is refused rather than shown with it.
    let answer = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchases::read(&tx, &auth, &f.purchase)
    });
    assert!(matches!(answer, Err(PurchaseError::Store(_))), "{answer:?}");
}

#[tokio::test]
async fn a_picture_is_cleaned_a_pdf_is_marked_and_delete_for_good_empties_the_bytes() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let path = format!("/organisations/{org}/purchases/{}", f.purchase);
    let photo = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/photos/apple-iphone-5-gps.jpg"
    ))
    .expect("the committed photo");
    let versions = |answer: &Json| {
        (
            int(answer, &["added", "purchase", "version"]),
            int(answer, &["added", "purchase", "priceVersion"]),
        )
    };

    let added = parsed(upload(&editor, &path, "slip", "", &photo).await);
    assert_eq!(versions(&added), (3, 0), "a slip file moves the version");
    let picture = text_at(&added, &["added", "file"]);
    let (status, kept) = editor.get(&format!("{path}/files/{picture}")).await;
    assert_eq!(status, "200");
    assert_eq!(
        kept,
        fathom_server::image_clean::clean(&photo).unwrap().bytes
    );
    assert_ne!(kept, photo);

    let added = parsed(upload(&editor, &path, "order", "PO scan", &pdf("body")).await);
    assert_eq!(
        versions(&added),
        (3, 1),
        "an order file moves the price side"
    );
    let order = text_at(&added, &["added", "file"]);
    let files = |answer: &Json| match at(answer, &["added", "purchase", "files"]) {
        Json::Arr(a) => a.clone(),
        other => panic!("{other:?}"),
    };
    let listed = files(&added);
    assert_eq!(text_at(&listed[0], &["name"]), "Slip photo 1.jpg");
    assert_eq!(at(&listed[0], &["notChecked"]), &Json::Bool(false));
    assert_eq!(text_at(&listed[1], &["name"]), "PO scan.pdf");
    assert_eq!(at(&listed[1], &["notChecked"]), &Json::Bool(true));

    for refused in [
        &b"hostname core-01\n"[..],
        b"<svg xmlns='x'></svg>",
        b"PK\x03\x04",
        b"",
        b"\xff\xd8\xffnot a picture",
    ] {
        let (status, _) = upload(&editor, &path, "slip", "", refused).await;
        assert_eq!(status, "422", "{refused:?}");
    }
    let (status, _) = upload(&editor, &path, "nothing", "", &png("x")).await;
    assert_eq!(status, "400", "no kind is chosen for anyone");
    let mut huge = pdf("x");
    huge.resize(25 * 1024 * 1024 + 1, b' ');
    let (status, _) = upload(&editor, &path, "order", "", &huge).await;
    assert_eq!(status, "422");

    // To priced and back: sealed again each time, and both sides move when `slip` is one end.
    let changed = editor
        .made(
            &format!("{path}/files/{picture}/kind"),
            obj(&[("ifRevision", n(1)), ("kind", s("slip_priced"))]),
        )
        .await;
    assert_eq!(int(&changed, &["purchase", "version"]), 4);
    assert_eq!(int(&changed, &["purchase", "priceVersion"]), 2);
    let (_, again) = editor.get(&format!("{path}/files/{picture}")).await;
    assert_eq!(again, kept);
    let (status, _) = editor
        .post(
            &format!("{path}/files/{picture}/delete"),
            obj(&[("ifRevision", n(1))]),
        )
        .await;
    assert_eq!(status, "409", "it was changed since");

    let body = obj(&[("ifRevision", n(1))]);
    let after = editor
        .made(&format!("{path}/files/{order}/delete"), body.clone())
        .await;
    assert_eq!(int(&after, &["purchase", "priceVersion"]), 3);
    assert_eq!(int(&after, &["purchase", "version"]), 4);
    let again = editor
        .made(&format!("{path}/files/{order}/delete"), body)
        .await;
    assert_eq!(again, after, "asking again changes nothing");
    let (status, answer) = editor.get(&format!("{path}/files/{order}")).await;
    assert_eq!(status, "409");
    assert!(String::from_utf8_lossy(&answer).contains("deleted for good"));
    let emptied = "SELECT octet_length(ciphertext)::bigint FROM purchase_files \
                    WHERE id = $1 AND deleted_by IS NOT NULL AND deleted_at IS NOT NULL";
    assert_eq!(count_of(emptied, &order).await, 0);

    // Each file act's entry: the file's id, kind, revision and a keyed digest, and no name.
    let entries = run!(&pool, &ring, org, steward, |tx, auth| {
        chains::recent_org_entries(&tx, &ring, auth.ctx, &[EntryType::PurchaseChanged], 20)
    })
    .unwrap();
    let mut digests = BTreeSet::new();
    let mut acts = 0;
    for entry in &entries {
        let json = Json::parse_canonical(&entry.metadata).unwrap();
        let Json::Obj(m) = &json else { panic!() };
        if !m.contains_key("file") {
            continue;
        }
        acts += 1;
        for key in ["file", "kind", "revision", "digest"] {
            assert!(m.contains_key(key), "{key}");
        }
        assert_eq!(text_at(&json, &["digest"]).len(), 64);
        digests.insert(text_at(&json, &["digest"]));
        assert!(!String::from_utf8_lossy(&entry.metadata).contains("PO scan"));
    }
    assert_eq!(acts, 4, "two adds, one change of kind, one delete");
    assert_eq!(digests.len(), 3, "the delete's is of the bytes it emptied");
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_password_on_a_slip_or_in_a_file_name_is_refused_and_not_echoed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let base = format!("/organisations/{}", f.org.id);
    let path = format!("{base}/purchases/{}", f.purchase);
    let slip = editor
        .made(&format!("{path}/slips"), receive_body(&f.line, "PS-1", 2))
        .await;
    let slip = text_at(&slip, &["received", "slip"]);
    let bad = "password Harbour-Winter-2026!";

    let with = |mut body: Json, key: &str, value: Json| {
        if let Json::Obj(m) = &mut body {
            m.insert(key.to_string(), value);
        }
        body
    };
    let mut tries = vec![
        (
            format!("{path}/slips"),
            with(receive_body(&f.line, "PS-2", 3), "number", s(bad)),
        ),
        (
            format!("{path}/slips"),
            with(receive_body(&f.line, "PS-2", 3), "reason", s(bad)),
        ),
        (
            format!("{path}/slips"),
            with(
                receive_body(&f.line, "PS-2", 3),
                "units",
                unit_list(&f.line, &[bad]),
            ),
        ),
        (format!("{path}/slips/{slip}/number"), number_body(3, bad)),
        (
            format!("{path}/slips/{slip}/units"),
            obj(&[("ifVersion", n(3)), ("units", unit_list(&f.line, &[bad]))]),
        ),
        (
            format!("{base}/purchase-slips"),
            with(start_body("Typed", "PS-3"), "supplierName", s(bad)),
        ),
    ];
    for field in ["shippedOn", "receivedOn", "carrier"] {
        for (route, body) in [
            (format!("{path}/slips"), receive_body(&f.line, "PS-2", 3)),
            (
                format!("{base}/purchase-slips"),
                start_body("Typed", "PS-3"),
            ),
            (
                format!("{path}/slips/{slip}/number"),
                number_body(3, "PS-4"),
            ),
        ] {
            tries.push((route, with(body, field, s(bad))));
        }
    }
    for field in [
        "part",
        "model",
        "description",
        "note",
        "number",
        "condition",
    ] {
        tries.push((
            format!("{base}/purchase-slips"),
            with(
                start_body("Typed", "PS-3"),
                "lines",
                Json::Arr(vec![obj(&[("part", s("MU-1")), (field, s(bad))])]),
            ),
        ));
    }
    for (route, body) in tries {
        let (status, answer) = editor.post(&route, body.clone()).await;
        let answer = String::from_utf8_lossy(&answer);
        assert_eq!(status, "422", "{route} {body:?}: {answer}");
        assert!(!answer.contains("Harbour"), "{answer}");
    }
    let (status, answer) = upload(&editor, &path, "slip", bad, &png("x")).await;
    let answer = String::from_utf8_lossy(&answer);
    assert_eq!(status, "422", "{answer}");
    assert!(!answer.contains("Harbour"), "{answer}");
}

#[tokio::test]
async fn a_slips_words_and_a_files_name_and_bytes_are_stored_sealed() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let base = format!("/organisations/{}", f.org.id);
    let path = format!("{base}/purchases/{}", f.purchase);
    let body = obj(&[
        ("receiveId", s(&id())),
        ("supplierName", s("Zqv-Seeded Typed")),
        ("number", s("Zqv-Seeded-slip")),
        (
            "lines",
            Json::Arr(vec![obj(&[
                ("part", s("Zqv-Seeded-part")),
                ("note", s("Zqv-Seeded note")),
                ("number", s("Zqv-Seeded-ln")),
            ])]),
        ),
        ("carrier", s("Zqv-Seeded Freight")),
        ("shippedOn", s("2031-07-19")),
        ("receivedOn", s("2031-07-23")),
        (
            "units",
            Json::Arr(vec![obj(&[
                ("line", n(0)),
                ("serial", s("Zqv-Seeded-serial")),
            ])]),
        ),
    ]);
    editor.made(&format!("{base}/purchase-slips"), body).await;
    parsed(
        upload(
            &editor,
            &path,
            "order",
            "Zqv-Seeded name",
            &pdf("Zqv-Seeded bytes"),
        )
        .await,
    );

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
        for seeded in ["Zqv-Seeded", "zqvseeded", "2031-07-19", "2031-07-23"] {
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
}

#[tokio::test]
async fn edit_records_anyway_when_a_corrected_number_or_a_join_finds_the_clash() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let known = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-104", 2)
    );
    let theirs = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-200", 3)
    );
    let why = "Made up: the supplier reused it";

    // Receive alone corrects their own number, but records no number anyway.
    let refused = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::correct_number(
            &tx,
            &auth,
            &f.purchase,
            &theirs,
            4,
            "ps 104",
            &Delivery::default(),
            why,
        )
    });
    assert!(
        matches!(refused, Err(PurchaseError::Authority(_))),
        "{refused:?}"
    );
    let plain = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::correct_number(
            &tx,
            &auth,
            &f.purchase,
            &theirs,
            4,
            "ps 104",
            &Delivery::default(),
            "",
        )
    });
    assert_eq!(already(plain), known);
    let view = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_number(
            &tx,
            &auth,
            &f.purchase,
            &theirs,
            4,
            "ps 104",
            &Delivery::default(),
            why,
        )
    })
    .expect("recorded anyway")
    .body;
    let kept = |view: &purchases::PurchaseView, id: &str| {
        let slip = view.seen().slips.iter().find(|s| s.id == id).unwrap();
        (slip.number.clone(), slip.reason.clone())
    };
    assert_eq!(
        kept(&view, &theirs),
        ("ps 104".to_string(), why.to_string())
    );

    // A join: without a reason it is refused; with one, the joined slip keeps it.
    let mut typed = start("Typed Supplier", "PS-104");
    typed.shown = vec![known.clone(), theirs.clone()];
    let started = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &typed)
    })
    .unwrap()
    .body;
    let (unjoined, slip) = (started.purchase.seen().id.clone(), started.slip);
    let join = |reason: &'static str| {
        let (pool, ring, unjoined, supplier) = (&pool, &ring, &unjoined, &f.supplier);
        async move {
            run!(pool, ring, org, steward, |tx, auth| {
                purchases::change(
                    &tx,
                    &auth,
                    unjoined,
                    1,
                    supplier,
                    &Header::default(),
                    reason,
                )
            })
        }
    };
    assert!(matches!(
        join("").await,
        Err(PurchaseError::SlipRecorded(_))
    ));
    let view = join("Made up: two deliveries, one number")
        .await
        .expect("joined")
        .body;
    assert_eq!(view.seen().typed_supplier, None);
    assert_eq!(
        kept(&view, &slip),
        (
            "PS-104".to_string(),
            "Made up: two deliveries, one number".to_string()
        )
    );
}

#[tokio::test]
async fn a_receiver_records_an_item_not_on_the_order_as_a_line_made_with_the_slip() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let extra = |part: &str, backorder: Option<i64>| StartLine {
        part: part.to_string(),
        backorder,
        ..StartLine::default()
    };
    let on_new = |place: usize| NewUnit {
        line: String::new(),
        new_line: Some(place),
        serial: String::new(),
    };
    let mut r = receive(&f.line, "PS-1", 2);
    r.new_lines = vec![extra("MU-SFP-10", None), extra("MU-PSU-1", Some(3))];
    r.units.extend([on_new(0), on_new(0)]);
    let done = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &r)
    })
    .expect("recorded")
    .body;
    let lines = &done.purchase.seen().lines;
    assert_eq!(lines.len(), 3);
    assert_eq!(
        (lines[1].text.part.as_str(), lines[1].received),
        ("MU-SFP-10", 2)
    );
    assert_eq!(lines[1].text.quantity, 0, "nothing ordered");
    assert_eq!((lines[2].received, lines[2].backorder), (0, Some(3)));
    assert!(matches!(
        done.purchase,
        purchases::PurchaseView::Receiver(_)
    ));

    // Sent again it is the same slip and adds nothing; with other words it is refused.
    let again = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &r)
    })
    .expect("the same answer")
    .body;
    assert_eq!(again.slip, done.slip);
    assert_eq!(again.purchase.seen().lines.len(), 3);
    let mut other = r.clone();
    other.new_lines[0].part = "MU-SFP-25".to_string();
    let reused = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &other)
    });
    assert!(reused.is_err(), "{reused:?}");

    // A new line needs something received or back-ordered on this slip.
    let version = done.purchase.seen().version;
    let mut empty = receive(&f.line, "PS-2", version);
    empty.new_lines = vec![extra("MU-EMPTY", None)];
    let refused = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &empty)
    });
    assert!(
        matches!(refused, Err(PurchaseError::Invalid(_))),
        "{refused:?}"
    );

    // A receiver adds no line any other way.
    let line = LineText {
        part: "MU-OTHER".to_string(),
        quantity: 1,
        ..LineText::default()
    };
    let added = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchases::add_line(&tx, &auth, &f.purchase, version, &line)
    });
    assert!(
        matches!(added, Err(PurchaseError::Authority(_))),
        "{added:?}"
    );

    // Over the wire.
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let browser = sign_in(addr, &receiver).await;
    let body = obj(&[
        ("receiveId", s(&id())),
        ("ifVersion", n(version)),
        ("number", s("PS-3")),
        ("newLines", Json::Arr(vec![obj(&[("part", s("MU-FAN-2"))])])),
        ("units", Json::Arr(vec![obj(&[("newLine", n(0))])])),
    ]);
    let made = browser
        .made(
            &format!("/organisations/{org}/purchases/{}/slips", f.purchase),
            body,
        )
        .await;
    assert_eq!(
        at(&made, &["received", "purchase", "lines", "3", "part"]),
        &s("MU-FAN-2")
    );
    assert_eq!(
        at(&made, &["received", "purchase", "lines", "3", "quantity"]),
        &Json::Null
    );

    // Counted under the 500 lines.
    superuser(
        "INSERT INTO purchase_lines (organisation_id, id, purchase_id, created_by, updated_by, \
                                     key_epoch, nonce, ciphertext) \
         SELECT organisation_id, '01JQZ' || lpad(i::text, 21, '0'), purchase_id, created_by, \
                updated_by, key_epoch, nonce, ciphertext \
           FROM (SELECT * FROM purchase_lines WHERE purchase_id = $1 LIMIT 1) one, \
                generate_series(1, 496) i",
        &[&f.purchase],
    )
    .await;
    let now = run!(&pool, &ring, org, steward, |tx, auth| {
        async {
            let at: i64 = tx
                .query_one(
                    "SELECT version FROM purchases WHERE id = $1",
                    &[&f.purchase],
                )
                .await?
                .get(0);
            let mut over = receive(&f.line, "PS-4", at);
            over.units.clear();
            over.new_lines = vec![extra("MU-OVER", Some(1))];
            purchase_slips::record(&tx, &auth, &f.purchase, &over).await
        }
    });
    full(now, "500 lines");
}

#[tokio::test]
async fn a_voided_slip_started_purchase_stops_counting_as_waiting_24_hours_after_its_last_void() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let begin = |number: String| {
        let (pool, ring) = (&pool, &ring);
        async move {
            let mine = start("Typed Supplier", &number);
            run!(pool, ring, org, steward, |tx, auth| {
                purchase_slips::start_from_slip(&tx, &auth, &mine)
            })
        }
    };
    let waits = "20 purchases started";
    let mut made = Vec::new();
    for i in 0..20 {
        let one = begin(format!("PS-{i}")).await.expect("under the cap").body;
        made.push((one.purchase.seen().id.clone(), one.slip));
    }
    full(begin("PS-20".to_string()).await, waits);

    // Its only slip voided, and another purchase voided whole: both still count.
    let (purchase, slip) = made[0].clone();
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::void(&tx, &auth, &purchase, &slip, 1)
    })
    .expect("voided");
    let whole = made[1].0.clone();
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &whole, 1, Turn::Void)
    })
    .expect("voided");
    full(begin("PS-21".to_string()).await, waits);

    // 23 hours is not enough; past 24 each makes room.
    let slip_voided =
        "UPDATE purchase_slips SET voided_at = voided_at - make_interval(hours => $2) \
                        WHERE purchase_id = $1 AND voided_at IS NOT NULL";
    superuser(slip_voided, &[&purchase, &23i32]).await;
    full(begin("PS-22".to_string()).await, waits);
    superuser(slip_voided, &[&purchase, &2i32]).await;
    begin("PS-23".to_string()).await.expect("room again");
    full(begin("PS-24".to_string()).await, waits);

    let purchase_voided = "UPDATE purchases SET voided_at = voided_at - interval '25 hours' \
                            WHERE id = $1";
    superuser(purchase_voided, &[&whole]).await;
    begin("PS-25".to_string()).await.expect("room again");
    full(begin("PS-26".to_string()).await, waits);

    // The last void is the one that counts. One more is freed, and then the first purchase,
    // whose slip was voided long ago, is voided whole: it takes the place again.
    let (spare, spare_slip) = made[2].clone();
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::void(&tx, &auth, &spare, &spare_slip, 1)
    })
    .expect("voided");
    superuser(slip_voided, &[&spare, &25i32]).await;
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &purchase, 2, Turn::Void)
    })
    .expect("voided");
    full(begin("PS-27".to_string()).await, waits);
}

#[tokio::test]
async fn a_slip_on_a_purchase_that_stopped_waiting_needs_the_room_a_new_one_would() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 2).await).await;
    let (a, b) = (f.org.stewards[0].account, f.org.stewards[1].account);
    let org = f.org.id;
    let mut made = Vec::new();
    for i in 0..20 {
        let mine = start("Typed Supplier", &format!("PS-{i}"));
        let one = run!(&pool, &ring, org, a, |tx, auth| {
            purchase_slips::start_from_slip(&tx, &auth, &mine)
        })
        .expect("under the cap")
        .body;
        let line = one.purchase.seen().lines[0].id.clone();
        made.push((one.purchase.seen().id.clone(), one.slip, line));
    }
    // Two whose only slip was voided a day ago make room for one more, and then there are 19.
    for (purchase, slip, _) in &made[..2] {
        run!(&pool, &ring, org, a, |tx, auth| {
            purchase_slips::void(&tx, &auth, purchase, slip, 1)
        })
        .expect("voided");
        superuser(
            "UPDATE purchase_slips SET voided_at = voided_at - interval '25 hours' \
              WHERE purchase_id = $1 AND voided_at IS NOT NULL",
            &[purchase],
        )
        .await;
    }
    let more = start("Typed Supplier", "PS-20");
    run!(&pool, &ring, org, a, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &more)
    })
    .expect("room again");

    // The first takes the last place, the second is refused, whoever records it: the place is
    // in the twenty of the person who started it.
    let (first, _, line) = &made[0];
    let r = receive(line, "PS-30", version_of(&pool, &ring, &f.org, first).await);
    recorded!(&pool, &ring, org, a, first, r);
    let (second, _, line) = &made[1];
    let now = version_of(&pool, &ring, &f.org, second).await;
    for who in [a, b] {
        let r = receive(line, "PS-31", now);
        let answer = run!(&pool, &ring, org, who, |tx, auth| {
            purchase_slips::record(&tx, &auth, second, &r)
        });
        full(answer, "20 purchases started");
    }
    // One that is already waiting takes no more room, and nor does one with a supplier.
    let now = version_of(&pool, &ring, &f.org, first).await;
    recorded!(
        &pool,
        &ring,
        org,
        b,
        first,
        receive(&made[0].2, "PS-32", now)
    );
    let now = version_of(&pool, &ring, &f.org, &f.purchase).await;
    recorded!(
        &pool,
        &ring,
        org,
        a,
        &f.purchase,
        receive(&f.line, "PS-33", now)
    );
}

/// `count` more removed unit rows like one of `slip`'s, made by its maker now. `tag` keeps
/// their ids apart from another call's. A removed row is counted and never opened.
async fn removed_units(slip: &str, tag: &str, count: i32) {
    superuser(
        "INSERT INTO purchase_units \
             (organisation_id, id, purchase_id, slip_id, line_id, position, created_by, \
              updated_by, removed_by, removed_at, key_epoch, nonce, ciphertext) \
         SELECT organisation_id, '01JQ' || $2::text || lpad(i::text, 21, '0'), purchase_id, \
                slip_id, line_id, position, created_by, updated_by, created_by, \
                clock_timestamp(), key_epoch, nonce, ciphertext \
           FROM (SELECT * FROM purchase_units WHERE slip_id = $1 ORDER BY id LIMIT 1) one, \
                generate_series(1, $3::int) i",
        &[&slip, &tag, &count],
    )
    .await;
}

/// The slip's live units as edits, each kept as it is.
async fn units_of(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    purchase: &str,
    slip: &str,
) -> Vec<UnitEdit> {
    let steward = org.stewards[0].account;
    run!(pool, ring, org.id, steward, |tx, auth| {
        purchase_slips::read(&tx, &auth, None, purchase, slip)
    })
    .unwrap()
    .body
    .units
    .into_iter()
    .map(|u| UnitEdit {
        id: Some(u.id),
        line: u.line,
        serial: u.serial,
    })
    .collect()
}

/// Correct `slip` to `units`, as `who`.
async fn correct(
    pool: &Pool,
    ring: &KeyRing,
    org: &Org,
    who: &Person,
    purchase: &str,
    slip: &str,
    units: &[UnitEdit],
) -> Result<(), PurchaseError> {
    let version = version_of(pool, ring, org, purchase).await;
    run!(pool, ring, org.id, who.account, |tx, auth| {
        purchase_slips::correct_units(&tx, &auth, purchase, slip, version, units, &[])
    })
    .map(|_| ())
}

fn one_more(units: &[UnitEdit]) -> Vec<UnitEdit> {
    let mut more = units.to_vec();
    more.push(UnitEdit {
        id: None,
        line: units[0].line.clone(),
        serial: String::new(),
    });
    more
}

#[tokio::test]
async fn a_slip_keeps_at_most_2000_unit_rows_however_often_it_is_corrected() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = &f.org.stewards[0];
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let slip = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-1", 2)
    );
    // Each correction that swaps the unit for another leaves a row behind.
    for _ in 0..3 {
        let mut swapped = units_of(&pool, &ring, &f.org, &f.purchase, &slip).await;
        swapped[0].id = None;
        correct(
            &pool,
            &ring,
            &f.org,
            &receiver,
            &f.purchase,
            &slip,
            &swapped,
        )
        .await
        .expect("under the cap");
    }
    removed_units(&slip, "A", 2_000 - 1 - 4).await;
    let rows = "SELECT count(*) FROM purchase_units WHERE slip_id = $1";
    assert_eq!(count_of(rows, &slip).await, 1_999);

    let units = units_of(&pool, &ring, &f.org, &f.purchase, &slip).await;
    let more = one_more(&units);
    correct(&pool, &ring, &f.org, &receiver, &f.purchase, &slip, &more)
        .await
        .expect("the two thousandth");
    let units = units_of(&pool, &ring, &f.org, &f.purchase, &slip).await;
    for who in [&receiver, steward] {
        let answer = correct(
            &pool,
            &ring,
            &f.org,
            who,
            &f.purchase,
            &slip,
            &one_more(&units),
        )
        .await;
        full(answer, "2,000 units");
    }
    assert_eq!(count_of(rows, &slip).await, 2_000);
    // What adds no row is still taken.
    correct(
        &pool,
        &ring,
        &f.org,
        &receiver,
        &f.purchase,
        &slip,
        &units[..1],
    )
    .await
    .expect("one fewer");
}

#[tokio::test]
async fn without_edit_one_person_makes_10000_unit_rows_in_24_hours_and_no_more() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = &f.org.stewards[0];
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let other = member_with(&pool, &ring, &f.org, "other", &[Level::Receive]).await;
    // The rows behind the day's count sit on one slip, and the corrections are of another.
    let sink = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-0", 2)
    );
    let slip = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-1", 3)
    );
    removed_units(&sink, "B", 10_000 - 3).await;

    // The ten thousandth, by recording.
    recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-2", 4)
    );
    // Then neither recording, correcting nor starting makes one more.
    let day = "10,000 units in a day";
    let next = receive(&f.line, "PS-3", 5);
    let answer = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::record(&tx, &auth, &f.purchase, &next)
    });
    full(answer, day);
    let units = units_of(&pool, &ring, &f.org, &f.purchase, &slip).await;
    let answer = correct(
        &pool,
        &ring,
        &f.org,
        &receiver,
        &f.purchase,
        &slip,
        &one_more(&units),
    )
    .await;
    full(answer, day);
    let begun = start("Typed Supplier", "PS-4");
    let answer = run!(&pool, &ring, org, receiver.account, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &begun)
    });
    full(answer, day);

    // Someone else's day is their own, and Edit has no such cap.
    for (who, number, version) in [(&other, "PS-5", 5), (steward, "PS-6", 6)] {
        recorded!(
            &pool,
            &ring,
            org,
            who.account,
            &f.purchase,
            receive(&f.line, number, version)
        );
    }
    // A row older than 24 hours no longer counts.
    superuser(
        "UPDATE purchase_units SET created_at = created_at - interval '25 hours' \
          WHERE id = '01JQB' || lpad('1', 21, '0') AND slip_id = $1",
        &[&sink],
    )
    .await;
    correct(
        &pool,
        &ring,
        &f.org,
        &receiver,
        &f.purchase,
        &slip,
        &one_more(&units),
    )
    .await
    .expect("room for one");
}

#[tokio::test]
async fn two_corrections_at_once_cannot_both_take_the_days_last_unit() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let (second_purchase, second_line) = another_purchase(&pool, &ring, &f.org, &f.supplier).await;
    let sink = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-0", 2)
    );
    let one = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-1", 3)
    );
    let two = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &second_purchase,
        receive(&second_line, "PS-2", 2)
    );
    removed_units(&sink, "C", 10_000 - 4).await;
    let first_units = one_more(&units_of(&pool, &ring, &f.org, &f.purchase, &one).await);
    let second_units = one_more(&units_of(&pool, &ring, &f.org, &second_purchase, &two).await);
    // Two purchases, so their own locks do not put the two in line.
    let (first, second) = race!(
        &pool,
        &ring,
        org,
        receiver.account,
        receiver.account,
        |tx, auth| purchase_slips::correct_units(
            tx,
            &auth,
            &f.purchase,
            &one,
            4,
            &first_units,
            &[]
        ),
        purchase_slips::correct_units(tx, &auth, &second_purchase, &two, 3, &second_units, &[])
    );
    first.expect("the ten thousandth");
    full(second, "10,000 units in a day");
}

#[tokio::test]
async fn without_edit_one_person_starts_60_purchases_from_slips_in_24_hours_and_no_more() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = &f.org.stewards[0];
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let begin = |who: repo::AccountId, mine: Start| {
        let (pool, ring) = (&pool, &ring);
        async move {
            run!(pool, ring, org, who, |tx, auth| {
                purchase_slips::start_from_slip(&tx, &auth, &mine)
            })
        }
    };
    let first = start("Typed Supplier", "PS-0");
    begin(receiver.account, first.clone()).await.expect("one");
    // 58 more, each since joined to a supplier, so none is waiting: they count for the day all
    // the same.
    let joined = |tag: &'static str, by: String, count: i32| {
        let (purchase, supplier) = (&f.purchase, &f.supplier);
        async move {
            superuser(
                "INSERT INTO purchases (organisation_id, id, supplier_id, created_by, \
                                        updated_by, key_epoch, nonce, ciphertext, from_slip) \
                 SELECT organisation_id, '01JQ' || $3::text || lpad(i::text, 21, '0'), $2, $4, \
                        $4, key_epoch, nonce, ciphertext, true \
                   FROM purchases, generate_series(1, $5::int) i WHERE id = $1",
                &[purchase, supplier, &tag, &by, &count],
            )
            .await;
        }
    };
    joined("D", receiver.account.to_string(), 58).await;

    // The sixtieth, and at the same moment a sixty-first.
    let (sixtieth, over) = (
        start("Typed Supplier", "PS-1"),
        start("Typed Supplier", "PS-2"),
    );
    let (one, two) = race!(
        &pool,
        &ring,
        org,
        receiver.account,
        receiver.account,
        |tx, auth| purchase_slips::start_from_slip(tx, &auth, &sixtieth),
        purchase_slips::start_from_slip(tx, &auth, &over)
    );
    one.expect("the sixtieth");
    let day = "60 purchases from a slip in a day";
    full(two, day);
    // A retry makes nothing, so it is answered.
    begin(receiver.account, first)
        .await
        .expect("the same answer");

    // Edit has no such cap.
    joined("E", steward.account.to_string(), 60).await;
    begin(steward.account, start("Typed Supplier", "PS-3"))
        .await
        .expect("Edit");

    // One older than 24 hours no longer counts.
    superuser(
        "UPDATE purchases SET created_at = created_at - interval '25 hours' \
          WHERE id = '01JQD' || lpad('1', 21, '0') AND created_by = $1",
        &[&receiver.account.to_string()],
    )
    .await;
    begin(receiver.account, start("Typed Supplier", "PS-4"))
        .await
        .expect("room for one");
    full(
        begin(receiver.account, start("Typed Supplier", "PS-5")).await,
        day,
    );
}

// ---------------------------------------------------------------------------
// Names, deleted files, and what a receiver may send
// ---------------------------------------------------------------------------

fn jpeg() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/photos/apple-iphone-5-gps.jpg"
    ))
    .expect("the committed photo")
}

/// One-pixel pictures, enough for the cleaner.
fn gif() -> Vec<u8> {
    let mut out = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
    out.extend_from_slice(b"\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b");
    out
}

fn webp() -> Vec<u8> {
    let mut chunk = b"VP8L".to_vec();
    chunk.extend_from_slice(&6u32.to_le_bytes());
    chunk.extend_from_slice(&[0x2f, 0, 0, 0, 0, 0]);
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&((chunk.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&chunk);
    out
}

/// The names of the files listed at `path` in an answer.
fn names(answer: &Json, path: &[&str]) -> Vec<String> {
    match at(answer, path) {
        Json::Arr(files) => files.iter().map(|f| text_at(f, &["name"])).collect(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_files_name_ends_in_the_extension_of_what_it_is_whatever_was_typed() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let reader = member_with(&pool, &ring, &f.org, "reader", &[Level::Read]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let theirs = sign_in(addr, &receiver).await;
    let path = format!("/organisations/{org}/purchases/{}", f.purchase);
    let long = "bay ".repeat(30);
    let cut = format!("{}.png", "bay ".repeat(29).trim_end());
    let uploads: [(&str, Vec<u8>, &str); 12] = [
        ("slip.pdf", png("a"), "slip.png"),
        ("Delivery.PDF", pdf("body"), "Delivery.pdf"),
        ("PO scan", pdf("body"), "PO scan.pdf"),
        ("front.jpeg", jpeg(), "front.jpg"),
        ("note.exe", gif(), "note.gif"),
        ("back.png", webp(), "back.webp"),
        ("invoice no. 5", png("b"), "invoice no. 5.png"),
        ("scan.pdf.svg", png("c"), "scan.pdf.png"),
        ("trailing . ", png("d"), "trailing.png"),
        (".pdf", png("e"), "Slip photo 10.png"),
        ("", jpeg(), "Slip photo 11.jpg"),
        (&long, png("f"), &cut),
    ];
    let mut expected = Vec::new();
    for (typed, bytes, stored) in &uploads {
        let (status, answer) = upload(&editor, &path, "slip", typed, bytes).await;
        assert_eq!(
            status,
            "200",
            "{typed}: {}",
            String::from_utf8_lossy(&answer)
        );
        let added = parsed((status, answer));
        expected.push(stored.to_string());
        assert_eq!(
            names(&added, &["added", "purchase", "files"]),
            expected,
            "{typed}"
        );
    }
    // A receiver's own name is not taken; the server's takes the extension too.
    let added = parsed(upload(&theirs, &path, "slip", "mine.pdf", &gif()).await);
    expected.push("Slip photo 13.gif".to_string());
    assert_eq!(names(&added, &["added", "purchase", "files"]), expected);

    // Every answer that names a file, at every level.
    for who in [&editor, &theirs] {
        let answer = read_json(who, &path).await;
        assert_eq!(names(&answer, &["purchase", "files"]), expected);
    }
    let by_reader = sign_in(addr, &reader).await;
    let answer = read_json(&by_reader, &path).await;
    assert_eq!(names(&answer, &["purchase", "files"]), expected);
    let file = text_at(&answer, &["purchase", "files", "0", "id"]);
    let changed = editor
        .made(
            &format!("{path}/files/{file}/kind"),
            obj(&[("ifRevision", n(1)), ("kind", s("order"))]),
        )
        .await;
    assert_eq!(names(&changed, &["purchase", "files"]), expected);
    let gone = editor
        .made(
            &format!("{path}/files/{file}/delete"),
            obj(&[("ifRevision", n(2))]),
        )
        .await;
    assert_eq!(names(&gone, &["purchase", "files"]), expected);
}

#[tokio::test]
async fn a_deleted_file_is_not_listed_to_someone_with_receive_alone_and_no_number_moves() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let reader = member_with(&pool, &ring, &f.org, "reader", &[Level::Read]).await;
    let both = member_with(&pool, &ring, &f.org, "both", &[Level::Receive, Level::Read]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let theirs = sign_in(addr, &receiver).await;
    let path = format!("/organisations/{org}/purchases/{}", f.purchase);
    let file = |answer: Json| text_at(&answer, &["added", "file"]);

    let first = file(parsed(upload(&theirs, &path, "slip", "", &png("a")).await));
    let order = file(parsed(
        upload(&editor, &path, "order", "", &pdf("order")).await,
    ));
    parsed(upload(&theirs, &path, "slip", "", &png("b")).await);
    for gone in [&first, &order] {
        editor
            .made(
                &format!("{path}/files/{gone}/delete"),
                obj(&[("ifRevision", n(1))]),
            )
            .await;
    }
    let listed = read_json(&theirs, &path).await;
    assert_eq!(names(&listed, &["purchase", "files"]), ["Slip photo 2.png"]);
    let after = parsed(upload(&theirs, &path, "slip", "", &png("c")).await);
    assert_eq!(
        names(&after, &["added", "purchase", "files"]),
        ["Slip photo 2.png", "Slip photo 3.png"]
    );
    // Recording a slip answers the same list.
    let line = f.line.clone();
    let made = theirs
        .made(
            &format!("{path}/slips"),
            receive_body(&line, "PS-1", version(&theirs, &path).await),
        )
        .await;
    assert_eq!(
        names(&made, &["received", "purchase", "files"]),
        ["Slip photo 2.png", "Slip photo 3.png"]
    );

    // Read and Edit still see the deleted ones, with who and when.
    for who in [
        &editor,
        &sign_in(addr, &reader).await,
        &sign_in(addr, &both).await,
    ] {
        let answer = read_json(who, &path).await;
        assert_eq!(
            names(&answer, &["purchase", "files"]),
            [
                "Slip photo 1.png",
                "Order file 1.pdf",
                "Slip photo 2.png",
                "Slip photo 3.png"
            ]
        );
        for i in ["0", "1"] {
            assert_eq!(
                text_at(&answer, &["purchase", "files", i, "deletedBy"]),
                f.org.stewards[0].account.to_string()
            );
        }
    }
}

/// "Order file 2" in a receiver's list would say that there are order files.
#[tokio::test]
async fn an_order_file_the_server_named_takes_a_slips_name_when_it_is_moved_to_slip() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let theirs = sign_in(addr, &receiver).await;
    let path = format!("/organisations/{org}/purchases/{}", f.purchase);
    let file = |answer: Json| text_at(&answer, &["added", "file"]);

    parsed(upload(&theirs, &path, "slip", "", &png("a")).await);
    let made = file(parsed(
        upload(&editor, &path, "order", "", &pdf("one")).await,
    ));
    let photo = file(parsed(
        upload(&editor, &path, "order", "", &png("two")).await,
    ));
    let typed = file(parsed(
        upload(
            &editor,
            &path,
            "order",
            "Order file for May.pdf",
            &pdf("three"),
        )
        .await,
    ));
    // By way of `slip_priced`, which receivers never see, the name is still caught.
    for (id, revision, to) in [
        (&made, 1, "slip_priced"),
        (&made, 2, "slip"),
        (&photo, 1, "slip"),
        (&typed, 1, "slip"),
    ] {
        editor
            .made(
                &format!("{path}/files/{id}/kind"),
                obj(&[("ifRevision", n(revision)), ("kind", s(to))]),
            )
            .await;
    }
    parsed(upload(&theirs, &path, "slip", "", &png("b")).await);
    assert_eq!(
        names(&read_json(&theirs, &path).await, &["purchase", "files"]),
        [
            "Slip photo 1.png",
            "Slip file 2.pdf",
            "Slip photo 3.png",
            "Order file for May.pdf",
            "Slip photo 4.png"
        ]
    );
    // The order files' own numbers go on: none is given twice.
    let after = parsed(upload(&editor, &path, "order", "", &pdf("four")).await);
    assert!(
        names(&after, &["added", "purchase", "files"]).contains(&"Order file 4.pdf".to_string())
    );
}

/// `body` with `field` added to the object at `path`.
fn spoiled(body: &Json, path: &[&str], field: &str, value: Json) -> Json {
    let mut out = body.clone();
    let mut here = &mut out;
    for step in path {
        here = match here {
            Json::Obj(m) => m.get_mut(*step).expect("the step"),
            Json::Arr(a) => &mut a[step.parse::<usize>().expect("an index")],
            _ => panic!("no {step}"),
        };
    }
    match here {
        Json::Obj(m) => {
            assert!(m.insert(field.to_string(), value).is_none(), "{field}");
        }
        _ => panic!("not an object"),
    }
    out
}

/// Every object in `body`, as the path to it.
fn objects_in(body: &Json) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let below: Vec<(String, &Json)> = match body {
        Json::Obj(m) => {
            out.push(Vec::new());
            m.iter().map(|(k, v)| (k.clone(), v)).collect()
        }
        Json::Arr(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => Vec::new(),
    };
    for (step, value) in below {
        for mut path in objects_in(value) {
            path.insert(0, step.clone());
            out.push(path);
        }
    }
    out
}

/// What of the organisation's Purchases a refused request must leave alone.
async fn stored(org: &Org) -> Vec<i64> {
    let org = org.id.to_string();
    let mut out = Vec::new();
    for sql in [
        "SELECT count(*) FROM purchases WHERE organisation_id = $1",
        "SELECT coalesce(sum(version + price_version), 0)::bigint FROM purchases \
          WHERE organisation_id = $1",
        "SELECT count(*) FROM purchase_lines WHERE organisation_id = $1",
        "SELECT count(*) FROM purchase_slips WHERE organisation_id = $1",
        "SELECT count(*) FROM purchase_units WHERE organisation_id = $1",
        "SELECT count(*) FROM purchase_prices WHERE organisation_id = $1",
    ] {
        out.push(count_of(sql, &org).await);
    }
    out
}

#[tokio::test]
async fn a_receivers_extra_line_with_a_price_or_an_ordered_quantity_is_refused_not_ignored() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let theirs = sign_in(addr, &receiver).await;
    let slips = format!("/organisations/{org}/purchases/{}/slips", f.purchase);
    let start_path = format!("/organisations/{org}/purchase-slips");
    let extra = obj(&[
        ("receiveId", s(&id())),
        ("ifVersion", n(2)),
        ("number", s("PS-1")),
        ("newLines", Json::Arr(vec![obj(&[("part", s("MU-FAN-2"))])])),
        ("units", Json::Arr(vec![obj(&[("newLine", n(0))])])),
    ]);
    let started = start_body("Typed Supplier", "PS-2");
    let before = stored(&f.org).await;
    for (field, value) in [
        ("price", s("7531")),
        (
            "price",
            obj(&[("amount", s("7531")), ("currency", s("XTS"))]),
        ),
        ("amount", s("7531")),
        ("currency", s("XTS")),
        ("total", s("7531")),
        ("quantity", n(3)),
        ("ordered", n(3)),
        ("quantity", Json::Null),
    ] {
        for (path, body, at) in [
            (&slips, &extra, ["newLines", "0"]),
            (&start_path, &started, ["lines", "0"]),
        ] {
            let sent = spoiled(body, &at, field, value.clone());
            let (status, answer) = theirs.post(path, sent).await;
            assert_eq!(
                status,
                "400",
                "{field} on {path}: {}",
                String::from_utf8_lossy(&answer)
            );
        }
    }
    assert_eq!(stored(&f.org).await, before, "something was saved");
    // Without them, each is taken.
    theirs.made(&slips, extra).await;
    theirs.made(&start_path, started).await;
}

#[tokio::test]
async fn every_slip_body_a_receiver_sends_refuses_a_field_it_does_not_know_at_every_level() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let theirs = sign_in(addr, &receiver).await;
    let base = format!("/organisations/{org}");
    let path = format!("{base}/purchases/{}", f.purchase);
    let mine = recorded!(
        &pool,
        &ring,
        org,
        receiver.account,
        &f.purchase,
        receive(&f.line, "PS-1", 2)
    );
    let back = |line: &str| obj(&[("line", s(line)), ("count", n(1))]);
    let record = obj(&[
        ("receiveId", s(&id())),
        ("ifVersion", n(3)),
        ("number", s("PS-2")),
        ("shippedOn", s("2026-03-02")),
        ("receivedOn", s("2026-03-04")),
        ("carrier", s("Made Up Freight")),
        ("units", unit_list(&f.line, &["ZZQ2449X0AB"])),
        (
            "newLines",
            Json::Arr(vec![obj(&[
                ("part", s("MU-FAN-2")),
                ("number", s("20")),
                ("condition", s("used")),
                ("backorder", n(1)),
            ])]),
        ),
        ("backorders", Json::Arr(vec![back(&f.line)])),
    ]);
    let number = number_body(4, "PS-3");
    let units = obj(&[
        ("ifVersion", n(5)),
        ("units", unit_list(&f.line, &["ZZQ2449X0AC"])),
        ("backorders", Json::Arr(vec![back(&f.line)])),
    ]);
    let void = obj(&[("ifVersion", n(6))]);
    let mut tried = 0;
    for (route, body) in [
        (
            format!("{base}/purchase-slips"),
            start_body("Typed", "PS-9"),
        ),
        (format!("{path}/slips"), record),
        (format!("{path}/slips/{mine}/number"), number),
        (format!("{path}/slips/{mine}/units"), units),
        (format!("{path}/slips/{mine}/void"), void),
    ] {
        let before = stored(&f.org).await;
        for at in objects_in(&body) {
            let at: Vec<&str> = at.iter().map(String::as_str).collect();
            let sent = spoiled(&body, &at, "price", s("7531"));
            let (status, _) = theirs.post(&route, sent).await;
            assert_eq!(status, "400", "{route} at {at:?}");
            tried += 1;
        }
        assert_eq!(stored(&f.org).await, before, "{route} saved something");
        // The same body without it is taken, so it was the field that refused it.
        theirs.made(&route, body).await;
    }
    assert_eq!(tried, 12);
}

#[tokio::test]
async fn only_edit_prices_a_line_a_receiver_added() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let org = f.org.id;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let both = member_with(&pool, &ring, &f.org, "both", &[Level::Receive, Level::Read]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let theirs = sign_in(addr, &receiver).await;
    let path = format!("/organisations/{org}/purchases/{}", f.purchase);
    let made = theirs
        .made(
            &format!("{path}/slips"),
            obj(&[
                ("receiveId", s(&id())),
                ("ifVersion", n(2)),
                ("number", s("PS-1")),
                ("newLines", Json::Arr(vec![obj(&[("part", s("MU-FAN-2"))])])),
                ("units", Json::Arr(vec![obj(&[("newLine", n(0))])])),
            ]),
        )
        .await;
    let line = text_at(&made, &["received", "purchase", "lines", "1", "id"]);
    let price = obj(&[
        ("ifPriceVersion", n(0)),
        ("amount", s("75")),
        ("currency", s("XTS")),
    ]);
    let price_path = format!("{path}/lines/{line}/price");
    for who in [&theirs, &sign_in(addr, &both).await] {
        assert_eq!(who.post(&price_path, price.clone()).await.0, "403");
    }
    let priced = editor.made(&price_path, price).await;
    assert_eq!(
        text_at(&priced, &["purchase", "lines", "1", "price", "amount"]),
        "75"
    );
    let seen = theirs.get(&path).await.1;
    assert!(!String::from_utf8_lossy(&seen).contains("\"price"));
}

#[tokio::test]
async fn a_reason_for_recording_anyway_is_sealed_and_the_chain_holds_only_a_keyed_digest() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let steward = f.org.stewards[0].account;
    let org = f.org.id;
    let known = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-104", 2)
    );
    let why = |n: u8| format!("Made up: Quillfeather reused it, {n}");
    // Recording against the purchase.
    let mut again = receive(&f.line, "PS-104", 3);
    again.reason = why(1);
    recorded!(&pool, &ring, org, steward, &f.purchase, again);
    // Correcting a number.
    let other = recorded!(
        &pool,
        &ring,
        org,
        steward,
        &f.purchase,
        receive(&f.line, "PS-200", 4)
    );
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::correct_number(
            &tx,
            &auth,
            &f.purchase,
            &other,
            5,
            "PS-104",
            &Delivery::default(),
            &why(2),
        )
    })
    .expect("corrected anyway");
    // Starting a purchase under the same supplier name.
    let mut typed = start("Made Up Supplies", "PS-104");
    typed.reason = why(3);
    let shown = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &typed)
    })
    .expect("started anyway");
    // Joining.
    let mut unnamed = start("Typed Supplier", "PS-104");
    let asked_of = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &unnamed)
    });
    unnamed.shown = asked(asked_of);
    let joined = run!(&pool, &ring, org, steward, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &unnamed)
    })
    .expect("started")
    .body
    .purchase
    .seen()
    .id
    .clone();
    let (supplier, reason) = (&f.supplier, why(4));
    run!(&pool, &ring, org, steward, |tx, auth| {
        purchases::change(
            &tx,
            &auth,
            &joined,
            1,
            supplier,
            &Header::default(),
            &reason,
        )
    })
    .expect("joined anyway");
    assert!(!known.is_empty() && !shown.body.slip.is_empty());

    let entries = run!(&pool, &ring, org, steward, |tx, auth| {
        chains::recent_org_entries(
            &tx,
            &ring,
            auth.ctx,
            &[EntryType::PurchaseReceived, EntryType::PurchaseChanged],
            50,
        )
    })
    .unwrap();
    let mut digests = BTreeSet::new();
    let mut with = 0;
    for entry in &entries {
        let text = String::from_utf8_lossy(&entry.metadata);
        assert!(!text.contains("Quillfeather"), "{text}");
        let json = Json::parse_canonical(&entry.metadata).unwrap();
        let Json::Obj(m) = &json else { panic!() };
        if m.contains_key("reasonDigest") {
            with += 1;
            let digest = text_at(&json, &["reasonDigest"]);
            assert_eq!(digest.len(), 64);
            digests.insert(digest);
        }
    }
    assert_eq!((with, digests.len()), (4, 4));
    // Sealed where it is kept.
    for sql in [
        "SELECT count(*) FROM purchase_slips WHERE organisation_id = $1 \
          AND position('Quillfeather'::bytea IN ciphertext) > 0",
        "SELECT count(*) FROM purchases WHERE organisation_id = $1 \
          AND position('Quillfeather'::bytea IN ciphertext) > 0",
    ] {
        assert_eq!(count_of(sql, &org.to_string()).await, 0);
    }
}

// ---------------------------------------------------------------------------
// The order's and the delivery's words, and the list
// ---------------------------------------------------------------------------

fn key_set(json: &Json) -> Vec<&str> {
    match json {
        Json::Obj(m) => m.keys().map(String::as_str).collect(),
        other => panic!("not an object: {other:?}"),
    }
}

/// A line's body with all of its words, as a change sends them.
fn line_body(if_version: i64, quantity: i64, number: &str, use_at: &str) -> Json {
    obj(&[
        ("ifVersion", n(if_version)),
        ("part", s("MU-48P-4X")),
        ("model", s("")),
        ("description", s("")),
        ("quantity", n(quantity)),
        ("useAt", s(use_at)),
        ("note", s("")),
        ("number", s(number)),
        ("condition", s("refurbished")),
    ])
}

fn with_fields(body: &Json, fields: &[(&str, Json)]) -> Json {
    let mut out = body.clone();
    if let Json::Obj(m) = &mut out {
        for (key, value) in fields {
            m.insert(key.to_string(), value.clone());
        }
    }
    out
}

#[tokio::test]
async fn the_order_and_delivery_words_are_answered_and_a_receiver_is_sent_no_total() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let receiver = member_with(&pool, &ring, &f.org, "receiver", &[Level::Receive]).await;
    let reader = member_with(&pool, &ring, &f.org, "reader", &[Level::Read]).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let theirs = sign_in(addr, &receiver).await;
    let reading = sign_in(addr, &reader).await;
    let base = format!("/organisations/{}", f.org.id);

    let made = editor
        .made(
            &format!("{base}/purchases"),
            obj(&[
                ("supplier", s(&f.supplier)),
                ("orderedOn", s("2026-03-01")),
                ("dueOn", s("2028-02-29")),
                ("supplierOrder", s("SO-55120")),
                ("reference", s("Made up job 12")),
            ]),
        )
        .await;
    let purchase = text_at(&made, &["purchase", "id"]);
    let path = format!("{base}/purchases/{purchase}");
    // Numbers have gaps, and one place is on two lines.
    let mut line_ids = Vec::new();
    for (i, (number, place)) in [("10", "Branch A"), ("30", "Branch B"), ("40", "Branch A")]
        .iter()
        .enumerate()
    {
        let made = editor
            .made(
                &format!("{path}/lines"),
                line_body(1 + i as i64, 2, number, place),
            )
            .await;
        line_ids.push(text_at(&made, &["purchase", "lines", &i.to_string(), "id"]));
    }

    let listed = |answer: &Json| -> Json {
        match at(answer, &["purchases"]) {
            Json::Arr(all) => all
                .iter()
                .find(|p| text_at(p, &["id"]) == purchase)
                .expect("listed")
                .clone(),
            other => panic!("{other:?}"),
        }
    };
    let list_of = |who| {
        let (listed, route) = (&listed, format!("{base}/purchases"));
        async move { listed(&read_json(who, &route).await) }
    };

    let before = list_of(&theirs).await;
    assert_eq!(at(&before, &["lastSlip"]), &Json::Null);
    assert_eq!(at(&before, &["owed"]), &n(6));

    // A slip, then its delivery corrected with its number.
    let made = theirs
        .made(
            &format!("{path}/slips"),
            with_fields(
                &receive_body(&line_ids[0], "77310", 4),
                &[
                    ("shippedOn", s("2026-03-09")),
                    ("receivedOn", s("2026-03-10")),
                    ("carrier", s("Made Up Freight")),
                ],
            ),
        )
        .await;
    let slip = text_at(&made, &["received", "slip"]);
    let mine = at(&made, &["received", "purchase", "slips", "0"]);
    assert_eq!(text_at(mine, &["shippedOn"]), "2026-03-09");
    assert_eq!(text_at(mine, &["receivedOn"]), "2026-03-10");
    assert_eq!(text_at(mine, &["carrier"]), "Made Up Freight");
    let corrected = theirs
        .made(
            &format!("{path}/slips/{slip}/number"),
            obj(&[
                ("ifVersion", n(5)),
                ("number", s("77310")),
                ("shippedOn", s("2026-03-08")),
                ("receivedOn", s("2026-03-11")),
                ("carrier", s("Sample Carriers")),
            ]),
        )
        .await;
    assert_eq!(
        text_at(&corrected, &["purchase", "slips", "0", "carrier"]),
        "Sample Carriers"
    );
    // One left out is not one emptied: the whole correction is refused.
    let short = obj(&[("ifVersion", n(6)), ("number", s("77311"))]);
    let (status, _) = theirs
        .post(&format!("{path}/slips/{slip}/number"), short)
        .await;
    assert_eq!(status, "400");
    // Units and back-order corrections, which rewrite the slip, keep its delivery.
    theirs
        .made(
            &format!("{path}/slips/{slip}/units"),
            obj(&[
                ("ifVersion", n(6)),
                (
                    "units",
                    unit_list(&line_ids[0], &["ZZQ2449X0AB", "ZZQ2449X0AC"]),
                ),
            ]),
        )
        .await;

    let detail = read_json(&theirs, &format!("{path}/slips/{slip}")).await;
    assert_eq!(text_at(&detail, &["slip", "shippedOn"]), "2026-03-08");
    assert_eq!(text_at(&detail, &["slip", "receivedOn"]), "2026-03-11");
    assert_eq!(
        key_set(at(&detail, &["slip"])),
        [
            "backorders",
            "carrier",
            "createdAt",
            "createdBy",
            "id",
            "number",
            "offered",
            "placed",
            "purchase",
            "reason",
            "receivedOn",
            "shippedOn",
            "units",
            "updatedAt",
            "updatedBy",
            "voidedAt",
            "voidedBy",
        ]
    );

    // The receiver's purchase: the words, and exactly these keys.
    let view = read_json(&theirs, &path).await;
    let order = at(&view, &["purchase"]);
    assert_eq!(
        key_set(order),
        [
            "contact",
            "createdAt",
            "createdBy",
            "deliverTo",
            "dueOn",
            "files",
            "id",
            "lines",
            "orderedOn",
            "poNumber",
            "reference",
            "slips",
            "state",
            "supplier",
            "supplierOrder",
            "typedSupplier",
            "updatedAt",
            "updatedBy",
            "version",
        ]
    );
    assert_eq!(text_at(order, &["orderedOn"]), "2026-03-01");
    assert_eq!(text_at(order, &["dueOn"]), "2028-02-29");
    assert_eq!(text_at(order, &["supplierOrder"]), "SO-55120");
    assert_eq!(text_at(order, &["reference"]), "Made up job 12");
    assert_eq!(
        key_set(at(order, &["lines", "0"])),
        [
            "backorder",
            "backorderDiffers",
            "condition",
            "description",
            "id",
            "model",
            "note",
            "number",
            "owed",
            "part",
            "quantity",
            "received",
            "useAt",
        ]
    );
    assert_eq!(text_at(order, &["lines", "1", "number"]), "30");
    assert_eq!(text_at(order, &["lines", "1", "condition"]), "refurbished");

    // The list, before and after there are prices.
    const RECEIVERS: [&str; 13] = [
        "createdAt",
        "dueOn",
        "id",
        "lastSlip",
        "lines",
        "owed",
        "poNumber",
        "state",
        "supplier",
        "typedSupplier",
        "updatedAt",
        "useAt",
        "version",
    ];
    let unpriced = list_of(&theirs).await;
    assert_eq!(key_set(&unpriced), RECEIVERS);
    assert_eq!(
        at(&unpriced, &["useAt"]),
        &Json::Arr(vec![s("Branch A"), s("Branch B")])
    );
    assert_eq!(at(&unpriced, &["owed"]), &n(4));
    assert_eq!(at(&unpriced, &["lines"]), &n(3));
    assert_eq!(text_at(&unpriced, &["dueOn"]), "2028-02-29");
    assert_eq!(key_set(at(&unpriced, &["lastSlip"])), ["at", "receivedOn"]);
    assert_eq!(
        text_at(&unpriced, &["lastSlip", "receivedOn"]),
        "2026-03-11"
    );
    assert_eq!(at(&list_of(&reading).await, &["total"]), &Json::Null);

    for (line, amount) in line_ids.iter().zip(["980", "410.5", "0.0025"]) {
        editor
            .made(
                &format!("{path}/lines/{line}/price"),
                obj(&[
                    (
                        "ifPriceVersion",
                        n(match line == &line_ids[0] {
                            true => 0,
                            false => int(
                                &read_json(&editor, &path).await,
                                &["purchase", "priceVersion"],
                            ),
                        }),
                    ),
                    ("amount", s(amount)),
                    ("currency", s("XTS")),
                ]),
            )
            .await;
    }
    assert_eq!(list_of(&theirs).await, unpriced, "no total, and no sign");
    for who in [&reading, &editor] {
        let full = list_of(who).await;
        // 2 x 980 + 2 x 410.5 + 2 x 0.0025
        assert_eq!(text_at(&full, &["total", "amount"]), "2781.005");
        assert_eq!(text_at(&full, &["total", "currency"]), "XTS");
        assert_eq!(key_set(&full).len(), RECEIVERS.len() + 1);
    }

    // Two currencies do not add up.
    editor
        .made(
            &format!("{path}/lines/{}/price", line_ids[2]),
            obj(&[
                ("ifPriceVersion", n(3)),
                ("amount", s("1")),
                ("currency", s("XXX")),
            ]),
        )
        .await;
    assert_eq!(at(&list_of(&reading).await, &["total"]), &Json::Null);

    // A line a slip adds has no ordered quantity: not owed, and no part of the order's total.
    let extra = obj(&[
        ("receiveId", s(&id())),
        (
            "ifVersion",
            n(int(
                &read_json(&theirs, &path).await,
                &["purchase", "version"],
            )),
        ),
        ("number", s("77400")),
        (
            "newLines",
            Json::Arr(vec![obj(&[
                ("part", s("MU-FAN-2")),
                ("number", s("50")),
                ("condition", s("used")),
            ])]),
        ),
        ("units", Json::Arr(vec![obj(&[("newLine", n(0))])])),
    ]);
    let made = theirs.made(&format!("{path}/slips"), extra).await;
    let added = at(&made, &["received", "purchase", "lines", "3"]);
    assert_eq!(text_at(added, &["number"]), "50");
    assert_eq!(text_at(added, &["condition"]), "used");
    editor
        .made(
            &format!("{path}/lines/{}/price", line_ids[2]),
            obj(&[
                ("ifPriceVersion", n(4)),
                ("amount", s("0")),
                ("currency", s("XTS")),
            ]),
        )
        .await;
    let full = list_of(&reading).await;
    assert_eq!(text_at(&full, &["total", "amount"]), "2781");
    assert_eq!(at(&full, &["owed"]), &n(4));
    // The newest slip is the last one, until it is voided.
    assert_eq!(text_at(&full, &["lastSlip", "receivedOn"]), "");
    let now = read_json(&editor, &path).await;
    let newest = text_at(&made, &["received", "slip"]);
    editor
        .made(
            &format!("{path}/slips/{newest}/void"),
            obj(&[("ifVersion", n(int(&now, &["purchase", "version"])))]),
        )
        .await;
    assert_eq!(
        text_at(&list_of(&theirs).await, &["lastSlip", "receivedOn"]),
        "2026-03-11"
    );
}

#[tokio::test]
async fn a_purchase_started_from_a_slip_owes_nothing_known_and_keeps_its_line_words() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let base = format!("/organisations/{}", f.org.id);
    let body = with_fields(
        &start_body("Typed Supplier", "PS-1"),
        &[
            ("receivedOn", s("2026-03-10")),
            (
                "lines",
                Json::Arr(vec![obj(&[
                    ("part", s("MU-1")),
                    ("number", s("10")),
                    ("condition", s("new")),
                ])]),
            ),
        ],
    );
    let made = editor.made(&format!("{base}/purchase-slips"), body).await;
    let started = at(&made, &["received", "purchase"]);
    assert_eq!(text_at(started, &["lines", "0", "number"]), "10");
    assert_eq!(text_at(started, &["lines", "0", "condition"]), "new");
    assert_eq!(
        text_at(started, &["slips", "0", "receivedOn"]),
        "2026-03-10"
    );
    let id = text_at(started, &["id"]);
    let list = read_json(&editor, &format!("{base}/purchases")).await;
    let Json::Arr(all) = at(&list, &["purchases"]) else {
        panic!("a list")
    };
    let entry = all
        .iter()
        .find(|p| text_at(p, &["id"]) == id)
        .expect("listed");
    assert_eq!(at(entry, &["owed"]), &Json::Null);
    assert_eq!(at(entry, &["total"]), &Json::Null);
    assert_eq!(at(entry, &["useAt"]), &Json::Arr(Vec::new()));
}

#[tokio::test]
async fn a_date_is_a_day_there_is_or_empty_and_a_condition_is_one_of_three() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let base = format!("/organisations/{}", f.org.id);
    let path = format!("{base}/purchases/{}", f.purchase);
    let create = |date: &str| obj(&[("supplier", s(&f.supplier)), ("orderedOn", s(date))]);
    for bad in [
        "2026-02-29",
        "2100-02-29",
        "2026-04-31",
        "2026-13-01",
        "2026-00-10",
        "2026-01-00",
        "0000-01-01",
        "2026-4-1",
        "26-04-01",
        "2026/04/01",
        "2026-04-01T00",
        "tomorrow",
    ] {
        // Something answered between the refusals: a session takes only so many in a row.
        read_json(&editor, &path).await;
        let (status, answer) = editor.post(&format!("{base}/purchases"), create(bad)).await;
        assert_eq!(status, "422", "{bad}: {}", String::from_utf8_lossy(&answer));
        for (route, body) in [
            (
                format!("{path}/slips"),
                with_fields(&receive_body(&f.line, "PS-1", 2), &[("shippedOn", s(bad))]),
            ),
            (
                format!("{path}/slips"),
                with_fields(&receive_body(&f.line, "PS-1", 2), &[("receivedOn", s(bad))]),
            ),
        ] {
            let (status, answer) = editor.post(&route, body).await;
            assert_eq!(status, "422", "{bad} {}", String::from_utf8_lossy(&answer));
        }
    }
    for good in ["", "2024-02-29", "2000-02-29", "2026-12-31"] {
        editor
            .made(&format!("{base}/purchases"), create(good))
            .await;
    }
    for bad in ["New", "broken", "as new"] {
        let body = with_fields(&line_body(2, 1, "10", ""), &[("condition", s(bad))]);
        let (status, _) = editor.post(&format!("{path}/lines"), body).await;
        assert_eq!(status, "422", "{bad}");
    }
}

#[tokio::test]
async fn a_retry_with_any_other_delivery_or_line_word_is_refused() {
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let f = stock(&pool, &ring, an_org(&pool, &ring, 1).await).await;
    let addr = serve(&pool, Arc::clone(&ring)).await;
    let editor = sign_in(addr, &f.org.stewards[0]).await;
    let base = format!("/organisations/{}", f.org.id);
    let path = format!("{base}/purchases/{}", f.purchase);
    let line = |number: &str, condition: &str| {
        Json::Arr(vec![obj(&[
            ("part", s("MU-FAN-2")),
            ("number", s(number)),
            ("condition", s(condition)),
            ("backorder", n(1)),
        ])])
    };
    let delivery = [
        ("shippedOn", s("2026-03-09")),
        ("receivedOn", s("2026-03-10")),
        ("carrier", s("Made Up Freight")),
    ];
    let record = with_fields(
        &with_fields(&receive_body(&f.line, "PS-1", 2), &delivery),
        &[("newLines", line("10", "new"))],
    );
    let start = with_fields(
        &with_fields(&start_body("Typed Supplier", "PS-2"), &delivery),
        &[("lines", line("10", "new"))],
    );
    for (route, body, lines) in [
        (format!("{path}/slips"), record, "newLines"),
        (format!("{base}/purchase-slips"), start, "lines"),
    ] {
        let first = editor.post(&route, body.clone()).await;
        assert_eq!(first.0, "200", "{}", String::from_utf8_lossy(&first.1));
        assert_eq!(editor.post(&route, body.clone()).await, first, "a retry");
        for (field, value) in [
            ("shippedOn", s("2026-03-08")),
            ("receivedOn", s("")),
            ("carrier", s("Sample Carriers")),
            (lines, line("20", "new")),
            (lines, line("10", "used")),
        ] {
            let (status, answer) = editor
                .post(&route, with_fields(&body, &[(field, value)]))
                .await;
            let answer = String::from_utf8_lossy(&answer);
            assert_eq!(status, "409", "{route} {field}: {answer}");
            assert!(answer.contains("already used"), "{answer}");
        }
    }
}
