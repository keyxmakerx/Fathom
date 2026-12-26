//! "A warranty is ending" by mail (ADR-0110), against a real PostgreSQL: the daily pass over
//! the estate index, who is told and what the mail says.
//!
//! Every value here is made up. The pass takes its day as an argument, so a test moves through
//! days without waiting for them.

mod support;

use std::sync::Arc;

use deadpool_postgres::Pool;
use fathom_ir::generated::ir_types::{
    CardField, ChassisField, EdgeKind, NodeKind, PowerSupplyField, StockItemField, StockItemState,
};
use fathom_ir::scalar;
use fathom_server::authority::{self, Capability, SoftwareKey};
use fathom_server::chains;
use fathom_server::crypto::{now_unix, Key32};
use fathom_server::designs;
use fathom_server::estate::{self, IndexKeys};
use fathom_server::grants::{self, Authority, EpochWatch, GrantRequest};
use fathom_server::keys::{self, KeyRing};
use fathom_server::mail::message::Message;
use fathom_server::mail::notices;
use fathom_server::mail::outbox::{self, Due};
use fathom_server::mail::people::{self, How, NoticeKind};
use fathom_server::mail::warranty::{self, date_of};
use fathom_server::mail::{self, Mail};
use fathom_server::repo::{self, AccountId, DesignId, OrganisationId, ScopeId, ScopeKind};
use support::drawing::Drawing;

const MASTER: [u8; 32] = [29; 32];
const TAG: &str = "warranty";
const BASE: &str = "https://fathom.example.org";

static DEPLOYMENT: tokio::sync::OnceCell<Pool> = tokio::sync::OnceCell::const_new();
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::from_keys(
        Key32::from_bytes(MASTER),
        Key32::from_bytes(support::SITE_CHAIN_MASTER),
    ))
}

async fn deployment() -> Pool {
    DEPLOYMENT
        .get_or_init(|| async {
            let pool = support::isolated_deployment(TAG).await;
            let client = pool.get().await.expect("connection");
            chains::register_deployment(&**client)
                .await
                .expect("stamp the deployment id");
            mail::install(Arc::new(Mail::new(Some(BASE.into()), mail::tls())));
            pool.clone()
        })
        .await
        .clone()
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

fn today() -> i64 {
    now_unix().div_euclid(86_400)
}

/// A design of `n` spares whose warranties end on `day`.
fn spares(seed: u128, n: usize, day: i64) -> Vec<u8> {
    let mut d = Drawing::new(seed);
    for i in 0..n {
        d.spare(&format!("lead {i}"), StockItemState::Spare, &date_of(day));
    }
    d.bytes()
}

// ---- An organisation, its folders, designs and people ----------------------------------------

struct Org {
    pool: Pool,
    ring: Arc<KeyRing>,
    id: OrganisationId,
    steward: AccountId,
    steward_email: String,
    key: SoftwareKey,
    seed: std::cell::Cell<u128>,
}

#[derive(Clone)]
struct Person {
    id: AccountId,
    email: String,
    grant: Option<String>,
}

async fn email_of(account: AccountId) -> String {
    support::superuser_on_isolated(TAG)
        .await
        .query_one(
            "SELECT email FROM accounts WHERE id = $1",
            &[&account.to_string()],
        )
        .await
        .expect("account")
        .get(0)
}

async fn org() -> Org {
    let pool = deployment().await;
    let ring = ring();
    let (id, steward, key) =
        support::a_stewarded_organisation_with_key(&pool, &ring, "Quillfeather").await;
    let org = Org {
        pool,
        ring,
        id,
        steward,
        steward_email: email_of(steward).await,
        key,
        seed: std::cell::Cell::new(1),
    };
    // The Steward is kept out of the count, so each test reads its own people's mail.
    org.choose(steward, How::Off).await;
    org
}

impl Org {
    async fn folder(&self, name: &str) -> ScopeId {
        repo::create_scope(
            &self.pool,
            self.id,
            self.steward,
            None,
            ScopeKind::Network,
            name,
        )
        .await
        .expect("folder")
        .id
    }

    /// A design in `folder`, indexed from `payload` as a rebuild would.
    async fn design(&self, folder: ScopeId, payload: &[u8]) -> DesignId {
        let design = designs::create_design(&self.pool, self.id, self.steward, folder)
            .await
            .expect("design");
        self.index(design, payload).await;
        design
    }

    async fn index(&self, design: DesignId, payload: &[u8]) {
        let (rows, tags, addresses) = estate::rows_of(payload).expect("rows");
        let mut client = self.pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let ctx = repo::open_tenant_context(&tx, self.id, self.steward)
            .await
            .expect("context");
        let tenant_key = keys::tenant_key(&tx, &self.ring, &ctx).await.unwrap();
        let org = self.id.to_string();
        let index = IndexKeys::derive(&tenant_key, &org);
        self.seed.set(self.seed.get() + 1);
        estate::replace_design(
            &tx,
            &index,
            &org,
            &design.to_string(),
            self.seed.get() as i64,
            &rows,
            &tags,
            &addresses,
        )
        .await
        .expect("indexed");
        notices::note_organisation(&tx, &org).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn person(&self, grant: Option<(ScopeId, Capability)>) -> Person {
        let email = format!("{}@example.org", unique("p"));
        let id = repo::create_account(&self.pool, &email, "Ren Ashby")
            .await
            .expect("account")
            .id;
        let mut person = Person {
            id,
            email,
            grant: None,
        };
        self.join(&mut person, grant).await;
        person
    }

    /// Add `person` to this organisation, enrolled and, optionally, granted at a folder.
    async fn join(&self, person: &mut Person, grant: Option<(ScopeId, Capability)>) {
        repo::add_member(
            &self.pool,
            self.id,
            self.steward,
            person.id,
            repo::Role::Member,
        )
        .await
        .expect("membership");
        let mut client = self.pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let ctx = repo::open_tenant_context(&tx, self.id, person.id)
            .await
            .unwrap();
        let tenant_key = keys::tenant_key(&tx, &self.ring, &ctx).await.unwrap();
        let watch = EpochWatch::new();
        let auth = Authority {
            ring: &self.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let key = SoftwareKey::random().unwrap();
        grants::enrol_software_key(&tx, &auth, &key.public_key())
            .await
            .expect("enrol");
        tx.commit().await.unwrap();
        let Some((scope, capability)) = grant else {
            return;
        };
        let tx = client.transaction().await.unwrap();
        let ctx = repo::open_tenant_context(&tx, self.id, self.steward)
            .await
            .unwrap();
        let tenant_key = keys::tenant_key(&tx, &self.ring, &ctx).await.unwrap();
        let auth = Authority {
            ring: &self.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let proposal = grants::propose_grant(
            &tx,
            &auth,
            &GrantRequest {
                scope: Some(scope),
                subject: person.id,
                capability,
                expires_at_unix: now_unix() + 30 * 24 * 3600,
            },
        )
        .await
        .expect("proposed");
        let signature = self.key.sign(&proposal.bytes);
        person.grant = Some(
            grants::sign_grant(&tx, &auth, &proposal, &signature)
                .await
                .expect("signed"),
        );
        tx.commit().await.unwrap();
    }

    /// The Steward ends a grant.
    async fn revoke(&self, grant: &str) {
        let mut client = self.pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let ctx = repo::open_tenant_context(&tx, self.id, self.steward)
            .await
            .unwrap();
        let tenant_key = keys::tenant_key(&tx, &self.ring, &ctx).await.unwrap();
        let row = tx
            .query_one(
                "SELECT organisation_id, scope_id, subject_id, subject_key_fpr, capability, \
                        granted_by, granter_key_fpr, auth_epoch, \
                        EXTRACT(EPOCH FROM effective_from)::bigint, \
                        COALESCE(EXTRACT(EPOCH FROM expires_at)::bigint, 0), \
                        sole_steward_appointment \
                   FROM scope_grants WHERE id = $1",
                &[&grant],
            )
            .await
            .expect("the grant");
        let root: Vec<u8> = tx
            .query_one(
                "SELECT root_pubkey FROM organisation_roots WHERE organisation_id = $1",
                &[&self.id.to_string()],
            )
            .await
            .expect("the root")
            .get(0);
        let bytes = authority::grant_bytes(&authority::GrantFacts {
            organisation: &row.get::<_, String>(0),
            root_pubkey_fpr: &authority::key_fingerprint(&root),
            scope: row.get::<_, Option<String>>(1).as_deref().unwrap_or(""),
            subject: &row.get::<_, String>(2),
            subject_key_fpr: &row.get::<_, Vec<u8>>(3).try_into().expect("32 bytes"),
            capability: Capability::parse(&row.get::<_, String>(4)).expect("a capability"),
            granter: row.get::<_, Option<String>>(5).as_deref(),
            granter_key_fpr: &row.get::<_, Vec<u8>>(6).try_into().expect("32 bytes"),
            effective_from_unix: row.get(8),
            expires_at_unix: row.get(9),
            sole_steward_appointment: row.get(10),
            auth_epoch: row.get(7),
        });
        let watch = EpochWatch::new();
        let auth = Authority {
            ring: &self.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let at = now_unix();
        let signature = self.key.sign(&authority::revoke_bytes(
            &self.id.to_string(),
            grant,
            &bytes,
            at,
        ));
        grants::revoke_grant(&tx, &auth, grant, &signature, at)
            .await
            .expect("revoked");
        tx.commit().await.unwrap();
    }

    /// Add and confirm a notice address of `account`'s own.
    async fn add_address(&self, account: AccountId) -> String {
        let address = format!("{}@example.net", unique("added"));
        let mut client = self.pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let id = account.to_string();
        let token = people::begin_address(&tx, &self.ring, &id, &address)
            .await
            .expect("asked");
        people::confirm_address(&tx, &self.ring, &id, &token)
            .await
            .expect("confirmed");
        tx.commit().await.unwrap();
        address
    }

    async fn choose(&self, account: AccountId, how: How) {
        let mut client = self.pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        people::set_choices(
            &tx,
            &account.to_string(),
            &[(NoticeKind::WarrantyEnding, how)],
            None,
        )
        .await
        .expect("choice");
        tx.commit().await.unwrap();
    }

    /// A member who can draw in `folder` and hears of it at once.
    async fn drawer(&self, folder: ScopeId) -> Person {
        let p = self.person(Some((folder, Capability::Draw))).await;
        self.choose(p.id, How::Now).await;
        p
    }

    async fn checked_on(&self) -> Option<i64> {
        support::superuser_on_isolated(TAG)
            .await
            .query_one(
                "SELECT (warranty_checked_on - DATE '1970-01-01')::int4 FROM mail_organisations \
                  WHERE organisation_id = $1",
                &[&self.id.to_string()],
            )
            .await
            .expect("row")
            .get::<_, Option<i32>>(0)
            .map(i64::from)
    }

    /// Run the pass for `day`, and answer the mails it wrote to `who`.
    async fn pass(&self, day: i64, who: &Person) -> Vec<Due> {
        warranty::pass(&self.pool, &self.ring, day)
            .await
            .expect("pass");
        self.mails(&who.email).await
    }

    /// Mails queued for `address` since the last call.
    async fn mails(&self, address: &str) -> Vec<Due> {
        let mut all = outbox::claim_due(&self.pool, &self.ring, 100_000)
            .await
            .expect("claim");
        all.retain(|m| m.to == address);
        all
    }

    /// Every queued mail, by recipient: for reading several people after one pass.
    async fn queued(&self) -> Vec<Due> {
        outbox::claim_due(&self.pool, &self.ring, 100_000)
            .await
            .expect("claim")
    }
}

fn subjects(mails: &[Due]) -> Vec<&str> {
    mails.iter().map(|m| m.subject.as_str()).collect()
}

fn to<'a>(mails: &'a [Due], who: &Person) -> Vec<&'a str> {
    mails
        .iter()
        .filter(|m| m.to == who.email)
        .map(|m| m.subject.as_str())
        .collect()
}

const ONE_IN_30: &str = "1 item has a warranty ending in the next 30 days.";

// ---- What the mail says ----------------------------------------------------------------------

#[tokio::test]
async fn the_mail_says_a_count_a_window_and_a_link_and_nothing_else() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("Marmalade Exchange").await;
    let t = today();
    let end = date_of(t + 30);
    let mut d = Drawing::new(11);
    let item = d.spare("Heron optic tray", StockItemState::Spare, &end);
    d.set(
        item,
        StockItemField::Model.key(),
        scalar::Identifier("ZQX-9000".into()),
    );
    d.set(
        item,
        StockItemField::Serial.key(),
        scalar::Identifier("SN-ZEBRA-7781".into()),
    );
    d.set(
        item,
        StockItemField::Note.key(),
        scalar::Text("Bought from Pellworth Supplies for 4,200".into()),
    );
    let design = org.design(folder, &d.bytes()).await;
    let sam = org.drawer(folder).await;

    let mails = org.pass(t, &sam).await;
    assert_eq!(mails.len(), 1);
    let m = &mails[0];
    assert_eq!(m.subject, ONE_IN_30);
    assert_eq!(
        m.text,
        format!(
            "{ONE_IN_30}\n\nOpen Fathom to see it: {BASE}/#work\n\nYou get this mail because of \
             your choices in Fathom. Change them under Your account, Mail: {BASE}/#account-mail\n"
        )
    );
    assert_eq!(m.thread, None);
    let off = m.unsubscribe.clone().expect("one-click off");
    assert!(off.starts_with(&format!("{BASE}/mail/off/{}/warranty_ending/", sam.id)));

    // The whole message as it leaves, headers included.
    let rendered = String::from_utf8(
        Message {
            from: "fathom@example.org".into(),
            to: m.to.clone(),
            subject: m.subject.clone(),
            text: m.text.clone(),
            html: m.html.clone(),
            id: "01ABC".into(),
            date_unix: now_unix(),
            thread: m.thread.clone(),
            unsubscribe: m.unsubscribe.clone(),
        }
        .render()
        .expect("renders"),
    )
    .unwrap();
    let headers = rendered.split("\r\n\r\n").next().unwrap();
    assert!(!headers.contains("References"), "{headers}");
    let everything = format!("{}\n{}\n{}\n{headers}", m.subject, m.text, m.html).to_lowercase();
    for secret in [
        "Quillfeather",
        "Marmalade",
        "Heron",
        "ZQX-9000",
        "SN-ZEBRA",
        "Pellworth",
        "4,200",
        "Basement",
        "Ren Ashby",
        &end,
        &org.id.to_string(),
        &design.to_string(),
        &folder.to_string(),
    ] {
        assert!(
            !everything.contains(&secret.to_lowercase()),
            "{secret} is in the mail: {everything}"
        );
    }
}

#[tokio::test]
async fn by_default_it_waits_for_the_digest_and_off_means_none() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    org.design(folder, &spares(12, 1, t + 30)).await;
    let digest = org.person(Some((folder, Capability::Draw))).await;
    let off = org.person(Some((folder, Capability::Draw))).await;
    org.choose(off.id, How::Off).await;
    let hour = (now_unix().rem_euclid(86_400) / 3600) as i16;
    {
        let mut client = org.pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        people::set_choices(&tx, &digest.id.to_string(), &[], Some(hour))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    // The pass the mail worker runs: it writes the line and, at this hour, the digest.
    notices::digest_pass(&org.pool, &org.ring)
        .await
        .expect("digest pass");
    let mails = org.queued().await;
    assert_eq!(to(&mails, &digest), ["Your Fathom digest: 1 notice"]);
    let body = &mails.iter().find(|m| m.to == digest.email).unwrap().text;
    assert!(body.contains(&format!("- {ONE_IN_30}\n")), "{body}");
    assert!(to(&mails, &off).is_empty());
    assert_eq!(org.checked_on().await, Some(t));
}

/// What a line already waiting does when a grant ends before the digest goes: it is sent, as a
/// "due tomorrow" line is. It holds two counts and no more.
#[tokio::test]
async fn a_line_already_waiting_is_sent_after_access_ends() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    org.design(folder, &spares(13, 1, t + 30)).await;
    let sam = org.person(Some((folder, Capability::Draw))).await;
    let hour = (now_unix().rem_euclid(86_400) / 3600) as i16;
    // The line is written while the digest hour is another one.
    for (digest_hour, expected) in [((hour + 12) % 24, 0), (hour, 1)] {
        let mut client = org.pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        people::set_choices(&tx, &sam.id.to_string(), &[], Some(digest_hour))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        notices::digest_pass(&org.pool, &org.ring)
            .await
            .expect("digest pass");
        assert_eq!(org.mails(&sam.email).await.len(), expected);
        if expected == 0 {
            org.revoke(sam.grant.as_deref().unwrap()).await;
        }
    }
}

/// The titles switch hides titles; a warranty notice has none, so its counts stay whole.
#[tokio::test]
async fn titles_switched_off_leaves_both_counts_in_the_line() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    let mut d = Drawing::new(14);
    d.spare("lead", StockItemState::Spare, &date_of(t + 30));
    d.spare("lead", StockItemState::Spare, &date_of(t + 5));
    org.design(folder, &d.bytes()).await;
    let sam = org.person(Some((folder, Capability::Draw))).await;
    let hour = (now_unix().rem_euclid(86_400) / 3600) as i16;
    let mut client = org.pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    people::set_titles_shown(&tx, &org.id.to_string(), &org.steward.to_string(), false)
        .await
        .unwrap();
    people::set_choices(&tx, &sam.id.to_string(), &[], Some(hour))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    notices::digest_pass(&org.pool, &org.ring)
        .await
        .expect("digest pass");
    let mails = org.mails(&sam.email).await;
    assert_eq!(mails.len(), 1);
    let line = "- 2 items have a warranty ending in the next 30 days, 1 of them in the next 7.\n";
    assert!(mails[0].text.contains(line), "{}", mails[0].text);
}

// ---- When ------------------------------------------------------------------------------------

#[tokio::test]
async fn an_item_is_told_at_30_days_and_again_at_7_and_not_in_between() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    org.design(folder, &spares(21, 1, t + 31)).await;
    let sam = org.drawer(folder).await;
    assert!(org.pass(t, &sam).await.is_empty(), "31 days is too early");
    assert_eq!(subjects(&org.pass(t + 1, &sam).await), [ONE_IN_30]);
    assert!(org.pass(t + 1, &sam).await.is_empty(), "once a day");
    for day in 2..24 {
        assert!(org.pass(t + day, &sam).await.is_empty(), "day {day}");
    }
    assert_eq!(
        subjects(&org.pass(t + 24, &sam).await),
        ["1 item has a warranty ending in the next 7 days."]
    );
    for day in 25..40 {
        assert!(org.pass(t + day, &sam).await.is_empty(), "day {day}");
    }
}

#[tokio::test]
async fn days_the_server_was_off_are_caught_up_in_one_line() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    let mut d = Drawing::new(22);
    for k in [31, 32] {
        d.spare("lead", StockItemState::Spare, &date_of(t + k));
    }
    org.design(folder, &d.bytes()).await;
    let sam = org.drawer(folder).await;
    assert!(org.pass(t, &sam).await.is_empty());
    // Both came within 30 days while the server was off, neither on the day it came back.
    assert_eq!(
        subjects(&org.pass(t + 5, &sam).await),
        ["2 items have a warranty ending in the next 30 days."]
    );
    assert!(org.pass(t + 6, &sam).await.is_empty());
    // Off past every end: nothing that has ended is told.
    assert!(org.pass(t + 90, &sam).await.is_empty());
}

#[tokio::test]
async fn the_first_pass_looks_back_one_day_and_the_count_is_everything_in_the_window() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    let mut d = Drawing::new(23);
    // Already inside both windows, ended, and too far off: none of these triggers.
    for k in [20, 3, -1, 45] {
        d.spare("lead", StockItemState::Spare, &date_of(t + k));
    }
    let design = org.design(folder, &d.bytes()).await;
    let sam = org.drawer(folder).await;
    assert!(org.pass(t, &sam).await.is_empty());
    // One more comes to 7 days: the line counts all of them in the window, not only that one.
    let mut d = Drawing::new(23);
    for k in [20, 3, -1, 45, 8] {
        d.spare("lead", StockItemState::Spare, &date_of(t + k));
    }
    org.index(design, &d.bytes()).await;
    assert_eq!(
        subjects(&org.pass(t + 1, &sam).await),
        ["3 items have a warranty ending in the next 30 days, 2 of them in the next 7."]
    );
}

// ---- Who -------------------------------------------------------------------------------------

#[tokio::test]
async fn only_what_a_person_can_draw_in_is_counted_and_only_they_are_told() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let north = org.folder("north").await;
    let south = org.folder("south").await;
    let t = today();
    org.design(north, &spares(31, 1, t + 30)).await;
    org.design(south, &spares(32, 2, t + 30)).await;
    let northerner = org.drawer(north).await;
    let reader = org.person(Some((north, Capability::Read))).await;
    let nobody = org.person(None).await;
    let disabled = org.drawer(north).await;
    // An address the person added still takes mail after the account is disabled, so only the
    // pass's own check keeps a notice from it.
    let added = org.add_address(disabled.id).await;
    let left = org.drawer(north).await;
    for p in [&reader, &nobody] {
        org.choose(p.id, How::Now).await;
    }
    support::superuser_on_isolated(TAG)
        .await
        .execute(
            "UPDATE accounts SET disabled_at = now() WHERE id = $1",
            &[&disabled.id.to_string()],
        )
        .await
        .expect("disabled");
    // Access ends after the item was indexed and before the pass.
    org.revoke(left.grant.as_deref().unwrap()).await;

    warranty::pass(&org.pool, &org.ring, t).await.expect("pass");
    let mails = org.queued().await;
    assert_eq!(to(&mails, &northerner), [ONE_IN_30]);
    for (name, p) in [
        ("reader", &reader),
        ("nobody", &nobody),
        ("disabled", &disabled),
        ("left", &left),
    ] {
        assert!(to(&mails, p).is_empty(), "{name}: {:?}", to(&mails, p));
    }
    assert!(
        mails.iter().all(|m| m.to != added),
        "disabled, added address"
    );
    assert!(
        mails.iter().all(|m| m.to != org.steward_email),
        "the Steward turned it off"
    );
}

#[tokio::test]
async fn access_from_a_folder_above_counts_and_from_one_below_does_not_reach_up() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let network = org.folder("network").await;
    let mut buildings = Vec::new();
    for name in ["east", "west"] {
        let building = repo::create_scope(
            &org.pool,
            org.id,
            org.steward,
            Some(network),
            ScopeKind::Building,
            name,
        )
        .await
        .expect("building")
        .id;
        buildings.push(building);
    }
    let t = today();
    org.design(network, &spares(35, 1, t + 30)).await;
    org.design(buildings[0], &spares(36, 2, t + 30)).await;
    org.design(buildings[1], &spares(37, 4, t + 30)).await;
    let above = org.drawer(network).await;
    let east = org.drawer(buildings[0]).await;
    warranty::pass(&org.pool, &org.ring, t).await.expect("pass");
    let mails = org.queued().await;
    assert_eq!(
        to(&mails, &above),
        ["7 items have a warranty ending in the next 30 days."]
    );
    assert_eq!(
        to(&mails, &east),
        ["2 items have a warranty ending in the next 30 days."]
    );
}

#[tokio::test]
async fn a_person_in_two_organisations_has_a_line_for_each() {
    let _serial = SERIAL.lock().await;
    let (a, b) = (org().await, org().await);
    let (folder_a, folder_b) = (a.folder("a").await, b.folder("b").await);
    let t = today();
    a.design(folder_a, &spares(41, 1, t + 30)).await;
    b.design(folder_b, &spares(42, 2, t + 30)).await;
    let mut sam = a.drawer(folder_a).await;
    b.join(&mut sam, Some((folder_b, Capability::Draw))).await;
    let only_a = a.drawer(folder_a).await;
    warranty::pass(&a.pool, &a.ring, t).await.expect("pass");
    let mails = a.queued().await;
    let mut got = to(&mails, &sam);
    got.sort();
    assert_eq!(
        got,
        [
            ONE_IN_30,
            "2 items have a warranty ending in the next 30 days."
        ]
    );
    assert_eq!(to(&mails, &only_a), [ONE_IN_30]);
}

#[tokio::test]
async fn a_person_none_of_whose_items_triggered_gets_nothing() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let north = org.folder("north").await;
    let south = org.folder("south").await;
    let t = today();
    org.design(north, &spares(33, 1, t + 30)).await;
    // In the window, but it came within 30 days long ago.
    org.design(south, &spares(34, 1, t + 20)).await;
    let northerner = org.drawer(north).await;
    let southerner = org.drawer(south).await;
    warranty::pass(&org.pool, &org.ring, t).await.expect("pass");
    let mails = org.queued().await;
    assert_eq!(to(&mails, &northerner), [ONE_IN_30]);
    assert!(to(&mails, &southerner).is_empty());
}

// ---- Which things ----------------------------------------------------------------------------

#[tokio::test]
async fn written_off_and_missing_things_are_not_counted() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    let end = date_of(t + 30);
    let mut d = Drawing::new(51);
    for state in [
        StockItemState::Retired,
        StockItemState::Missing,
        StockItemState::OnOrder,
        StockItemState::Lent,
    ] {
        d.spare("lead", state, &end);
    }
    // A device with a found unit and a unit not found; the found one has a card and a supply,
    // one of each found and not. What is in the box not found was not found either.
    let device = d.device("core-sw1");
    let found = d.chassis(device, &end);
    let lost = d.chassis(device, &end);
    d.date(lost, ChassisField::MissingSince.key(), &date_of(t - 1));
    d.card(found, &end);
    let card = d.card(found, &end);
    d.date(card, CardField::MissingSince.key(), &date_of(t - 1));
    d.supply(found, &end);
    let psu = d.supply(found, &end);
    d.date(psu, PowerSupplyField::MissingSince.key(), &date_of(t - 1));
    d.card(lost, &end);
    d.supply(lost, &end);
    org.design(folder, &d.bytes()).await;
    let sam = org.drawer(folder).await;
    // On order, lent, the found chassis, its found card and its found supply.
    assert_eq!(
        subjects(&org.pass(t, &sam).await),
        ["5 items have a warranty ending in the next 30 days."]
    );
}

#[tokio::test]
async fn over_a_thousand_items_are_all_counted() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    org.design(folder, &spares(61, 700, t + 30)).await;
    org.design(folder, &spares(62, 600, t + 7)).await;
    let sam = org.drawer(folder).await;
    assert_eq!(
        subjects(&org.pass(t, &sam).await),
        ["1300 items have a warranty ending in the next 30 days, 600 of them in the next 7."]
    );
}

// ---- What the database holds -----------------------------------------------------------------

#[tokio::test]
async fn no_warranty_date_is_stored_in_the_clear() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    let end = date_of(t + 30);
    org.design(folder, &spares(71, 2, t + 30)).await;
    let sam = org.drawer(folder).await;
    assert_eq!(org.pass(t, &sam).await.len(), 1);
    let su = support::superuser_on_isolated(TAG).await;
    let org_id = org.id.to_string();
    let sealed: Vec<Vec<u8>> = su
        .query(
            "SELECT sealed FROM estate_rows WHERE organisation_id = $1",
            &[&org_id],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(sealed.len(), 2);
    for body in sealed {
        assert!(!body.windows(end.len()).any(|w| w == end.as_bytes()));
    }
    for table in [
        "estate_rows",
        "estate_terms",
        "mail_organisations",
        "mail_waiting",
        "mail_outbox",
    ] {
        let dump: String = su
            .query_one(
                &format!("SELECT coalesce(string_agg(t::text, '|'), '') FROM {table} t"),
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert!(!dump.contains(&end), "{table} holds the date");
    }
}

#[tokio::test]
async fn an_index_built_without_the_field_still_answers() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    // What a 0.55 design indexes to: rows with no warranty part and no shared term.
    let mut d = Drawing::new(81);
    let device = d.device("old-sw1");
    let chassis = d.node(NodeKind::Chassis);
    d.link(EdgeKind::HasChassis, device, chassis);
    let old = String::from_utf8(d.bytes()).unwrap();
    let old = old.replacen(
        &format!("schema {}", fathom_ir::generated::ir_types::SCHEMA_VERSION),
        "schema 0.55",
        1,
    );
    let design = org.design(folder, old.as_bytes()).await;
    let sam = org.drawer(folder).await;
    assert!(org.pass(t, &sam).await.is_empty());

    let mut client = org.pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let ctx = repo::open_tenant_context(&tx, org.id, org.steward)
        .await
        .unwrap();
    let tenant_key = keys::tenant_key(&tx, &org.ring, &ctx).await.unwrap();
    let id = org.id.to_string();
    let index = IndexKeys::derive(&tenant_key, &id);
    let designs = [design.to_string()];
    let hits = estate::search(&tx, &index, &id, &designs, "old-sw1", None, 10)
        .await
        .expect("search");
    assert_eq!(hits.len(), 1);
    assert!(estate::dated_items(&tx, &index, &id, &designs)
        .await
        .expect("dated")
        .is_empty());
}

#[tokio::test]
async fn a_date_that_is_no_day_is_refused() {
    let day = "2028-02-29";
    let mut d = Drawing::new(91);
    d.spare("lead", StockItemState::Spare, day);
    let good = String::from_utf8(d.bytes()).unwrap();
    assert!(estate::rows_of(good.as_bytes()).is_ok());
    for bad in ["2027-02-29", "2028-13-01", "2028-2-29", "soon", ""] {
        let payload = good.replace(day, bad);
        assert_ne!(payload, good);
        assert!(estate::rows_of(payload.as_bytes()).is_err(), "{bad:?}");
    }
}

// ---- Failures --------------------------------------------------------------------------------

#[tokio::test]
async fn one_persons_broken_mail_address_does_not_hold_up_the_others() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    org.design(folder, &spares(101, 1, t + 30)).await;
    let broken = org.drawer(folder).await;
    let sam = org.drawer(folder).await;
    let su = support::superuser_on_isolated(TAG).await;
    su.execute(
        "INSERT INTO mail_people (account_id, address_ct, address_nonce, confirmed_at) \
         VALUES ($1, decode(repeat('00', 40), 'hex'), decode(repeat('00', 12), 'hex'), now()) \
         ON CONFLICT (account_id) DO UPDATE SET address_ct = EXCLUDED.address_ct, \
             address_nonce = EXCLUDED.address_nonce, confirmed_at = now()",
        &[&broken.id.to_string()],
    )
    .await
    .expect("an address that does not open");
    assert_eq!(subjects(&org.pass(t, &sam).await), [ONE_IN_30]);
    assert_eq!(org.checked_on().await, Some(t));
}

#[tokio::test]
async fn an_organisation_that_fails_is_tried_again_and_nothing_is_lost_or_sent_twice() {
    let _serial = SERIAL.lock().await;
    let (bad, good) = (org().await, org().await);
    let (folder_bad, folder_good) = (bad.folder("f").await, good.folder("f").await);
    let t = today();
    bad.design(folder_bad, &spares(111, 1, t + 30)).await;
    good.design(folder_good, &spares(112, 1, t + 30)).await;
    let one = bad.drawer(folder_bad).await;
    let two = bad.drawer(folder_bad).await;
    let other = good.drawer(folder_good).await;
    // The day cannot be recorded for one organisation, after both its people were written to.
    let su = support::superuser_on_isolated(TAG).await;
    su.batch_execute(&format!(
        "CREATE OR REPLACE FUNCTION refuse_checked() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'refused for a test'; END $$; \
         CREATE TRIGGER refuse_checked BEFORE UPDATE OF warranty_checked_on \
             ON mail_organisations FOR EACH ROW \
             WHEN (NEW.organisation_id = '{}') EXECUTE FUNCTION refuse_checked();",
        bad.id
    ))
    .await
    .expect("trigger");
    warranty::pass(&bad.pool, &bad.ring, t).await.expect("pass");
    let mails = bad.queued().await;
    assert!(to(&mails, &one).is_empty() && to(&mails, &two).is_empty());
    assert_eq!(to(&mails, &other), [ONE_IN_30]);
    assert_eq!(bad.checked_on().await, None);
    assert_eq!(good.checked_on().await, Some(t));

    su.batch_execute("DROP TRIGGER refuse_checked ON mail_organisations")
        .await
        .expect("trigger dropped");
    warranty::pass(&bad.pool, &bad.ring, t).await.expect("pass");
    let mails = bad.queued().await;
    assert_eq!(to(&mails, &one), [ONE_IN_30]);
    assert_eq!(to(&mails, &two), [ONE_IN_30]);
    assert!(to(&mails, &other).is_empty());
    assert_eq!(bad.checked_on().await, Some(t));
}

#[tokio::test]
async fn nobody_is_asked_anything_on_a_day_nothing_triggers() {
    let _serial = SERIAL.lock().await;
    let org = org().await;
    let folder = org.folder("f").await;
    let t = today();
    org.design(folder, &spares(121, 1, t + 15)).await;
    org.drawer(folder).await;
    let before = grants::verify_authority_state_calls(&org.id.to_string());
    warranty::pass(&org.pool, &org.ring, t).await.expect("pass");
    assert_eq!(
        grants::verify_authority_state_calls(&org.id.to_string()),
        before
    );
    assert_eq!(org.checked_on().await, Some(t));
}
