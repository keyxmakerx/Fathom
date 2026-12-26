//! Notices by mail (ADR-0085 part two, ADR-0106), against a real PostgreSQL: a person's
//! address and choices, a notice at once, in the digest or not at all, the hourly cap,
//! one-click off, a sign-in from a new place, and the work notices a rebuild writes.

mod support;

use std::sync::Arc;

use deadpool_postgres::Pool;
use fathom_server::chains;
use fathom_server::crypto::Key32;
use fathom_server::grants::{Authority, EpochWatch};
use fathom_server::keys;
use fathom_server::keys::KeyRing;
use fathom_server::mail::notices::{self, CredentialChange, Notice, Security, WorkSeen};
use fathom_server::mail::outbox::{self, MailError};
use fathom_server::mail::people::{self, Address, How, NoticeKind};
use fathom_server::mail::{self, Mail};
use fathom_server::repo::{self, ScopeKind};

const MASTER: [u8; 32] = [23; 32];
const TAG: &str = "mail_notices";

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
            mail::install(Arc::new(Mail::new(
                Some("https://fathom.example.org".into()),
                mail::tls(),
            )));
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

/// An account whose sign-in is an address, in an organisation of its own.
async fn a_person(pool: &Pool) -> (String, String, String) {
    let address = format!("{}@example.org", unique("p"));
    let account = repo::create_account(pool, &address, "Sam Lee")
        .await
        .expect("account");
    let org = repo::create_organisation(pool, account.id, "Acme")
        .await
        .expect("organisation");
    (account.id.to_string(), org.id.to_string(), address)
}

/// What the outbox holds for one account, as the superuser sees it: kind and summary.
async fn outbox_of(account: &str) -> Vec<(String, Option<String>)> {
    let su = support::superuser_on_isolated(TAG).await;
    su.query(
        "SELECT kind, organisation_id FROM mail_outbox WHERE account_id = $1 ORDER BY created_at",
        &[&account],
    )
    .await
    .expect("read the outbox")
    .into_iter()
    .map(|r| (r.get(0), r.get(1)))
    .collect()
}

async fn waiting_of(account: &str) -> i64 {
    let su = support::superuser_on_isolated(TAG).await;
    su.query_one(
        "SELECT count(*) FROM mail_waiting WHERE account_id = $1",
        &[&account],
    )
    .await
    .expect("count")
    .get(0)
}

fn notice(account: &str, org: &str, kind: NoticeKind) -> Notice {
    Notice {
        account: account.into(),
        organisation: org.into(),
        kind,
        number: 42,
        title: "Replace core switch".into(),
        by: None,
    }
}

#[tokio::test]
async fn a_notice_goes_as_its_person_chose() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, _) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();

    // At once by default for an assignment: one sealed notice in the outbox.
    let tx = client.transaction().await.unwrap();
    notices::send(
        &tx,
        &ring,
        &notice(&account, &org, NoticeKind::WorkAssigned),
    )
    .await
    .expect("send");
    // In the digest by default for done: a waiting line, no mail.
    notices::send(&tx, &ring, &notice(&account, &org, NoticeKind::WorkDone))
        .await
        .expect("send");
    // Off: nothing.
    people::set_choices(&tx, &account, &[(NoticeKind::WorkStarted, How::Off)], None)
        .await
        .unwrap();
    notices::send(&tx, &ring, &notice(&account, &org, NoticeKind::WorkStarted))
        .await
        .expect("send");
    tx.commit().await.unwrap();

    assert_eq!(
        outbox_of(&account).await,
        [("notice".into(), Some(org.clone()))]
    );
    assert_eq!(waiting_of(&account).await, 1);

    // Nothing in the clear names the work or the person.
    let su = support::superuser_on_isolated(TAG).await;
    let dump: String = su
        .query_one(
            "SELECT string_agg(t::text, '|') FROM mail_outbox t WHERE account_id = $1",
            &[&account],
        )
        .await
        .unwrap()
        .get(0);
    assert!(!dump.contains("Replace core switch"));
    assert!(!dump.contains("example.org"));
}

#[tokio::test]
async fn past_thirty_an_hour_notices_wait_for_the_digest() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, _) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    for _ in 0..(notices::HOURLY_CAP + 3) {
        notices::send(
            &tx,
            &ring,
            &notice(&account, &org, NoticeKind::WorkAssigned),
        )
        .await
        .expect("send");
    }
    tx.commit().await.unwrap();
    assert_eq!(outbox_of(&account).await.len() as i64, notices::HOURLY_CAP);
    assert_eq!(waiting_of(&account).await, 3);
}

#[tokio::test]
async fn a_titles_switch_keeps_titles_out_of_mail() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, address) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    assert!(people::titles_shown(&tx, &org).await.unwrap());
    people::set_titles_shown(&tx, &org, &account, false)
        .await
        .unwrap();
    assert!(!people::titles_shown(&tx, &org).await.unwrap());
    notices::send(
        &tx,
        &ring,
        &notice(&account, &org, NoticeKind::WorkAssigned),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mail = mail::outbox::claim_due(&pool, &ring, 200).await.unwrap();
    let ours: Vec<_> = mail.iter().filter(|m| m.to == address).collect();
    assert_eq!(ours.len(), 1);
    for m in ours {
        assert_eq!(m.subject, "W-42 was assigned to you.");
        assert!(!m.text.contains("Replace core switch"));
        assert!(m
            .unsubscribe
            .as_deref()
            .is_some_and(|u| u.starts_with("https://fathom.example.org/mail/off/")));
        assert!(m.thread.is_some());
    }
}

#[tokio::test]
async fn an_added_address_is_used_only_once_its_link_is_opened_by_its_own_account() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, _org, sign_in) = a_person(&pool).await;
    let (other, _, _) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();

    let tx = client.transaction().await.unwrap();
    assert_eq!(
        people::address_of(&tx, &ring, &account).await.unwrap(),
        Address::SignIn(sign_in.clone())
    );
    let refused = people::begin_address(&tx, &ring, &account, "not an address").await;
    assert!(matches!(refused, Err(MailError::Refused(_))));
    let token = people::begin_address(&tx, &ring, &account, "sam@home.example")
        .await
        .unwrap();
    // Asked again at once: refused, so a page cannot be made to mail anyone in a loop.
    let again = people::begin_address(&tx, &ring, &account, "sam@home.example").await;
    assert!(matches!(again, Err(MailError::Refused(_))));
    let s = people::settings(&tx, &ring, &account).await.unwrap();
    assert_eq!(
        s.pending.as_ref().map(|p| p.0.as_str()),
        Some("sam@home.example")
    );
    assert_eq!(
        s.address,
        Address::SignIn(sign_in.clone()),
        "not used until confirmed"
    );

    // Another account holding the link cannot use it.
    let wrong = people::confirm_address(&tx, &ring, &other, &token).await;
    assert!(matches!(wrong, Err(MailError::Refused(_))));
    let bad = people::confirm_address(&tx, &ring, &account, &[0u8; 32]).await;
    assert!(matches!(bad, Err(MailError::Refused(_))));

    let done = people::confirm_address(&tx, &ring, &account, &token)
        .await
        .unwrap();
    assert_eq!(done.before, Address::SignIn(sign_in.clone()));
    assert_eq!(
        people::address_of(&tx, &ring, &account).await.unwrap(),
        Address::Added("sam@home.example".into())
    );
    // The link works once.
    let twice = people::confirm_address(&tx, &ring, &account, &token).await;
    assert!(matches!(twice, Err(MailError::Refused(_))));

    // Forgetting it goes back to the sign-in.
    let before = people::forget_address(&tx, &ring, &account).await.unwrap();
    assert_eq!(before, Address::Added("sam@home.example".into()));
    assert_eq!(
        people::address_of(&tx, &ring, &account).await.unwrap(),
        Address::SignIn(sign_in)
    );
    tx.commit().await.unwrap();

    // The address is sealed at rest.
    let su = support::superuser_on_isolated(TAG).await;
    let dump: String = su
        .query_one(
            "SELECT coalesce(string_agg(t::text, '|'), '') FROM mail_people t",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(!dump.contains("home.example"));
}

#[tokio::test]
async fn one_click_off_needs_the_mark_the_mail_carried() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, _, _) = a_person(&pool).await;
    let (other, _, _) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let mark = people::off_mark(&tx, &ring, &account, NoticeKind::WorkDone)
        .await
        .unwrap();
    assert_eq!(mark.len(), 32);
    // The mark is for one account and one kind.
    for (who, kind) in [
        (&other, NoticeKind::WorkDone),
        (&account, NoticeKind::WorkAssigned),
    ] {
        assert!(!people::turn_off_by_mark(&tx, &ring, who, kind, &mark)
            .await
            .unwrap());
    }
    assert!(
        people::turn_off_by_mark(&tx, &ring, &account, NoticeKind::WorkDone, &mark)
            .await
            .unwrap()
    );
    assert_eq!(
        people::how(&tx, &account, NoticeKind::WorkDone)
            .await
            .unwrap(),
        How::Off
    );
    assert_eq!(
        people::how(&tx, &other, NoticeKind::WorkDone)
            .await
            .unwrap(),
        How::Digest
    );
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_sign_in_from_a_new_place_is_mailed_and_the_first_one_is_not() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, _, _) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();
    for (class, browser) in [
        ("203.0.113.7", "Firefox on Linux"),
        ("203.0.113.99", "Firefox on Linux"),
        ("198.51.100.4", "Firefox on Linux"),
        ("203.0.113.7", "Safari on iPhone"),
    ] {
        let tx = client.transaction().await.unwrap();
        notices::signed_in(&tx, &ring, &account, Some(class), Some(browser)).await;
        tx.commit().await.unwrap();
    }
    // The first is the first; the second is the same /24 and browser; the last two are new.
    let kinds: Vec<String> = outbox_of(&account).await.into_iter().map(|k| k.0).collect();
    assert_eq!(kinds, ["security", "security"]);
}

#[tokio::test]
async fn a_rebuild_tells_only_assignees_who_can_read_the_design() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (org, steward) = support::a_stewarded_organisation(&pool, &ring, "Ann").await;
    let scope = repo::create_scope(&pool, org, steward, None, ScopeKind::Network, "net")
        .await
        .expect("a place")
        .id;
    // A member with no grant on the place, and someone outside the organisation.
    let member = repo::create_account(&pool, &format!("{}@example.org", unique("m")), "Ana")
        .await
        .unwrap()
        .id;
    repo::add_member(&pool, org, steward, member, repo::Role::Member)
        .await
        .expect("membership");
    let outsider = repo::create_account(&pool, &format!("{}@example.org", unique("o")), "Out")
        .await
        .unwrap()
        .id
        .to_string();
    let (steward_s, member_s) = (steward.to_string(), member.to_string());
    let seen = |element: &str, assigned: &str| WorkSeen {
        element: element.into(),
        number: 7,
        title: "Patch the firewall".into(),
        open: true,
        state: "planned".into(),
        assigned: assigned.into(),
        differently: 0,
    };
    let before = [seen("p1", ""), seen("p2", ""), seen("p3", "")];
    let after = [
        seen("p1", &steward_s),
        seen("p2", &member_s),
        seen("p3", &outsider),
    ];
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let ctx = repo::open_tenant_context(&tx, org, steward)
        .await
        .expect("tenant context");
    let tenant_key = keys::tenant_key(&tx, &ring, &ctx).await.unwrap();
    let watch = EpochWatch::new();
    let auth = Authority {
        ring: &ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    notices::after_rebuild(
        &tx,
        &auth,
        scope,
        &org.to_string(),
        "01JDESIGN0000000000000000X",
        1,
        2,
        &before,
        &after,
    )
    .await;
    tx.commit().await.unwrap();
    // The Steward can read the place and hears of it; a member without a grant there and
    // someone outside the organisation do not.
    assert_eq!(outbox_of(&steward_s).await.len(), 1);
    assert!(outbox_of(&member_s).await.is_empty());
    assert!(outbox_of(&outsider).await.is_empty());
}

#[tokio::test]
async fn a_secret_in_a_title_or_a_name_never_reaches_mail() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, address) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let mut n = notice(&account, &org, NoticeKind::WorkAssigned);
    n.title = "Change iDRAC root/calvin on rack 4".into();
    n.by = Some("Sam \u{202e}moc.live".into());
    notices::send(&tx, &ring, &n).await.unwrap();
    tx.commit().await.unwrap();
    let mail = mail::outbox::claim_due(&pool, &ring, 200).await.unwrap();
    let ours: Vec<_> = mail.iter().filter(|m| m.to == address).collect();
    assert_eq!(ours.len(), 1, "the notice still goes");
    assert_eq!(ours[0].subject, "W-42 was assigned to you.");
    assert!(!ours[0].text.contains("calvin") && !ours[0].html.contains("calvin"));
    assert!(!ours[0].text.contains('\u{202e}'));
}

#[tokio::test]
async fn a_digest_written_after_titles_go_off_carries_none() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, address) = a_person(&pool).await;
    let hour = ((fathom_server::crypto::now_unix().rem_euclid(86_400)) / 3600) as i16;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    people::set_choices(&tx, &account, &[], Some(hour))
        .await
        .unwrap();
    let mut n = notice(&account, &org, NoticeKind::WorkDone);
    n.by = Some("Kit Moss".into());
    notices::send(&tx, &ring, &n).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(waiting_of(&account).await, 1);
    // Titles go off while the notice waits.
    let tx = client.transaction().await.unwrap();
    people::set_titles_shown(&tx, &org, &account, false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    notices::digest_pass(&pool, &ring).await.expect("digest");
    let mail = mail::outbox::claim_due(&pool, &ring, 200).await.unwrap();
    let ours: Vec<_> = mail.iter().filter(|m| m.to == address).collect();
    assert_eq!(ours.len(), 1);
    assert!(ours[0].text.contains("W-42 is done."), "{}", ours[0].text);
    assert!(!ours[0].text.contains("Replace core switch"));
    assert!(!ours[0].text.contains("Kit Moss"));
}

#[tokio::test]
async fn confirmation_links_are_rationed_with_the_notices() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, _) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    for _ in 0..notices::HOURLY_CAP {
        notices::send(
            &tx,
            &ring,
            &notice(&account, &org, NoticeKind::WorkAssigned),
        )
        .await
        .unwrap();
    }
    let refused = people::begin_address(&tx, &ring, &account, "new@example.net").await;
    assert!(
        matches!(refused, Err(MailError::Refused(_))),
        "a full hour of mail leaves no room for a confirmation link: {refused:?}"
    );
}

#[tokio::test]
async fn a_digest_gathers_what_waited_into_one_mail() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, _) = a_person(&pool).await;
    let hour = ((fathom_server::crypto::now_unix().rem_euclid(86_400)) / 3600) as i16;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    people::set_choices(&tx, &account, &[], Some(hour))
        .await
        .unwrap();
    for kind in [NoticeKind::WorkDone, NoticeKind::WorkStarted] {
        notices::send(&tx, &ring, &notice(&account, &org, kind))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(waiting_of(&account).await, 2);
    notices::digest_pass(&pool, &ring)
        .await
        .expect("digest pass");
    assert_eq!(waiting_of(&account).await, 0);
    let kinds: Vec<String> = outbox_of(&account).await.into_iter().map(|k| k.0).collect();
    assert_eq!(kinds, ["digest"]);
    // Not twice in one day.
    let tx = client.transaction().await.unwrap();
    notices::send(&tx, &ring, &notice(&account, &org, NoticeKind::WorkDone))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    notices::digest_pass(&pool, &ring)
        .await
        .expect("digest pass");
    assert_eq!(waiting_of(&account).await, 1);
}

/// A person due a digest now, who reads it at an address they added, in two organisations of
/// their own with a line waiting from each.
async fn two_lines_waiting(pool: &deadpool_postgres::Pool, ring: &KeyRing) -> Waiting {
    let (account, first, _) = a_person(pool).await;
    let id = account.parse().expect("an account id");
    let second = repo::create_organisation(pool, id, "Basalt")
        .await
        .expect("organisation")
        .id
        .to_string();
    let added = format!("{}@example.net", unique("added"));
    let hour = ((fathom_server::crypto::now_unix().rem_euclid(86_400)) / 3600) as i16;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let token = people::begin_address(&tx, ring, &account, &added)
        .await
        .expect("asked");
    people::confirm_address(&tx, ring, &account, &token)
        .await
        .expect("confirmed");
    people::set_choices(&tx, &account, &[], Some(hour))
        .await
        .unwrap();
    for (org, number) in [(&first, 41), (&second, 42)] {
        let mut n = notice(&account, org, NoticeKind::WorkDone);
        n.number = number;
        notices::send(&tx, ring, &n).await.unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(waiting_of(&account).await, 2);
    Waiting {
        account,
        first,
        added,
    }
}

struct Waiting {
    account: String,
    first: String,
    added: String,
}

/// Run the digest and answer the text of what went to `to`.
async fn digests_to(pool: &deadpool_postgres::Pool, ring: &Arc<KeyRing>, to: &str) -> Vec<String> {
    notices::digest_pass(pool, ring).await.expect("digest");
    mail::outbox::claim_due(pool, ring, 200)
        .await
        .unwrap()
        .into_iter()
        .filter(|m| m.to == to && m.subject.starts_with("Your Fathom digest"))
        .map(|m| m.text)
        .collect()
}

async fn leaves(account: &str, organisation: &str) {
    support::superuser_on_isolated(TAG)
        .await
        .execute(
            "DELETE FROM memberships WHERE account_id = $1 AND organisation_id = $2",
            &[&account, &organisation],
        )
        .await
        .expect("left");
}

#[tokio::test]
async fn a_member_of_both_gets_both_waiting_lines() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let w = two_lines_waiting(&pool, &ring).await;
    let mails = digests_to(&pool, &ring, &w.added).await;
    assert_eq!(mails.len(), 1);
    assert!(mails[0].contains("W-41 ") && mails[0].contains("W-42 "));
    assert_eq!(waiting_of(&w.account).await, 0);
}

#[tokio::test]
async fn a_line_of_an_organisation_since_left_is_dropped_and_the_other_goes() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let w = two_lines_waiting(&pool, &ring).await;
    leaves(&w.account, &w.first).await;
    let mails = digests_to(&pool, &ring, &w.added).await;
    assert_eq!(mails.len(), 1);
    assert!(!mails[0].contains("W-41 "), "{}", mails[0]);
    assert!(mails[0].contains("W-42 "), "{}", mails[0]);
    assert_eq!(
        waiting_of(&w.account).await,
        0,
        "the dropped line is not kept"
    );
}

#[tokio::test]
async fn an_account_since_disabled_gets_no_digest_and_keeps_no_lines() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let w = two_lines_waiting(&pool, &ring).await;
    support::superuser_on_isolated(TAG)
        .await
        .execute(
            "UPDATE accounts SET disabled_at = now() WHERE id = $1",
            &[&w.account],
        )
        .await
        .expect("disabled");
    assert!(digests_to(&pool, &ring, &w.added).await.is_empty());
    assert_eq!(waiting_of(&w.account).await, 0);
}

#[tokio::test]
async fn a_changed_address_tells_the_old_one() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, _, sign_in) = a_person(&pool).await;
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    notices::security(
        &tx,
        &ring,
        &account,
        Security::AddressChanged {
            old: &sign_in,
            now: Some("sam@home.example"),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let due = outbox::claim_due(&pool, &ring, 200).await.unwrap();
    let ours: Vec<_> = due.iter().filter(|m| m.to == sign_in).collect();
    assert_eq!(ours.len(), 1);
    assert!(
        ours[0].text.contains("s\u{2026}@home.example"),
        "{}",
        ours[0].text
    );
    assert!(
        ours[0].unsubscribe.is_none(),
        "a security mail cannot be turned off"
    );
}

#[tokio::test]
async fn a_credential_change_tells_both_the_added_address_and_the_sign_in() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, sign_in) = a_person(&pool).await;
    let added = format!("{}@home.example", unique("sam"));
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let token = people::begin_address(&tx, &ring, &account, &added)
        .await
        .unwrap();
    people::confirm_address(&tx, &ring, &account, &token)
        .await
        .unwrap();
    notices::credential_changed(&tx, &ring, &account, CredentialChange::Password).await;
    // Other security mails go to the added address alone, and so do notices.
    let stopped = Security::AiKeyStopped {
        organisation: &org,
        organisation_name: "Acme",
        by_operator: false,
    };
    notices::security(&tx, &ring, &account, stopped)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let due = outbox::claim_due(&pool, &ring, 200).await.unwrap();
    let to = |subject: &str| {
        let mut to: Vec<_> = due
            .iter()
            .filter(|m| m.subject == subject && (m.to == added || m.to == sign_in))
            .map(|m| m.to.clone())
            .collect();
        to.sort();
        to
    };
    let mut both = vec![added.clone(), sign_in.clone()];
    both.sort();
    assert_eq!(to("Your Fathom password was changed"), both);
    assert_eq!(
        to("One of your Fathom AI keys was stopped"),
        std::slice::from_ref(&added)
    );
}

async fn listed_for(pool: &Pool, ring: &KeyRing, org: &str) -> Vec<outbox::Listed> {
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let listed = outbox::list_for_organisation(&tx, ring, org, 100)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    listed
}

#[tokio::test]
async fn a_steward_is_not_shown_an_address_a_person_added() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let (account, org, sign_in) = a_person(&pool).await;
    let added = format!("{}@home.example", unique("kit"));
    let mut client = pool.get().await.unwrap();

    let tx = client.transaction().await.unwrap();
    notices::send(
        &tx,
        &ring,
        &notice(&account, &org, NoticeKind::WorkAssigned),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let listed = listed_for(&pool, &ring, &org).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].to.as_deref(), Some(sign_in.as_str()));

    let tx = client.transaction().await.unwrap();
    let token = people::begin_address(&tx, &ring, &account, &added)
        .await
        .unwrap();
    people::confirm_address(&tx, &ring, &account, &token)
        .await
        .unwrap();
    notices::send(
        &tx,
        &ring,
        &notice(&account, &org, NoticeKind::WorkAssigned),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    // A relay's refusal often repeats the address.
    support::superuser_on_isolated(TAG)
        .await
        .execute(
            "UPDATE mail_outbox SET last_reply = $2 WHERE account_id = $1",
            &[&account, &format!("550 5.1.1 <{added}>: no such user")],
        )
        .await
        .unwrap();
    let listed = listed_for(&pool, &ring, &org).await;
    let private: Vec<_> = listed.iter().filter(|m| m.to.is_none()).collect();
    assert_eq!(private.len(), 1);
    assert_eq!(private[0].to_name.as_deref(), Some("Sam Lee"));
    assert_eq!(private[0].last_reply.as_deref(), Some("550 5.1.1"));
    assert!(!format!("{private:?}").contains("home.example"));

    // A disabled account's sign-in address is still its sign-in address.
    let su = support::superuser_on_isolated(TAG).await;
    su.execute(
        "UPDATE accounts SET disabled_at = now() WHERE id = $1",
        &[&account],
    )
    .await
    .unwrap();
    let listed = listed_for(&pool, &ring, &org).await;
    let shown: Vec<_> = listed.iter().filter_map(|m| m.to.as_deref()).collect();
    assert_eq!(shown, [sign_in.as_str()]);

    // A record that cannot be opened cannot say whose address the reply repeats.
    su.execute(
        "UPDATE mail_outbox SET summary_ct = '\\x00' WHERE account_id = $1",
        &[&account],
    )
    .await
    .unwrap();
    let listed = listed_for(&pool, &ring, &org).await;
    assert_eq!(listed.len(), 2);
    for m in &listed {
        assert_eq!(m.last_reply.as_deref(), Some("Reply unreadable"));
    }
    assert!(!format!("{listed:?}").contains("home.example"));
}
