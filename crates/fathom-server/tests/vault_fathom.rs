//! Logins Fathom itself can use — the vault's Mode B, `src/vault_fathom.rs` and
//! `migrations/0043_vault_fathom.sql` — against a real PostgreSQL.
//!
//! Storage design §13.4 and §13.5 are the rules: only the owner, holding it, consents to A→B
//! by a signature over the exact statement; a login shared with other people waits for another
//! admin's countersignature; B→A is the owner's or any admin's; every use by Fathom is filed on
//! the organisation chain before the copy is opened, and only for a device it is marked on.
//!
//! **Each test's name is its claim** (CLAUDE.md rule 2).

mod support;

use std::sync::Arc;

use deadpool_postgres::{Pool, Transaction};

use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
use fathom_server::crypto::{self, Key32};
use fathom_server::device_reading::{self, Protocol};
use fathom_server::estate;
use fathom_server::grants::{self, Authority, EpochWatch, GenesisGrant, GrantRequest};
use fathom_server::keys::{self, KeyRing};
use fathom_server::repo::{self, AccountId, OrganisationId, ScopeKind};
use fathom_server::vault::{self, Enrolment, Meta, ShareIn, VaultError, WrapIn};
use fathom_server::vault_fathom::{self, Consent, FathomKey};

const MASTER: [u8; 32] = [21; 32];

fn ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::from_keys(
        Key32::from_bytes(MASTER),
        Key32::from_bytes(support::SITE_CHAIN_MASTER),
    ))
}

fn fathom_key() -> Arc<FathomKey> {
    Arc::new(FathomKey::from_key(Key32::from_bytes([31; 32])))
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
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

struct Person {
    account: AccountId,
    key: SoftwareKey,
    vault: SoftwareKey,
}

struct Estate {
    organisation: OrganisationId,
    steward: Person,
}

async fn an_account(pool: &Pool, name: &str) -> Person {
    let account = repo::create_account(pool, &unique(name), name)
        .await
        .expect("create account")
        .id;
    Person {
        account,
        key: SoftwareKey::random().unwrap(),
        vault: SoftwareKey::random().unwrap(),
    }
}

async fn with_auth<T, F>(
    pool: &Pool,
    ring: &KeyRing,
    organisation: OrganisationId,
    who: AccountId,
    f: F,
) -> T
where
    F: for<'a> FnOnce(
        &'a Transaction<'a>,
        &'a Authority<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'a>>,
{
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, organisation, who)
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
    let out = f(&tx, &auth).await;
    tx.commit().await.expect("commit");
    out
}

async fn bootstrap(pool: &Pool, ring: &KeyRing) -> Estate {
    let root = SoftwareKey::random().unwrap();
    let salt = [0x6cu8; 16];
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
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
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
    tx.commit().await.unwrap();
    enrol_account_key(pool, ring, genesis.organisation, &steward).await;
    Estate {
        organisation: genesis.organisation,
        steward,
    }
}

async fn enrol_account_key(pool: &Pool, ring: &KeyRing, organisation: OrganisationId, p: &Person) {
    let public = p.key.public_key();
    with_auth(pool, ring, organisation, p.account, |tx, auth| {
        Box::pin(async move {
            grants::enrol_software_key(tx, auth, &public)
                .await
                .expect("enrol");
        })
    })
    .await;
}

async fn a_member(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    capability: Option<Capability>,
) -> Person {
    a_member_in(pool, ring, estate, name, None, capability).await
}

async fn a_member_in(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    name: &str,
    scope: Option<repo::ScopeId>,
    capability: impl Into<Option<Capability>>,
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
    enrol_account_key(pool, ring, estate.organisation, &person).await;
    if let Some(capability) = capability.into() {
        let subject = person.account;
        let mut client = pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let ctx = repo::open_tenant_context(&tx, estate.organisation, estate.steward.account)
            .await
            .unwrap();
        let tenant_key = keys::tenant_key(&tx, ring, &ctx).await.unwrap();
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
                subject,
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
        tx.commit().await.unwrap();
    }
    person
}

async fn enrol_vault(
    pool: &Pool,
    ring: &KeyRing,
    org: OrganisationId,
    p: &Person,
) -> vault::KeyView {
    let at = now_unix();
    let public = p.vault.public_key().to_vec();
    let signer = p.key.fingerprint().to_vec();
    let bytes = vault::person_key_bytes(
        &org.to_string(),
        &p.account.to_string(),
        &public,
        &signer,
        at as u64,
    );
    let e = Enrolment {
        kind: "person".into(),
        public_key: public,
        sealed_private: vec![7; 160],
        sealed_nonce: vec![1; 12],
        kdf: Some((vec![2; 16], 19_456, 2, 1)),
        signer_key_fpr: signer,
        enrolled_at: at,
        signature: p.key.sign(&bytes).to_vec(),
        succession_sig: None,
    };
    with_auth(pool, ring, org, p.account, |tx, auth| {
        Box::pin(vault::enrol_key(tx, auth, e))
    })
    .await
    .expect("vault key")
}

fn a_wrap(seed: u8) -> Vec<u8> {
    let eph = SoftwareKey::random().unwrap().public_key();
    let mut w = Vec::new();
    crypto::lp(&mut w, &eph);
    crypto::lp(&mut w, &[seed; 12]);
    crypto::lp(&mut w, &[seed; 48]);
    w
}

fn a_share(
    org: OrganisationId,
    credential: &str,
    epoch: u32,
    sharer: &Person,
    holders: &[(&vault::KeyView, String)],
) -> ShareIn {
    let at = now_unix();
    let wraps: Vec<WrapIn> = holders
        .iter()
        .enumerate()
        .map(|(i, (k, _))| WrapIn {
            key_id: k.id.clone(),
            wrap: a_wrap(i as u8 + 1),
        })
        .collect();
    let recipients: Vec<vault::Recipient> = holders
        .iter()
        .zip(&wraps)
        .map(|((k, who), w)| vault::Recipient {
            who: who.clone(),
            key_fpr: k.fpr.clone().try_into().unwrap(),
            digest: vault::wrap_digest(&w.wrap),
        })
        .collect();
    let bytes = vault::share_bytes(
        &org.to_string(),
        credential,
        epoch,
        &recipients,
        &sharer.account.to_string(),
        &sharer.key.fingerprint(),
        at as u64,
    );
    ShareIn {
        at,
        sharer_key_fpr: sharer.key.fingerprint().to_vec(),
        signature: sharer.key.sign(&bytes).to_vec(),
        wraps,
        via_recovery: false,
    }
}

/// A design in the organisation, with one device element named on logins below.
async fn a_design(pool: &Pool, estate: &Estate) -> String {
    let scope = repo::create_scope(
        pool,
        estate.organisation,
        estate.steward.account,
        None,
        ScopeKind::Network,
        "net",
    )
    .await
    .expect("scope");
    fathom_server::designs::create_design(
        pool,
        estate.organisation,
        estate.steward.account,
        scope.id,
    )
    .await
    .expect("design")
    .to_string()
}

/// A login stored by `owner`, used on `(design, "dev-1")`, held by `holders`, then shared once
/// more (epoch 2) so A→B has a fresh key to consent to.
async fn a_login(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    owner: &Person,
    design: &str,
    holders: &[(&vault::KeyView, String)],
) -> vault::EntryView {
    let meta = Meta::clean(
        "core-sw admin",
        "login",
        vec![(design.to_string(), "dev-1".to_string())],
    )
    .unwrap();
    a_login_with(pool, ring, estate, owner, meta, holders).await
}

/// [`a_login`] with the metadata given.
async fn a_login_with(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    owner: &Person,
    meta: Meta,
    holders: &[(&vault::KeyView, String)],
) -> vault::EntryView {
    let org = estate.organisation;
    let id = format!("cred_{}", fathom_server::ids::new_ulid());
    let share = a_share(org, &id, 1, owner, holders);
    let id2 = id.clone();
    let made = with_auth(pool, ring, org, owner.account, |tx, auth| {
        Box::pin(async move {
            vault::create_entry(tx, auth, &id2, meta, vec![5; 64], vec![6; 12], share).await
        })
    })
    .await
    .expect("created");
    rotate(pool, ring, org, owner, &made, holders, "rotated").await
}

async fn rotate(
    pool: &Pool,
    ring: &KeyRing,
    org: OrganisationId,
    who: &Person,
    entry: &vault::EntryView,
    holders: &[(&vault::KeyView, String)],
    reason: &'static str,
) -> vault::EntryView {
    let share = a_share(org, &entry.id, entry.epoch as u32 + 1, who, holders);
    let (id, version) = (entry.id.clone(), entry.version);
    with_auth(pool, ring, org, who.account, |tx, auth| {
        Box::pin(async move {
            vault::new_epoch(
                tx,
                auth,
                &id,
                version,
                vec![9; 64],
                vec![6; 12],
                share,
                reason,
            )
            .await
        })
    })
    .await
    .expect("new epoch")
}

/// The owner's consent, signed over exactly what the server rebuilds.
fn consent(
    org: OrganisationId,
    entry: &vault::EntryView,
    owner: &Person,
    server_key_id: &str,
    epoch_before: i32,
) -> Consent {
    let at = now_unix();
    let recipients: Vec<vault::Recipient> = entry
        .holders
        .iter()
        .map(|h| vault::Recipient {
            who: h
                .account
                .clone()
                .unwrap_or_else(|| vault::RECOVERY_RECIPIENT.to_string()),
            key_fpr: h.fpr.clone().try_into().unwrap(),
            digest: h.digest.clone().try_into().unwrap(),
        })
        .collect();
    let bytes = vault_fathom::mode_change_bytes(
        &org.to_string(),
        &entry.id,
        "A",
        "B",
        epoch_before as u32,
        entry.epoch as u32,
        &owner.account.to_string(),
        &owner.key.fingerprint(),
        &recipients,
        server_key_id,
        at as u64,
        entry.share_seq as u64,
    );
    Consent {
        at,
        key_fpr: owner.key.fingerprint().to_vec(),
        signature: owner.key.sign(&bytes).to_vec(),
        epoch_before,
    }
}

fn the_login(password: &str) -> Vec<u8> {
    format!("{{\"n\":\"rack 4\",\"p\":\"{password}\",\"u\":\"admin\"}}\n").into_bytes()
}

#[allow(clippy::too_many_arguments)]
async fn turn_on(
    pool: &Pool,
    ring: &KeyRing,
    org: OrganisationId,
    who: &Person,
    fk: &Arc<FathomKey>,
    entry: &vault::EntryView,
    c: Consent,
    password: &str,
) -> Result<vault_fathom::FathomView, VaultError> {
    turn_on_with(pool, ring, org, who, fk, entry, c, the_login(password)).await
}

#[allow(clippy::too_many_arguments)]
async fn turn_on_with(
    pool: &Pool,
    ring: &KeyRing,
    org: OrganisationId,
    who: &Person,
    fk: &Arc<FathomKey>,
    entry: &vault::EntryView,
    c: Consent,
    copy: Vec<u8>,
) -> Result<vault_fathom::FathomView, VaultError> {
    let (id, version) = (entry.id.clone(), entry.version);
    let fk = Arc::clone(fk);
    with_auth(pool, ring, org, who.account, |tx, auth| {
        Box::pin(async move { vault_fathom::turn_on(tx, auth, &fk, &id, version, c, copy).await })
    })
    .await
}

#[allow(clippy::too_many_arguments)]
async fn use_it(
    pool: &Pool,
    ring: &KeyRing,
    org: OrganisationId,
    who: &Person,
    fk: &Arc<FathomKey>,
    credential: &str,
    design: &str,
    element: &str,
) -> Result<(String, String), VaultError> {
    let (id, d, e) = (
        credential.to_string(),
        design.to_string(),
        element.to_string(),
    );
    let fk = Arc::clone(fk);
    with_auth(pool, ring, org, who.account, |tx, auth| {
        Box::pin(async move {
            vault_fathom::use_login(tx, auth, &fk, &id, &d, &e, "autopopulate")
                .await
                .map(|l| (l.user.clone(), l.password.clone()))
        })
    })
    .await
}

async fn chain_types(org: OrganisationId) -> Vec<String> {
    let su = support::superuser_client_on_test_database().await;
    su.query(
        "SELECT entry_type FROM chain_entries WHERE chain_kind = 'org' AND chain_id = $1 ORDER BY seq",
        &[&org.to_string()],
    )
    .await
    .expect("chain")
    .iter()
    .map(|r| r.get(0))
    .collect()
}

// ---------------------------------------------------------------------------

#[tokio::test]
async fn only_the_owner_holding_it_consents_and_fathom_then_uses_it_only_where_it_is_marked() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let fk_id = fk.id().to_string();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let bob = a_member(&pool, &ring, &estate, "bob", None).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    enrol_vault(&pool, &ring, org, &bob).await;
    let design = a_design(&pool, &estate).await;
    let login = a_login(
        &pool,
        &ring,
        &estate,
        &alice,
        &design,
        &[(&a, alice.account.to_string())],
    )
    .await;
    assert_eq!(login.epoch, 2);

    // Not the owner: refused, however well signed.
    let c = consent(org, &login, &bob, &fk_id, 1);
    let refused = turn_on(&pool, &ring, org, &bob, &fk, &login, c, "S3cret-Pass!").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );

    // The owner, but consenting to a different server key: the signature does not verify.
    let c = consent(org, &login, &alice, "0000000000000000", 1);
    let refused = turn_on(&pool, &ring, org, &alice, &fk, &login, c, "S3cret-Pass!").await;
    assert!(
        matches!(refused, Err(VaultError::Authority(_))),
        "{refused:?}"
    );

    // No fresh key since: epoch_before must be an earlier epoch.
    let c = consent(org, &login, &alice, &fk_id, 2);
    let refused = turn_on(&pool, &ring, org, &alice, &fk, &login, c, "S3cret-Pass!").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );

    // Properly: held only by Alice, so it is in force at once.
    let c = consent(org, &login, &alice, &fk_id, 1);
    let on = turn_on(&pool, &ring, org, &alice, &fk, &login, c, "S3cret-Pass!")
        .await
        .expect("on");
    assert_eq!(on.state, "on");
    assert!(!on.countersign_needed);
    assert_eq!(on.server_key_id, fk_id);

    // Fathom uses it, on the device it is marked on, for Alice who can draw there.
    let used = use_it(&pool, &ring, org, &alice, &fk, &login.id, &design, "dev-1")
        .await
        .expect("used");
    assert_eq!(used, ("admin".to_string(), "S3cret-Pass!".to_string()));
    // Not on another device; not for Bob, who cannot draw on the design.
    let refused = use_it(&pool, &ring, org, &alice, &fk, &login.id, &design, "dev-2").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let refused = use_it(&pool, &ring, org, &bob, &fk, &login.id, &design, "dev-1").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    // Not under another vault.key: named, not a tag failure.
    let other = Arc::new(FathomKey::from_key(Key32::from_bytes([32; 32])));
    let refused = use_it(
        &pool, &ring, org, &alice, &other, &login.id, &design, "dev-1",
    )
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );

    // One read, filed on the chain after the mode change.
    let types = chain_types(org).await;
    let changed = types
        .iter()
        .position(|t| t == "vault_mode_changed")
        .expect("mode entry");
    let read = types
        .iter()
        .position(|t| t == "vault_read")
        .expect("read entry");
    assert!(changed < read);
    assert_eq!(types.iter().filter(|t| *t == "vault_read").count(), 1);
    let view = with_auth(&pool, &ring, org, alice.account, |tx, auth| {
        Box::pin(vault::overview(tx, auth))
    })
    .await
    .unwrap();
    let f = view
        .entries
        .iter()
        .find(|e| e.id == login.id)
        .unwrap()
        .fathom
        .clone()
        .unwrap();
    assert_eq!((f.state.as_str(), f.reads), ("on", 1));
    assert_eq!(f.last_purpose.as_deref(), Some("autopopulate"));

    // The password changes: Fathom's copy is out of date and is not used until a holder hands
    // it the new one.
    let changed = rotate(
        &pool,
        &ring,
        org,
        &alice,
        &login,
        &[(&a, alice.account.to_string())],
        "changed",
    )
    .await;
    let refused = use_it(&pool, &ring, org, &alice, &fk, &login.id, &design, "dev-1").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let id = changed.id.clone();
    let fk2 = Arc::clone(&fk);
    with_auth(&pool, &ring, org, alice.account, |tx, auth| {
        Box::pin(
            async move { vault_fathom::refresh(tx, auth, &fk2, &id, the_login("N3w-Pass!")).await },
        )
    })
    .await
    .expect("refreshed");
    let used = use_it(&pool, &ring, org, &alice, &fk, &login.id, &design, "dev-1")
        .await
        .expect("used again");
    assert_eq!(used.1, "N3w-Pass!");

    // An admin turns it off: Fathom's copy is emptied and never used again.
    let id = login.id.clone();
    let off = with_auth(&pool, &ring, org, estate.steward.account, |tx, auth| {
        Box::pin(async move { vault_fathom::turn_off(tx, auth, &id).await })
    })
    .await
    .expect("off");
    assert_eq!(off.state, "off");
    let refused = use_it(&pool, &ring, org, &alice, &fk, &login.id, &design, "dev-1").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let su = support::superuser_client_on_test_database().await;
    let len: i32 = su
        .query_one(
            "SELECT octet_length(copy_ct) FROM vault.fathom_copies WHERE organisation_id = $1 AND entry_id = $2",
            &[&org.to_string(), &login.id],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(len, 0, "off keeps no copy");
}

#[tokio::test]
async fn a_login_shared_with_other_people_waits_for_another_admin_to_countersign() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let fk_id = fk.id().to_string();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let bob = a_member(&pool, &ring, &estate, "bob", None).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let b = enrol_vault(&pool, &ring, org, &bob).await;
    let design = a_design(&pool, &estate).await;
    let login = a_login(
        &pool,
        &ring,
        &estate,
        &alice,
        &design,
        &[
            (&a, alice.account.to_string()),
            (&b, bob.account.to_string()),
        ],
    )
    .await;

    let c = consent(org, &login, &alice, &fk_id, 1);
    let waiting = turn_on(&pool, &ring, org, &alice, &fk, &login, c, "S3cret-Pass!")
        .await
        .expect("asked");
    assert_eq!(waiting.state, "waiting");
    assert!(waiting.countersign_needed);
    let refused = use_it(&pool, &ring, org, &alice, &fk, &login.id, &design, "dev-1").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "waiting is not in force: {refused:?}"
    );
    // Nor is a waiting copy refreshed: the admin countersigns the holders the owner named.
    let (id, fk2) = (login.id.clone(), Arc::clone(&fk));
    let refused = with_auth(&pool, &ring, org, alice.account, |tx, auth| {
        Box::pin(
            async move { vault_fathom::refresh(tx, auth, &fk2, &id, the_login("Other!")).await },
        )
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "a waiting copy is not refreshed: {refused:?}"
    );

    // Bob holds it but is no admin: they cannot countersign.
    let at = now_unix();
    let (id, bytes) = (login.id.clone(), waiting.consent_bytes.clone());
    let (fpr, sig) = (
        bob.key.fingerprint().to_vec(),
        bob.key.sign(&bytes).to_vec(),
    );
    let refused = with_auth(&pool, &ring, org, bob.account, |tx, auth| {
        Box::pin(async move { vault_fathom::countersign(tx, auth, &id, fpr, sig, at).await })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );

    // The steward signs the same statement: in force.
    let (id, fpr, sig) = (
        login.id.clone(),
        estate.steward.key.fingerprint().to_vec(),
        estate.steward.key.sign(&bytes).to_vec(),
    );
    let on = with_auth(&pool, &ring, org, estate.steward.account, |tx, auth| {
        Box::pin(async move { vault_fathom::countersign(tx, auth, &id, fpr, sig, at).await })
    })
    .await
    .expect("countersigned");
    assert_eq!(on.state, "on");
    assert_eq!(
        on.countersigned_by.as_deref(),
        Some(estate.steward.account.to_string().as_str())
    );
    let used = use_it(&pool, &ring, org, &alice, &fk, &login.id, &design, "dev-1")
        .await
        .expect("used");
    assert_eq!(used.1, "S3cret-Pass!");
    let types = chain_types(org).await;
    assert_eq!(
        types.iter().filter(|t| *t == "vault_mode_changed").count(),
        2,
        "consent and countersignature"
    );
}

#[tokio::test]
async fn fathoms_copy_is_never_stored_in_the_clear() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let design = a_design(&pool, &estate).await;
    let login = a_login(
        &pool,
        &ring,
        &estate,
        &alice,
        &design,
        &[(&a, alice.account.to_string())],
    )
    .await;
    let marker = format!("Mk-{}", fathom_server::ids::new_ulid());
    let c = consent(org, &login, &alice, &fk.id().to_string(), 1);
    turn_on(&pool, &ring, org, &alice, &fk, &login, c, &marker)
        .await
        .expect("on");
    let su = support::superuser_client_on_test_database().await;
    let hits: i64 = su
        .query_one(
            "SELECT count(*) FROM vault.fathom_copies \
             WHERE position(convert_to($1, 'UTF8') in copy_ct) > 0 \
                OR position(convert_to($1, 'UTF8') in consent_bytes) > 0",
            &[&marker],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(hits, 0);
}

// ---------------------------------------------------------------------------
// Breach checks (ADR-0071 part three, `vault_breach.rs`). Here beside Mode B because they share
// every fixture above.
// ---------------------------------------------------------------------------

use fathom_server::vault_breach::{self, Level, Policy};

fn level(enabled: bool, days: i32, action: &str) -> Level {
    Level {
        enabled,
        interval_days: days,
        action: action.into(),
    }
}

#[tokio::test]
async fn admins_set_the_policy_owners_mark_critical_and_only_holders_record_a_check() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let bob = a_member(&pool, &ring, &estate, "bob", None).await;
    let carol = a_member(&pool, &ring, &estate, "carol", None).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let b = enrol_vault(&pool, &ring, org, &bob).await;
    enrol_vault(&pool, &ring, org, &carol).await;
    let design = a_design(&pool, &estate).await;
    let holders = [
        (&a, alice.account.to_string()),
        (&b, bob.account.to_string()),
    ];
    let login = a_login(&pool, &ring, &estate, &alice, &design, &holders).await;

    // The policy is an admin's.
    let mut policy = Policy {
        organisation: Some(level(true, 30, "warn")),
        ..Policy::default()
    };
    policy.kinds.insert("snmp".into(), level(false, 30, "warn"));
    let p = policy.clone();
    let refused = with_auth(&pool, &ring, org, alice.account, |tx, auth| {
        Box::pin(async move { vault_breach::set_policy(tx, auth, p).await })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let p = policy.clone();
    let saved = with_auth(&pool, &ring, org, estate.steward.account, |tx, auth| {
        Box::pin(async move { vault_breach::set_policy(tx, auth, p).await })
    })
    .await
    .expect("an admin sets it");
    assert_eq!(saved, policy);
    // A nonsense interval is refused before anything is written.
    let mut bad = policy.clone();
    bad.organisation = Some(level(true, 0, "warn"));
    let refused = with_auth(&pool, &ring, org, estate.steward.account, |tx, auth| {
        Box::pin(async move { vault_breach::set_policy(tx, auth, bad).await })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::Malformed(_))),
        "{refused:?}"
    );
    // Dropping the SNMP override goes back to the organisation's level; nothing is deleted.
    let p = Policy {
        organisation: policy.organisation.clone(),
        ..Policy::default()
    };
    let saved = with_auth(&pool, &ring, org, estate.steward.account, |tx, auth| {
        Box::pin(async move { vault_breach::set_policy(tx, auth, p).await })
    })
    .await
    .expect("override dropped");
    assert!(saved.kinds.is_empty());
    assert_eq!(
        vault_breach::effective(&saved, "snmp", false).1,
        vault_breach::From::Organisation
    );

    // Critical is the owner's or an admin's to mark.
    let id = login.id.clone();
    let refused = with_auth(&pool, &ring, org, bob.account, |tx, auth| {
        Box::pin(async move { vault_breach::set_critical(tx, auth, &id, true).await })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let id = login.id.clone();
    with_auth(&pool, &ring, org, alice.account, |tx, auth| {
        Box::pin(async move { vault_breach::set_critical(tx, auth, &id, true).await })
    })
    .await
    .expect("the owner marks it");

    // A check is recorded only by someone holding it, at its current epoch.
    let (id, epoch) = (login.id.clone(), login.epoch);
    let refused = with_auth(&pool, &ring, org, carol.account, |tx, auth| {
        Box::pin(async move { vault_breach::record(tx, auth, &id, epoch, true).await })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let id = login.id.clone();
    let refused = with_auth(&pool, &ring, org, bob.account, |tx, auth| {
        Box::pin(async move { vault_breach::record(tx, auth, &id, epoch - 1, true).await })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let id = login.id.clone();
    let found = with_auth(&pool, &ring, org, bob.account, |tx, auth| {
        Box::pin(async move { vault_breach::record(tx, auth, &id, epoch, true).await })
    })
    .await
    .expect("a holder records it");
    assert!(found.found);

    let view = with_auth(&pool, &ring, org, alice.account, |tx, auth| {
        Box::pin(vault::overview(tx, auth))
    })
    .await
    .unwrap();
    let e = view.entries.iter().find(|e| e.id == login.id).unwrap();
    assert!(e.critical);
    assert_eq!(e.breach.as_ref().map(|r| r.found), Some(true));
    assert_eq!(view.breach_policy, saved);

    // A changed password starts unchecked.
    let changed = rotate(&pool, &ring, org, &alice, &login, &holders, "changed").await;
    assert!(changed.breach.is_none());

    // Each change of policy and mark is on the organisation's history.
    let types = chain_types(org).await;
    assert_eq!(
        types
            .iter()
            .filter(|t| *t == "vault_breach_policy_set")
            .count(),
        3
    );
}

// ---------------------------------------------------------------------------
// Device reading (ADR-0082 §4.1; migration 0073)
// ---------------------------------------------------------------------------

/// An SNMP login, ticked read-only or not, naming SHA-256, marked on `dev-1`, in force for
/// Fathom with its own privacy password.
#[allow(clippy::too_many_arguments)]
async fn an_snmp_login(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    owner: &Person,
    held: &vault::KeyView,
    fk: &Arc<FathomKey>,
    design: &str,
    read_only: bool,
) -> vault::EntryView {
    let org = estate.organisation;
    let meta = Meta::clean(
        "core-ro",
        "snmp",
        vec![(design.to_string(), "dev-1".to_string())],
    )
    .unwrap()
    .with_read_only(read_only)
    .with_snmp_auth(Some("sha256"))
    .unwrap();
    let login = a_login_with(
        pool,
        ring,
        estate,
        owner,
        meta,
        &[(held, owner.account.to_string())],
    )
    .await;
    let c = consent(org, &login, owner, &fk.id().to_string(), 1);
    let copy =
        b"{\"n\":\"\",\"p\":\"authpassword256\",\"u\":\"fathom256\",\"x\":\"privpassword256\"}\n"
            .to_vec();
    turn_on_with(pool, ring, org, owner, fk, &login, c, copy)
        .await
        .expect("on");
    login
}

#[allow(clippy::too_many_arguments)]
async fn use_to_read(
    pool: &Pool,
    ring: &KeyRing,
    org: OrganisationId,
    who: &Person,
    fk: &Arc<FathomKey>,
    credential: &str,
    design: &str,
    element: &str,
    by_range: bool,
) -> Result<(String, String, Option<String>, String), VaultError> {
    let (id, d, e) = (
        credential.to_string(),
        design.to_string(),
        element.to_string(),
    );
    let fk = Arc::clone(fk);
    with_auth(pool, ring, org, who.account, |tx, auth| {
        Box::pin(async move {
            vault_fathom::use_login_to_read(tx, auth, &fk, &id, &d, &e, by_range, Protocol::Snmp)
                .await
                .map(|(l, a)| {
                    (
                        l.user.clone(),
                        l.password.clone(),
                        l.privacy.clone(),
                        a.unwrap_or_default(),
                    )
                })
        })
    })
    .await
}

#[tokio::test]
async fn a_device_is_read_only_with_a_read_only_snmp_login_marked_on_it_or_set_for_its_range() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let design = a_design(&pool, &estate).await;

    let ro = an_snmp_login(&pool, &ring, &estate, &alice, &a, &fk, &design, true).await;
    let used = use_to_read(
        &pool, &ring, org, &alice, &fk, &ro.id, &design, "dev-1", false,
    )
    .await
    .expect("read-only, marked");
    assert_eq!(
        used,
        (
            "fathom256".to_string(),
            "authpassword256".to_string(),
            Some("privpassword256".to_string()),
            "sha256".to_string()
        )
    );
    // Not marked on dev-2, unless it is the login the Steward set for the range.
    let refused = use_to_read(
        &pool, &ring, org, &alice, &fk, &ro.id, &design, "dev-2", false,
    )
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    use_to_read(
        &pool, &ring, org, &alice, &fk, &ro.id, &design, "dev-2", true,
    )
    .await
    .expect("the range's login");

    // Without the read-only tick it is never used to read, and nothing is filed for it.
    let before = chain_types(org).await.len();
    let rw = an_snmp_login(&pool, &ring, &estate, &alice, &a, &fk, &design, false).await;
    let after_made = chain_types(org).await.len();
    let refused = use_to_read(
        &pool, &ring, org, &alice, &fk, &rw.id, &design, "dev-1", false,
    )
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    assert!(after_made > before);
    assert_eq!(
        chain_types(org).await.len(),
        after_made,
        "a refusal files nothing"
    );

    // An ordinary login is not an SNMP one.
    let plain = a_login(
        &pool,
        &ring,
        &estate,
        &alice,
        &design,
        &[(&a, alice.account.to_string())],
    )
    .await;
    let c = consent(org, &plain, &alice, &fk.id().to_string(), 1);
    turn_on(&pool, &ring, org, &alice, &fk, &plain, c, "S3cret-Pass!")
        .await
        .expect("on");
    let refused = use_to_read(
        &pool, &ring, org, &alice, &fk, &plain.id, &design, "dev-1", true,
    )
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );

    // Over SSH it is the other way round: a login, ticked read-only, and never an SNMP one.
    let ssh_meta = Meta::clean(
        "srx-ro",
        "login",
        vec![(design.to_string(), "dev-1".to_string())],
    )
    .unwrap()
    .with_read_only(true);
    let ssh = a_login_with(
        &pool,
        &ring,
        &estate,
        &alice,
        ssh_meta,
        &[(&a, alice.account.to_string())],
    )
    .await;
    let c = consent(org, &ssh, &alice, &fk.id().to_string(), 1);
    turn_on(&pool, &ring, org, &alice, &fk, &ssh, c, "read-only-pw-7Qx")
        .await
        .expect("on");
    let over_ssh = |credential: String| {
        let fk = Arc::clone(&fk);
        let d = design.clone();
        with_auth(&pool, &ring, org, alice.account, move |tx, auth| {
            Box::pin(async move {
                vault_fathom::use_login_to_read(
                    tx,
                    auth,
                    &fk,
                    &credential,
                    &d,
                    "dev-1",
                    false,
                    Protocol::Ssh,
                )
                .await
                .map(|(l, a)| (l.password.clone(), a))
            })
        })
    };
    let (password, auth_name) = over_ssh(ssh.id.clone()).await.expect("an SSH login");
    assert_eq!(password, "read-only-pw-7Qx");
    assert_eq!(auth_name, None, "an SSH login names no SNMP authentication");
    let refused = over_ssh(ro.id.clone()).await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "an SNMP login is not an SSH one: {refused:?}"
    );
    let refused = over_ssh(plain.id.clone()).await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "a login without the read-only tick is never used: {refused:?}"
    );

    // MD5 has no spelling; a non-SNMP login names no SNMP authentication.
    let m = Meta::clean("x", "snmp", vec![]).unwrap();
    assert!(m.clone().with_snmp_auth(Some("md5")).is_err());
    assert!(Meta::clean("x", "login", vec![])
        .unwrap()
        .with_snmp_auth(Some("sha256"))
        .is_err());
}

/// A design with one device at `address`, in a new folder of its own; the folder and the design.
async fn a_design_with_a_device_at(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    seed: u128,
    address: &str,
) -> (repo::ScopeId, String) {
    use fathom_graph::{
        Actor, Confidence, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
    };
    use fathom_id::Ulid;
    use fathom_ir::generated::ir_types::{DeviceField, NodeKind};
    use fathom_ir::scalar;
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(fathom_graph::BatchId(Ulid(seed * 10)), "device")
        .unwrap();
    let device = g
        .insert_node(NodeKind::Device, Ulid(seed * 10 + 1), prov.clone())
        .unwrap();
    g.set_field(
        device.into(),
        DeviceField::ManagementAddress.key(),
        scalar::IpAddr(address.parse().expect("an address")),
        prov,
    )
    .unwrap();
    g.end_batch().unwrap();
    let plain = fathom_workspace::write_plain(&g).unwrap();
    a_saved_design(pool, ring, estate, &plain).await
}

/// `plain` saved as a design in a folder of its own. Answers the folder and the design.
async fn a_saved_design(
    pool: &Pool,
    ring: &KeyRing,
    estate: &Estate,
    plain: &[u8],
) -> (repo::ScopeId, String) {
    let steward = estate.steward.account;
    let scope = repo::create_scope(
        pool,
        estate.organisation,
        steward,
        None,
        ScopeKind::Network,
        &unique("folder"),
    )
    .await
    .expect("folder")
    .id;
    let design = fathom_server::designs::create_design(pool, estate.organisation, steward, scope)
        .await
        .expect("design");
    let schema = fathom_ir::generated::ir_types::SCHEMA_VERSION
        .strip_prefix("0.")
        .and_then(|m| m.parse().ok())
        .unwrap();
    fathom_server::designs::write_version(
        pool,
        ring,
        estate.organisation,
        steward,
        design,
        plain,
        schema,
    )
    .await
    .expect("saved");
    (scope, design.to_string())
}

/// **A range's login is never opened for someone at an address that is also drawn in a design
/// they cannot read, whatever way the address is written there** (security audit 2026-12-21,
/// finding 3). A login marked on the device itself still is.
#[tokio::test]
async fn a_ranges_login_stays_shut_where_the_address_is_drawn_out_of_sight() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let (own_folder, own) =
        a_design_with_a_device_at(&pool, &ring, &estate, 9_401, "10.20.0.9").await;
    a_design_with_a_device_at(&pool, &ring, &estate, 9_402, "::ffff:10.20.0.9").await;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let bob = a_member_in(
        &pool,
        &ring,
        &estate,
        "bob",
        Some(own_folder),
        Capability::Draw,
    )
    .await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    // Marked on `dev-1` of the design, set for the range, and used here on `dev-2`.
    let login = an_snmp_login(&pool, &ring, &estate, &alice, &a, &fk, &own, true).await;

    let attempt = |who: &Person, element: &str, address: &str, in_range: bool| {
        let mut t = target(&own, address);
        t.element = element.to_string();
        t.range.login = in_range.then(|| login.id.clone());
        let (fk, id) = (Arc::clone(&fk), login.id.clone());
        with_auth(&pool, &ring, org, who.account, move |tx, auth| {
            Box::pin(async move {
                device_reading::withhold_range_login(tx, auth, None, &mut t).await?;
                device_reading::open_login(tx, auth, &fk, &t, Protocol::Snmp, &id)
                    .await
                    .map(|(l, _)| l.user.clone())
            })
        })
    };
    attempt(&alice, "dev-2", "10.20.0.9", true)
        .await
        .expect("alice can read both designs");
    attempt(&bob, "dev-2", "10.20.0.10", true)
        .await
        .expect("an address drawn nowhere else");
    let filed = chain_types(org).await.len();
    let refused = attempt(&bob, "dev-2", "10.20.0.9", true).await;
    let none = attempt(&bob, "dev-2", "10.20.0.9", false).await;
    assert!(matches!(none, Err(VaultError::NotAllowed(_))), "{none:?}");
    assert_eq!(format!("{refused:?}"), format!("{none:?}"));
    assert_eq!(chain_types(org).await.len(), filed, "nothing was opened");
    attempt(&bob, "dev-1", "10.20.0.9", true)
        .await
        .expect("marked on the device by the person who holds it");
}

/// A design with one NAT pool from `lo` to `hi`, or of `lo` alone when `hi` is empty, in plain.
fn a_pool_design(seed: u128, lo: &str, hi: &str) -> Vec<u8> {
    use fathom_ir::generated::ir_types::{NatPoolField, NodeKind};
    let mut fields = vec![(NatPoolField::Address.key(), lo)];
    if !hi.is_empty() {
        fields.push((NatPoolField::AddressTo.key(), hi));
    }
    a_design_of_one(seed, NodeKind::NatPool, &fields)
}

/// A design with one thing of `kind` and these fields, in plain.
fn a_design_of_one(
    seed: u128,
    kind: fathom_ir::generated::ir_types::NodeKind,
    fields: &[(fathom_ir::bag::FieldKey, &str)],
) -> Vec<u8> {
    use fathom_graph::{
        Actor, Confidence, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
    };
    use fathom_id::Ulid;
    let prov = ProvenanceRecord {
        id: ProvenanceId(Ulid(seed * 10 + 2)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(seed * 10 + 3))),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut g = Graph::new();
    g.begin_batch(fathom_graph::BatchId(Ulid(seed * 10)), "one thing")
        .unwrap();
    let pool = g
        .insert_node(kind, Ulid(seed * 10 + 1), prov.clone())
        .unwrap();
    for (key, value) in fields.iter().copied() {
        let value = fathom_canon::Json::Str(value.to_string());
        let boxed = fathom_ir::generated::accessors::slot_from_canon(key, &value).unwrap();
        g.set_field_boxed(pool.into(), key, boxed, prov.clone())
            .unwrap();
    }
    g.end_batch().unwrap();
    fathom_workspace::write_plain(&g).unwrap()
}

/// A NAT pool written as one prefix is every address the prefix covers.
#[test]
fn a_nat_pools_prefix_counts_for_every_address_in_it() {
    let (_, _, drawn) = estate::rows_of(&a_pool_design(9_601, "10.20.4.0/22", "")).unwrap();
    for (address, held) in [
        ("10.20.4.0", true),
        ("10.20.6.77", true),
        ("10.20.7.255", true),
        ("10.20.8.0", false),
    ] {
        assert_eq!(drawn.contains(address.parse().unwrap()), held, "{address}");
    }
    let (_, _, one) = estate::rows_of(&a_pool_design(9_602, "10.20.4.9/32", "")).unwrap();
    assert!(one.contains("10.20.4.9".parse().unwrap()));
    assert!(!one.contains("10.20.4.8".parse().unwrap()));
}

/// An overlay network's range is every address its members are given; a range written as its
/// note or its name is words, and draws nothing.
#[test]
fn an_overlays_range_counts_whole_and_its_note_and_name_not_at_all() {
    use fathom_ir::generated::ir_types::{NodeKind, OverlayNetworkField as F};
    let drawn = |fields: &[(fathom_ir::bag::FieldKey, &str)]| {
        let plain = a_design_of_one(9_603, NodeKind::OverlayNetwork, fields);
        estate::rows_of(&plain).unwrap().2
    };
    let network = drawn(&[(F::Range.key(), "100.64.0.0/10")]);
    assert!(network.contains("100.64.0.0".parse().unwrap()));
    assert!(network.contains("100.127.3.9".parse().unwrap()));
    assert!(!network.contains("100.128.0.0".parse().unwrap()));
    let every = "0.0.0.0-255.255.255.255";
    assert!(drawn(&[(F::Name.key(), every)]).is_empty());
    assert!(drawn(&[(F::Note.key(), every)]).is_empty());
}

/// **A drawn range counts for every address in it, whatever its length, read from the design or
/// from the index; and a hidden design that cannot be read shuts the range's login but not a
/// login marked on the device** (the re-check of PR #538, 2026-12-22).
#[tokio::test]
async fn a_long_drawn_range_and_an_unreadable_design_shut_the_ranges_login_only() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let (own_folder, own) =
        a_design_with_a_device_at(&pool, &ring, &estate, 9_501, "10.20.0.9").await;
    let plain = a_pool_design(9_502, "10.20.0.0/32", "10.20.7.255/32");
    let (_, hidden) = a_saved_design(&pool, &ring, &estate, &plain).await;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let bob = a_member_in(
        &pool,
        &ring,
        &estate,
        "bob",
        Some(own_folder),
        Capability::Draw,
    )
    .await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let login = an_snmp_login(&pool, &ring, &estate, &alice, &a, &fk, &own, true).await;
    let attempt = |element: &str, address: &str| {
        let mut t = target(&own, address);
        t.element = element.to_string();
        t.range.login = Some(login.id.clone());
        let (fk, id) = (Arc::clone(&fk), login.id.clone());
        with_auth(&pool, &ring, org, bob.account, move |tx, auth| {
            Box::pin(async move {
                device_reading::withhold_range_login(tx, auth, None, &mut t).await?;
                device_reading::open_login(tx, auth, &fk, &t, Protocol::Snmp, &id)
                    .await
                    .map(|_| ())
            })
        })
    };
    for indexed in [false, true] {
        if indexed {
            let (plain, hidden) = (plain.clone(), hidden.clone());
            with_auth(&pool, &ring, org, alice.account, move |tx, auth| {
                Box::pin(async move {
                    let keys = estate::IndexKeys::derive(auth.tenant_key, &org.to_string());
                    let (rows, tags, drawn) = estate::rows_of(&plain).unwrap();
                    let org = org.to_string();
                    estate::replace_design(tx, &keys, &org, &hidden, 1, &rows, &tags, &drawn)
                        .await
                        .unwrap();
                    Ok::<(), VaultError>(())
                })
            })
            .await
            .expect("indexed");
        }
        for inside in ["10.20.0.0", "10.20.0.50", "10.20.3.9", "10.20.7.255"] {
            let refused = attempt("dev-2", inside).await;
            assert!(
                matches!(refused, Err(VaultError::NotAllowed(_))),
                "{inside}, indexed {indexed}: {refused:?}"
            );
        }
        attempt("dev-2", "10.20.8.0")
            .await
            .expect("just past the range");
    }

    let plain = a_pool_design(9_503, "192.0.2.1/32", "192.0.2.2/32");
    let (_, broken) = a_saved_design(&pool, &ring, &estate, &plain).await;
    attempt("dev-2", "10.20.8.0")
        .await
        .expect("a readable design that does not hold it");
    let su = support::superuser_client_on_test_database().await;
    su.batch_execute("SET session_replication_role = replica")
        .await
        .unwrap();
    let changed = su
        .execute(
            "UPDATE design_payload SET ciphertext = '\\x00' WHERE design_id = $1",
            &[&broken],
        )
        .await
        .unwrap();
    assert_eq!(changed, 1);
    let refused = attempt("dev-2", "10.20.8.0").await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    attempt("dev-1", "10.20.8.0")
        .await
        .expect("a login marked on the device");
}

fn target(design: &str, address: &str) -> device_reading::Target {
    device_reading::Target {
        design: design.to_string(),
        element: "dev-1".to_string(),
        address: address.parse().unwrap(),
        range: fathom_server::device_read::Range::parse("10.20.0.0/24", None, None).unwrap(),
        platform: Some("junos-srx".to_string()),
    }
}

async fn as_who<T: 'static, F>(
    pool: &Pool,
    ring: &KeyRing,
    org: OrganisationId,
    who: &Person,
    f: F,
) -> T
where
    F: for<'a> FnOnce(
            &'a Transaction<'a>,
            &'a Authority<'a>,
            device_reading::ReadingKeys,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'a>>
        + 'static,
{
    with_auth(pool, ring, org, who.account, |tx, auth| {
        let keys =
            device_reading::ReadingKeys::derive(auth.tenant_key, &auth.ctx.tenant().to_string());
        f(tx, auth, keys)
    })
    .await
}

fn parse(text: &str) -> fathom_canon::Json {
    fathom_canon::Json::parse_canonical(
        &fathom_server::foreign_json::parse(text.as_bytes())
            .unwrap()
            .to_canonical_bytes(),
    )
    .unwrap()
}

#[tokio::test]
async fn an_agent_is_confirmed_before_any_login_and_what_a_device_said_is_kept_sealed() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let design = a_design(&pool, &estate).await;
    let t = target(&design, "10.20.0.14");

    // Seen, then a wrong last 8, then the right ones.
    let t1 = t.clone();
    let seen = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(
                tx,
                auth,
                &keys,
                &t1,
                Protocol::Snmp,
                "80000009030001c2b3d4e5f60a",
                None,
            )
            .await
        })
    })
    .await
    .expect("seen");
    assert_eq!(seen.state, "seen");
    let t1 = t.clone();
    let wrong = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Snmp, "3d4e5f6a").await
        })
    })
    .await;
    assert!(matches!(wrong, Err(VaultError::NotAllowed(_))), "{wrong:?}");
    let t1 = t.clone();
    let ok = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Snmp, "d4e5f60a").await
        })
    })
    .await
    .expect("typed");
    assert_eq!(ok.state, "approved");

    // The same agent again stays approved; another id is `changed`, keeping the approved one.
    let t1 = t.clone();
    let again = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(
                tx,
                auth,
                &keys,
                &t1,
                Protocol::Snmp,
                "80000009030001c2b3d4e5f60a",
                None,
            )
            .await
        })
    })
    .await
    .unwrap();
    assert_eq!(again.state, "approved");
    let t1 = t.clone();
    let changed = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(
                tx,
                auth,
                &keys,
                &t1,
                Protocol::Snmp,
                "8000000903000a11b2c3d4e5f6",
                None,
            )
            .await
        })
    })
    .await
    .unwrap();
    assert_eq!(changed.state, "changed");
    assert_eq!(
        changed.previous.as_deref(),
        Some("80000009030001c2b3d4e5f60a")
    );

    // A second device seen for the first time. Alice is no Steward: no list for her.
    let t2 = target(&design, "10.20.0.15");
    as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(
                tx,
                auth,
                &keys,
                &t2,
                Protocol::Snmp,
                "80000009030001c2b3d4e57a11",
                None,
            )
            .await
        })
    })
    .await
    .unwrap();
    let refused = as_who(&pool, &ring, org, &alice, |tx, auth, keys| {
        Box::pin(async move { device_reading::waiting(tx, auth, &keys).await })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let list = as_who(&pool, &ring, org, &estate.steward, |tx, auth, keys| {
        Box::pin(async move { device_reading::waiting(tx, auth, &keys).await })
    })
    .await
    .expect("the Steward's list");
    assert_eq!(list.len(), 2);

    // The changed one never goes with the rest; on its own, it does. One entry per batch.
    let both: Vec<std::net::IpAddr> =
        vec!["10.20.0.14".parse().unwrap(), "10.20.0.15".parse().unwrap()];
    let refused = as_who(&pool, &ring, org, &estate.steward, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_batch(tx, auth, &keys, Protocol::Snmp, &both).await
        })
    })
    .await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "{refused:?}"
    );
    let one: Vec<std::net::IpAddr> = vec!["10.20.0.15".parse().unwrap()];
    let n = as_who(&pool, &ring, org, &estate.steward, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_batch(tx, auth, &keys, Protocol::Snmp, &one).await
        })
    })
    .await
    .unwrap();
    assert_eq!(n, 1);
    let types = chain_types(org).await;
    assert_eq!(
        types
            .iter()
            .filter(|t| *t == "device_read_engine_approved")
            .count(),
        2,
        "one typed, one batch"
    );

    // A read kept: through the gate, sealed, filed, the latest shown in full.
    let answer = parse(
        r#"{"outcome":"read","engineId":"80000009030001c2b3d4e5f60a","reader":"local","durationMs":4200,"incomplete":[],"failed":{},
            "reading":{"system":{"name":"access-sw3","descr":"Cisco IOS XE 17.12.3"},
                       "interfaces":[{"ifIndex":7,"descr":"Gi1/0/7","alias":"enable secret cisco123"},{"ifIndex":8,"descr":"Gi1/0/8","alias":"MARKER-AP-2F-east"}]}}"#,
    );
    for _ in 0..2 {
        let body = device_reading::kept(&answer, "device");
        let t1 = t.clone();
        as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
            Box::pin(async move {
                device_reading::store(tx, auth, &keys, &t1, "device", "cred_x", &body).await
            })
        })
        .await
        .expect("stored");
    }
    let mac = |macs: &str| {
        parse(&format!(
            r#"{{"outcome":"read","reading":{{"lldp":[{{"ifIndex":48,"capEnabled":["bridge"]}}],"mac":[{macs}],"arp":[]}}}}"#
        ))
    };
    for a in [
        mac(r#"{"mac":"aa","ifIndex":7},{"mac":"up","ifIndex":48}"#),
        mac(r#"{"mac":"aa","ifIndex":7},{"mac":"bb","ifIndex":9}"#),
    ] {
        let body = device_reading::kept(&a, "macarp");
        let t1 = t.clone();
        as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
            Box::pin(async move {
                device_reading::store(tx, auth, &keys, &t1, "macarp", "cred_x", &body).await
            })
        })
        .await
        .expect("stored");
    }
    let d = design.clone();
    as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::dismiss(tx, auth, &keys, &d, "dev-1", "port:7:alias", "AP-2F-east")
                .await
        })
    })
    .await
    .expect("dismissed");
    let d = design.clone();
    let panel = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move { device_reading::panel(tx, auth, &keys, &d, "dev-1").await })
    })
    .await
    .expect("panel");
    let text = String::from_utf8(panel.to_canonical_bytes()).unwrap();
    assert!(!text.contains("cisco123"), "the gate ran before storing");
    assert!(text.contains("MARKER-AP-2F-east"));
    assert!(
        text.contains(r#""macArpChanges":{"arp":{"gone":0,"new":0},"mac":{"gone":0,"new":1}}"#),
        "{text}"
    );
    assert!(
        text.contains(r#""macLeftOut":0"#),
        "the newest table's uplink row is gone already"
    );
    assert!(text.contains(r#""field":"port:7:alias""#));
    let fathom_canon::Json::Obj(p) = &panel else {
        panic!()
    };
    let fathom_canon::Json::Arr(readings) = &p["readings"] else {
        panic!()
    };
    assert_eq!(readings.len(), 2);
    let full = |r: &fathom_canon::Json| matches!(r, fathom_canon::Json::Obj(m) if m.contains_key("reading"));
    assert!(
        full(&readings[0]) && !full(&readings[1]),
        "only the latest in full"
    );

    // Nothing a device said is in the clear anywhere.
    let su = support::superuser_client_on_test_database().await;
    for table in [
        "device_readings",
        "device_read_engines",
        "device_read_dismissals",
    ] {
        let rows = su
            .query(
                &format!("SELECT t::text FROM {table} t WHERE organisation_id = $1"),
                &[&org.to_string()],
            )
            .await
            .unwrap();
        assert!(!rows.is_empty(), "{table}");
        for r in rows {
            let row: String = r.get(0);
            for marker in [
                "MARKER",
                "10.20.0.14",
                "access-sw3",
                "80000009030001c2b3d4e5f60a",
                "AP-2F-east",
            ] {
                assert!(!row.contains(marker), "{table}: {marker}");
            }
        }
    }
    let types = chain_types(org).await;
    assert_eq!(types.iter().filter(|t| *t == "device_read_done").count(), 4);
    assert_eq!(
        types
            .iter()
            .filter(|t| *t == "device_read_dismissed")
            .count(),
        1
    );
}

/// ADR-0082 §4.4: an SSH host key is confirmed like an engine id, kept apart from the SNMP agent
/// at the same address, and a changed key is never approved with the rest of a range.
#[tokio::test]
async fn a_host_key_is_confirmed_on_its_own_and_apart_from_the_snmp_agent() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let design = a_design(&pool, &estate).await;
    let t = target(&design, "10.20.0.21");
    // The reader's test server's key, as `ssh-keygen -l` printed it.
    let fp = "SHA256:/d1tvcieVX3qdA57VhyjGjMJOESBaYv/AxSs54GFg+0";

    let t1 = t.clone();
    let seen = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(
                tx,
                auth,
                &keys,
                &t1,
                Protocol::Ssh,
                fp,
                Some("ssh-ed25519"),
            )
            .await
        })
    })
    .await
    .expect("seen");
    assert_eq!(
        (seen.state.as_str(), seen.protocol),
        ("seen", Protocol::Ssh)
    );
    assert_eq!(seen.key_type.as_deref(), Some("ssh-ed25519"));

    // The SNMP agent at the same address is a different row, still unknown.
    let t1 = t.clone();
    let snmp = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::identity_at(
                tx,
                &keys,
                &auth.ctx.tenant().to_string(),
                Protocol::Snmp,
                t1.address,
            )
            .await
        })
    })
    .await
    .unwrap();
    assert!(snmp.is_none(), "{snmp:?}");

    // Capitals count in base64.
    let t1 = t.clone();
    let wrong = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Ssh, "S54GFG+0").await
        })
    })
    .await;
    assert!(matches!(wrong, Err(VaultError::NotAllowed(_))), "{wrong:?}");
    let t1 = t.clone();
    let ok = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Ssh, "s54GFg+0").await
        })
    })
    .await
    .expect("typed");
    assert_eq!(ok.state, "approved");

    // Alice can draw and is no Steward. The key she confirmed is good for a login marked on the
    // device, which its holder chose to use there; it is not good for the range's login, whose
    // password SSH would hand to whatever holds that key.
    assert!(!ok.by_steward);
    assert!(!device_reading::range_login_waits_for_a_steward(
        Protocol::Ssh,
        false,
        Some(&ok)
    ));
    assert!(device_reading::range_login_waits_for_a_steward(
        Protocol::Ssh,
        true,
        Some(&ok)
    ));
    assert!(device_reading::range_login_waits_for_a_steward(
        Protocol::Ssh,
        true,
        None
    ));
    // The Steward types the same characters, and it is kept as theirs.
    let t1 = t.clone();
    let theirs = as_who(&pool, &ring, org, &estate.steward, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Ssh, "s54GFg+0").await?;
            device_reading::identity_at(
                tx,
                &keys,
                &auth.ctx.tenant().to_string(),
                Protocol::Ssh,
                t1.address,
            )
            .await
        })
    })
    .await
    .expect("the Steward's")
    .expect("kept");
    assert!(theirs.by_steward);
    assert!(!device_reading::range_login_waits_for_a_steward(
        Protocol::Ssh,
        true,
        Some(&theirs)
    ));
    // Alice typing again does not take that away.
    let t1 = t.clone();
    let still = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Ssh, "s54GFg+0").await
        })
    })
    .await
    .expect("typed again");
    assert!(still.by_steward);

    // A new key is `changed`, keeps the confirmed one, and the Steward sees it marked SSH.
    let t1 = t.clone();
    let changed = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(
                tx,
                auth,
                &keys,
                &t1,
                Protocol::Ssh,
                "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                Some("ssh-ed25519"),
            )
            .await
        })
    })
    .await
    .unwrap();
    assert_eq!(changed.state, "changed");
    assert_eq!(changed.previous.as_deref(), Some(fp));
    let list = as_who(&pool, &ring, org, &estate.steward, |tx, auth, keys| {
        Box::pin(async move { device_reading::waiting(tx, auth, &keys).await })
    })
    .await
    .expect("the Steward's list");
    assert_eq!(list.len(), 1);
    let shown = String::from_utf8(list[0].to_json().to_canonical_bytes()).unwrap();
    assert!(shown.contains(r#""protocol":"ssh""#), "{shown}");
    assert!(shown.contains(r#""hostKey":"SHA256:AAAA"#), "{shown}");

    // Approving it as an SNMP agent finds nothing; as a host key, on its own, it goes.
    let one: Vec<std::net::IpAddr> = vec!["10.20.0.21".parse().unwrap()];
    let as_snmp = one.clone();
    let refused = as_who(&pool, &ring, org, &estate.steward, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_batch(tx, auth, &keys, Protocol::Snmp, &as_snmp).await
        })
    })
    .await;
    assert!(matches!(refused, Err(VaultError::NotFound)), "{refused:?}");
    let n = as_who(&pool, &ring, org, &estate.steward, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::approve_batch(tx, auth, &keys, Protocol::Ssh, &one).await
        })
    })
    .await
    .unwrap();
    assert_eq!(n, 1);

    // A key a member confirmed is the Steward's once the Steward approves its address.
    let t2 = target(&design, "10.20.0.22");
    let t1 = t2.clone();
    let members = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(
                tx,
                auth,
                &keys,
                &t1,
                Protocol::Ssh,
                fp,
                Some("ssh-ed25519"),
            )
            .await?;
            device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Ssh, "s54GFg+0").await
        })
    })
    .await
    .expect("the member's");
    assert!(members.state == "approved" && !members.by_steward);
    let one: Vec<std::net::IpAddr> = vec![t2.address];
    let t1 = t2.clone();
    let after = as_who(&pool, &ring, org, &estate.steward, move |tx, auth, keys| {
        Box::pin(async move {
            let n = device_reading::approve_batch(tx, auth, &keys, Protocol::Ssh, &one).await?;
            let now = device_reading::identity_at(
                tx,
                &keys,
                &auth.ctx.tenant().to_string(),
                Protocol::Ssh,
                t1.address,
            )
            .await?;
            Ok::<_, VaultError>((n, now))
        })
    })
    .await
    .expect("approved");
    assert_eq!(after.0, 1);
    assert!(after.1.expect("kept").by_steward);
}

/// Sign-off r117, finding 10: a login the device refused waits before Fathom sends it there
/// again, longer each time in a row; a read that works, or the login changed in the vault, ends
/// the wait. The wait is per device and per login, and SSH and SNMP are kept apart.
#[tokio::test]
async fn a_refused_login_waits_longer_each_time_and_a_changed_login_does_not() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let design = a_design(&pool, &estate).await;
    let login = a_login(
        &pool,
        &ring,
        &estate,
        &alice,
        &design,
        &[(&a, alice.account.to_string())],
    )
    .await;
    let t = target(&design, "10.20.0.31");
    let id = login.id.clone();

    let now = || now_unix() * 1000;

    assert_eq!(
        waits(&pool, &ring, org, &alice, &t, &id, Protocol::Ssh).await,
        None
    );

    // First refusal: a minute.
    let w1 = refuse(&pool, &ring, org, &alice, &t, &id).await;
    assert_eq!(w1.refusals, 1);
    assert!((w1.until_ms - now() - 60_000).abs() < 5_000, "{w1:?}");
    assert_eq!(
        waits(&pool, &ring, org, &alice, &t, &id, Protocol::Ssh).await,
        Some(w1.clone())
    );
    let words = String::from_utf8(w1.failure(now()).to_canonical_bytes()).unwrap();
    assert!(words.contains(r#""code":"cooling_down""#), "{words}");
    assert!(
        words.contains("Fathom waits a minute before it sends it again"),
        "{words}"
    );
    assert!(
        words.contains("cannot lock the device's account"),
        "{words}"
    );

    // Kept apart: the SNMP agent at the address, another device, another login.
    assert_eq!(
        waits(&pool, &ring, org, &alice, &t, &id, Protocol::Snmp).await,
        None
    );
    assert_eq!(
        waits(
            &pool,
            &ring,
            org,
            &alice,
            &target(&design, "10.20.0.32"),
            &id,
            Protocol::Ssh
        )
        .await,
        None
    );
    assert_eq!(
        waits(&pool, &ring, org, &alice, &t, "cred_other", Protocol::Ssh).await,
        None
    );

    // Second and third in a row: 15 minutes, then an hour, and an hour after that.
    let w2 = refuse(&pool, &ring, org, &alice, &t, &id).await;
    assert_eq!(w2.refusals, 2);
    assert!((w2.until_ms - now() - 15 * 60_000).abs() < 5_000, "{w2:?}");
    let w3 = refuse(&pool, &ring, org, &alice, &t, &id).await;
    assert!((w3.until_ms - now() - 60 * 60_000).abs() < 5_000, "{w3:?}");
    let w4 = refuse(&pool, &ring, org, &alice, &t, &id).await;
    assert_eq!(w4.refusals, 4);
    assert!((w4.until_ms - now() - 60 * 60_000).abs() < 5_000, "{w4:?}");
    let words = String::from_utf8(w4.failure(now()).to_canonical_bytes()).unwrap();
    assert!(
        words.contains("refused this login 4 times in a row"),
        "{words}"
    );
    assert!(words.contains("Fathom waits an hour"), "{words}");

    // Changing the login in the vault lifts the wait, and the next refusal counts from one.
    let changed = rotate(
        &pool,
        &ring,
        org,
        &alice,
        &login,
        &[(&a, alice.account.to_string())],
        "changed",
    )
    .await;
    assert!(changed.version > login.version);
    assert_eq!(
        waits(&pool, &ring, org, &alice, &t, &id, Protocol::Ssh).await,
        None
    );
    assert_eq!(refuse(&pool, &ring, org, &alice, &t, &id).await.refusals, 1);

    // A read that works ends the run.
    let (t1, id1) = (t.clone(), id.clone());
    as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            let tenant = auth.ctx.tenant().to_string();
            device_reading::login_accepted(tx, &keys, &tenant, Protocol::Ssh, &t1, &id1).await
        })
    })
    .await
    .expect("accepted");
    assert_eq!(
        waits(&pool, &ring, org, &alice, &t, &id, Protocol::Ssh).await,
        None
    );
    assert_eq!(refuse(&pool, &ring, org, &alice, &t, &id).await.refusals, 1);
}

/// Sign-off r117, finding 11: a key login reaches the reader as `{user, key}`, so the device is
/// never handed a secret; a password login is unchanged.
#[test]
fn a_key_login_goes_to_the_reader_as_a_key_and_a_password_as_a_password() {
    let t = target("01J0000000000000000000000D", "10.20.0.31");
    let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjE=\n-----END OPENSSH PRIVATE KEY-----\n";
    let as_key = fathom_server::vault_fathom::UsedLogin {
        user: "fathomro".to_string(),
        password: key.to_string(),
        privacy: None,
    };
    let req = device_reading::ssh_request(
        device_reading::ssh_job(&t, "junos-srx", Some("SHA256:x")),
        Some(&as_key),
    );
    let text = String::from_utf8(req.to_canonical_bytes()).unwrap();
    assert!(
        text.contains(r#""login":{"key":"-----BEGIN OPENSSH"#),
        "{text}"
    );
    assert!(!text.contains(r#""password""#), "{text}");
    let as_pw = fathom_server::vault_fathom::UsedLogin {
        user: "fathomro".to_string(),
        password: "read-only-pw-7Qx".to_string(),
        privacy: None,
    };
    let req = device_reading::ssh_request(
        device_reading::ssh_job(&t, "junos-srx", Some("SHA256:x")),
        Some(&as_pw),
    );
    let text = String::from_utf8(req.to_canonical_bytes()).unwrap();
    assert!(
        text.contains(r#""login":{"password":"read-only-pw-7Qx","user":"fathomro"}"#),
        "{text}"
    );
}

async fn waits(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    org: OrganisationId,
    who: &Person,
    t: &device_reading::Target,
    id: &str,
    protocol: Protocol,
) -> Option<device_reading::Waiting> {
    let (t, id) = (t.clone(), id.to_string());
    as_who(pool, ring, org, who, move |tx, auth, keys| {
        Box::pin(async move {
            let tenant = auth.ctx.tenant().to_string();
            device_reading::login_waiting(tx, &keys, &tenant, protocol, &t, &id).await
        })
    })
    .await
    .expect("asked")
}

async fn refuse(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    org: OrganisationId,
    who: &Person,
    t: &device_reading::Target,
    id: &str,
) -> device_reading::Waiting {
    let (t, id) = (t.clone(), id.to_string());
    as_who(pool, ring, org, who, move |tx, auth, keys| {
        Box::pin(async move {
            let tenant = auth.ctx.tenant().to_string();
            device_reading::login_refused(tx, &keys, &tenant, Protocol::Ssh, &t, &id).await
        })
    })
    .await
    .expect("counted")
}

/// Sign-off d49, director's check finding 3: a log server's HTTPS token is never copied out of
/// the vault. The worker opens Fathom's own copy, under vault.key, for each batch, as the Steward
/// who chose it, filed as a vault read that is not itself shipped; turned off in the vault, it is
/// refused at the next batch.
#[tokio::test]
async fn a_log_servers_token_is_opened_from_the_vault_each_time_and_never_kept() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let steward = &estate.steward;
    let held = enrol_vault(&pool, &ring, org, steward).await;
    let meta = Meta::clean("siem token", "api", Vec::new()).unwrap();
    let login = a_login_with(
        &pool,
        &ring,
        &estate,
        steward,
        meta,
        &[(&held, steward.account.to_string())],
    )
    .await;
    let c = consent(org, &login, steward, &fk.id().to_string(), 1);
    turn_on(&pool, &ring, org, steward, &fk, &login, c, "tok-siem-123")
        .await
        .expect("on");

    let su = support::superuser_client_on_test_database().await;
    let columns: Vec<String> = su
        .query(
            "SELECT column_name FROM information_schema.columns \
              WHERE table_name = 'organisation_log_shipping'",
            &[],
        )
        .await
        .expect("columns")
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert!(
        !columns.iter().any(|c| c.contains("token")),
        "no column holds a copy of the token: {columns:?}"
    );
    su.execute(
        "INSERT INTO organisation_log_shipping (organisation_id, shipping_on, transport, host, \
             port, path, level, pin_sha256, credential_id, set_by) \
         VALUES ($1, true, 'https_json', 'logs.example.org', 443, '/in', 'names', $2, $3, $4)",
        &[
            &org.to_string(),
            &vec![7u8; 32],
            &login.id,
            &steward.account.to_string(),
        ],
    )
    .await
    .expect("settings");
    let spooled = || async {
        su.query_one(
            "SELECT count(*) FROM log_ship_spool WHERE organisation_id = $1",
            &[&org.to_string()],
        )
        .await
        .expect("spool")
        .get::<_, i64>(0)
    };
    let before = spooled().await;

    let open = || async {
        let mut client = pool.get().await.expect("connection");
        let tx = client.transaction().await.expect("begin");
        tx.execute(
            "SELECT set_config('app.tenant_id', $1, true)",
            &[&org.to_string()],
        )
        .await
        .expect("tenant");
        let settings = fathom_server::log_ship::load(&tx, &org.to_string())
            .await
            .expect("load")
            .expect("settings");
        let token = fathom_server::log_ship::worker::token_for(
            &tx,
            &ring,
            Some(&fk),
            &org.to_string(),
            &settings,
        )
        .await;
        tx.commit().await.expect("commit");
        token
    };
    assert_eq!(open().await, Ok(Some("tok-siem-123".to_string())));
    assert_eq!(open().await, Ok(Some("tok-siem-123".to_string())));
    let reads: i64 = su
        .query_one(
            "SELECT count(*) FROM vault.fathom_reads \
              WHERE organisation_id = $1 AND entry_id = $2 AND purpose = 'ship' AND asked_by = $3",
            &[&org.to_string(), &login.id, &steward.account.to_string()],
        )
        .await
        .expect("reads")
        .get(0);
    assert_eq!(reads, 2, "each opening is filed");
    assert_eq!(
        spooled().await,
        before,
        "and its read is not itself shipped"
    );

    // Turned off in the vault: the next batch is refused, with the reason.
    let id = login.id.clone();
    with_auth(&pool, &ring, org, steward.account, |tx, auth| {
        Box::pin(async move { vault_fathom::turn_off(tx, auth, &id).await })
    })
    .await
    .expect("off");
    let refused = open().await.unwrap_err();
    assert!(refused.contains("vault login"), "{refused}");
}

/// ADR-0103 §3: a Proxmox node is confirmed by its certificate's SHA-256, by the last 8 hex
/// digits a person reads off the node's Certificates page, apart from anything else at that
/// address; only a read-only `api` login reads it; and the range's login waits for a Steward,
/// since the token goes to whatever holds that certificate.
#[tokio::test]
async fn a_proxmox_certificate_is_confirmed_on_its_own_and_only_a_read_only_api_login_reads_it() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let design = a_design(&pool, &estate).await;
    let t = target(&design, "10.20.0.41");
    // The reader's test certificate (`helpers/reader/tests/fixtures/node-cert.pem`) is not needed
    // here: any well-formed SHA-256 in Proxmox's spelling is.
    let fp = "7B:22:0A:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:3C:D9:E1";
    assert!(device_reading::certificate_ok(fp));
    assert!(!device_reading::certificate_ok(&fp.to_ascii_lowercase()));
    assert!(!device_reading::certificate_ok(&fp.replace(':', "")));

    let t1 = t.clone();
    let seen = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::record_seen(tx, auth, &keys, &t1, Protocol::Proxmox, fp, None).await
        })
    })
    .await
    .expect("seen");
    assert_eq!(
        (seen.state.as_str(), seen.protocol),
        ("seen", Protocol::Proxmox)
    );
    // An SSH server at the same address is a different row.
    let t1 = t.clone();
    let ssh = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::identity_at(
                tx,
                &keys,
                &auth.ctx.tenant().to_string(),
                Protocol::Ssh,
                t1.address,
            )
            .await
        })
    })
    .await
    .unwrap();
    assert!(ssh.is_none(), "{ssh:?}");

    // The last eight pairs, typed with or without colons, in either case; not the last four
    // alone, which a certificate maker could grind (attack round, card d57).
    for (typed, ok) in [
        ("AA3CD9E1", false),
        ("7B220A1122334455", false),
        ("6677889AA3CD9E1", false),
        ("66:77:88:99:aa:3c:d9:e1", true),
    ] {
        let t1 = t.clone();
        let r = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
            Box::pin(async move {
                device_reading::approve_typed(tx, auth, &keys, &t1, Protocol::Proxmox, typed).await
            })
        })
        .await;
        assert_eq!(r.is_ok(), ok, "{typed}: {r:?}");
        if ok {
            let id = r.unwrap();
            assert_eq!(id.state, "approved");
            assert!(!id.by_steward);
            assert!(device_reading::range_login_waits_for_a_steward(
                Protocol::Proxmox,
                true,
                Some(&id)
            ));
            assert!(!device_reading::range_login_waits_for_a_steward(
                Protocol::Proxmox,
                false,
                Some(&id)
            ));
        }
    }

    // Only an `api` login ticked read-only: the token id as its user, the secret as its password.
    let api = |name: &str, read_only: bool| {
        Meta::clean(name, "api", vec![(design.to_string(), "dev-1".to_string())])
            .unwrap()
            .with_read_only(read_only)
    };
    let token = a_login_with(
        &pool,
        &ring,
        &estate,
        &alice,
        api("pve-reader", true),
        &[(&a, alice.account.to_string())],
    )
    .await;
    let c = consent(org, &token, &alice, &fk.id().to_string(), 1);
    turn_on(
        &pool,
        &ring,
        org,
        &alice,
        &fk,
        &token,
        c,
        "5e2a9c1d-4b7f-4c3a-9e2d-0f1a2b3c4d5e",
    )
    .await
    .expect("on");
    let writable = a_login_with(
        &pool,
        &ring,
        &estate,
        &alice,
        api("pve-admin", false),
        &[(&a, alice.account.to_string())],
    )
    .await;
    let c = consent(org, &writable, &alice, &fk.id().to_string(), 1);
    turn_on(
        &pool,
        &ring,
        org,
        &alice,
        &fk,
        &writable,
        c,
        "6e2a9c1d-4b7f-4c3a-9e2d-0f1a2b3c4d5e",
    )
    .await
    .expect("on");
    let ssh_meta = Meta::clean(
        "pve-ssh",
        "login",
        vec![(design.to_string(), "dev-1".to_string())],
    )
    .unwrap()
    .with_read_only(true);
    let shell = a_login_with(
        &pool,
        &ring,
        &estate,
        &alice,
        ssh_meta,
        &[(&a, alice.account.to_string())],
    )
    .await;
    let c = consent(org, &shell, &alice, &fk.id().to_string(), 1);
    turn_on(
        &pool,
        &ring,
        org,
        &alice,
        &fk,
        &shell,
        c,
        "read-only-pw-7Qx",
    )
    .await
    .expect("on");

    let over_api = |credential: String| {
        let fk = Arc::clone(&fk);
        let d = design.clone();
        with_auth(&pool, &ring, org, alice.account, move |tx, auth| {
            Box::pin(async move {
                vault_fathom::use_login_to_read(
                    tx,
                    auth,
                    &fk,
                    &credential,
                    &d,
                    "dev-1",
                    false,
                    Protocol::Proxmox,
                )
                .await
                .map(|(l, a)| (l.password.clone(), a))
            })
        })
    };
    let (secret, auth_name) = over_api(token.id.clone()).await.expect("an API login");
    assert_eq!(secret, "5e2a9c1d-4b7f-4c3a-9e2d-0f1a2b3c4d5e");
    assert_eq!(auth_name, None);
    let refused = over_api(writable.id.clone()).await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "not ticked read-only: {refused:?}"
    );
    let refused = over_api(shell.id.clone()).await;
    assert!(
        matches!(refused, Err(VaultError::NotAllowed(_))),
        "an SSH login is not a token: {refused:?}"
    );
}

/// A NetBird host is sent a login only by someone who holds it (director's check on step two): a
/// member with Draw who does not hold the login cannot send it to a host they listed.
#[tokio::test]
async fn a_login_goes_to_a_netbird_host_only_for_someone_who_holds_it() {
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let bob = a_member(&pool, &ring, &estate, "bob", Some(Capability::Draw)).await;
    let a = enrol_vault(&pool, &ring, org, &alice).await;
    let _b = enrol_vault(&pool, &ring, org, &bob).await;
    let design = a_design(&pool, &estate).await;
    let meta = Meta::clean(
        "nb-auditor",
        "api",
        vec![(design.to_string(), "source:netbird-X".to_string())],
    )
    .unwrap()
    .with_read_only(true);
    let token = a_login_with(
        &pool,
        &ring,
        &estate,
        &alice,
        meta,
        &[(&a, alice.account.to_string())],
    )
    .await;
    for (who, ok) in [(&alice, true), (&bob, false)] {
        let credential = token.id.clone();
        let r = with_auth(&pool, &ring, org, who.account, move |tx, auth| {
            Box::pin(async move { vault_fathom::require_holds(tx, auth, &credential).await })
        })
        .await;
        match (ok, &r) {
            (true, Ok(())) => {}
            (false, Err(VaultError::NotAllowed(m))) => assert!(m.contains("hold yourself"), "{m}"),
            _ => panic!("{ok}: {r:?}"),
        }
    }
}

/// A monitoring source's certificate is pinned only by someone who holds its login (director's
/// check on monitoring): a Steward who cannot open the login cannot decide where it goes next.
#[tokio::test]
async fn a_monitoring_certificate_is_pinned_only_by_someone_who_holds_the_login() {
    use fathom_canon::Json;
    use fathom_server::device_read::{Range, Settings};
    use fathom_server::monitor_read::{self, Source};
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = &estate.steward;
    let bob = a_member(&pool, &ring, &estate, "bob", Some(Capability::Draw)).await;
    let a = enrol_vault(&pool, &ring, org, alice).await;
    let b = enrol_vault(&pool, &ring, org, &bob).await;
    let design = a_design(&pool, &estate).await;
    let meta = Meta::clean(
        "prom-token",
        "api",
        vec![(design.to_string(), "source:monitor-X".to_string())],
    )
    .unwrap()
    .with_read_only(true);
    let token = a_login_with(
        &pool,
        &ring,
        &estate,
        &bob,
        meta,
        &[
            (&a, alice.account.to_string()),
            (&b, bob.account.to_string()),
        ],
    )
    .await;
    let settings = Settings {
        on: true,
        ranges: vec![Range::parse("10.20.0.0/16", None, None).unwrap()],
        set_by: None,
        set_at_ms: None,
    };
    let cert = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99";
    let form = Json::Obj(
        [
            ("name", Json::Str("Lab".into())),
            ("system", Json::Str("prometheus".into())),
            ("address", Json::Str("10.20.0.9".into())),
            ("auth", Json::Str("bearer".into())),
            ("login", Json::Str(token.id.clone())),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    );
    let new = Source::from_json(&form).unwrap();
    let id = with_auth(&pool, &ring, org, alice.account, move |tx, auth| {
        Box::pin(async move {
            let x = monitor_read::add_source(tx, auth, &settings, new)
                .await
                .expect("alice adds");
            monitor_read::record_learned(
                tx,
                auth.ring,
                &auth.ctx.tenant().to_string(),
                &x.id,
                cert,
            )
            .await
            .expect("learned");
            x.id
        })
    })
    .await;
    // The login is moved to someone else's hands: the Steward who would pin cannot open it now.
    let moved = rotate(
        &pool,
        &ring,
        org,
        &bob,
        &token,
        &[(&b, bob.account.to_string())],
        "shared",
    )
    .await;
    let confirm = |id: String| {
        let (pool, ring) = (&pool, &ring);
        async move {
            with_auth(pool, ring, org, alice.account, move |tx, auth| {
                Box::pin(
                    async move { monitor_read::confirm(tx, auth, &id, "2233445566778899").await },
                )
            })
            .await
        }
    };
    match confirm(id.clone()).await {
        Err(VaultError::NotAllowed(m)) => assert!(m.contains("hold yourself"), "{m}"),
        other => panic!(
            "a Steward who cannot open the login pinned: {:?}",
            other.map(|x| x.id)
        ),
    }
    let _ = rotate(
        &pool,
        &ring,
        org,
        &bob,
        &moved,
        &[
            (&a, alice.account.to_string()),
            (&b, bob.account.to_string()),
        ],
        "shared",
    )
    .await;
    let pinned = confirm(id).await.expect("a holder pins");
    assert_eq!(pinned.confirmed, cert);
}

/// The token reaches the reader as `{token, secret}` with the confirmed certificate in the job,
/// and a Proxmox reading is kept through the gate like any other (CLAUDE.md rule 4).
/// The server's own check, whatever the reader did (attack round two on ADR-0103): a text from a
/// Proxmox reading holding a hidden character is replaced and counted, as a field write would
/// refuse it. A zero-width space inside a secret would otherwise split it past the detector.
#[test]
fn a_proxmox_text_with_a_hidden_character_is_withheld_by_the_server() {
    let names = [
        "password\u{200B}Summer2024!",
        "gi\u{2028}tea",
        "pi\u{FEFF}hole",
        "soft\u{00AD}hyphen",
        "word\u{2060}joiner",
        "private\u{E000}use",
        "tag\u{E0041}s",
        "vs\u{FE0F}16",
    ];
    let guests: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            format!(
                r#"{{"vmid":{},"node":"pve-01","type":"lxc","status":"running","template":false,"name":"{}","tags":[],"nics":[]}}"#,
                200 + i,
                n
            )
        })
        .collect();
    let answer = parse(&format!(
        r#"{{"outcome":"read","reading":{{"nodes":[{{"name":"pve-01","online":true,"local":true,"interfaces":[]}}],
            "guests":[{{"vmid":104,"node":"pve-01","type":"qemu","status":"running","template":false,"name":"gitea","tags":[],"nics":[]}},{}]}}}}"#,
        guests.join(",")
    ));
    let body = device_reading::kept(&answer, "proxmox");
    let kept = String::from_utf8(body.to_canonical_bytes()).unwrap();
    assert!(!kept.contains("Summer2024"), "{kept}");
    for n in names {
        assert!(!kept.contains(n), "{n:?} reached the store: {kept}");
    }
    assert_eq!(
        kept.matches(device_reading::HIDDEN).count(),
        names.len(),
        "{kept}"
    );
    assert!(kept.contains(r#""name":"gitea""#), "{kept}");
    assert!(
        kept.contains(&format!(r#""withheld":{}"#, names.len())),
        "{kept}"
    );
}

#[tokio::test]
async fn a_proxmox_reading_goes_through_the_gate_and_is_kept_as_its_own_kind() {
    let t = target("01J0000000000000000000000D", "10.20.0.42");
    let login = fathom_server::vault_fathom::UsedLogin {
        user: "fathom@pve!reader".to_string(),
        password: "5e2a9c1d-4b7f-4c3a-9e2d-0f1a2b3c4d5e".to_string(),
        privacy: None,
    };
    let fp = "7B:22:0A:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:3C:D9:E1";
    let req =
        device_reading::proxmox_request(device_reading::proxmox_job(&t, Some(fp)), Some(&login));
    let text = String::from_utf8(req.to_canonical_bytes()).unwrap();
    assert!(text.contains(r#""op":"proxmox_read""#), "{text}");
    assert!(text.contains(&format!(r#""certificate":"{fp}""#)), "{text}");
    assert!(text.contains(r#""port":8006"#), "{text}");
    assert!(
        text.contains(r#""login":{"secret":"5e2a9c1d-4b7f-4c3a-9e2d-0f1a2b3c4d5e","token":"fathom@pve!reader"}"#),
        "{text}"
    );
    // Without a confirmed certificate the job says so, and no login goes with it.
    let first = device_reading::proxmox_request(device_reading::proxmox_job(&t, None), None);
    let text = String::from_utf8(first.to_canonical_bytes()).unwrap();
    assert!(
        text.contains(r#""certificate":null"#) && !text.contains("login"),
        "{text}"
    );

    // A guest name that reads as a password is withheld before anything is stored. Proxmox takes
    // only a DNS name there (qemu-server `name` is `dns-name`, read 2026-12-11), so the test uses
    // one: a hex key pasted as the name (rule 2).
    let answer = parse(&format!(
        r#"{{"outcome":"read","certificate":"{fp}","drops":2,"unread":9,"reading":{{"version":"9.0.3","cluster":{{"name":"lab"}},
            "nodes":[{{"name":"pve-01","online":true,"local":true,"interfaces":[]}}],
            "guests":[{{"vmid":104,"node":"pve-01","type":"qemu","status":"running","template":false,"name":"gitea","tags":[],"nics":[]}},
                      {{"vmid":105,"node":"pve-01","type":"qemu","status":"running","template":false,"name":"5f4dcc3b5aa765d61d8327deb882cf99","tags":[],"nics":[]}}]}}}}"#
    ));
    let body = device_reading::kept(&answer, "proxmox");
    let kept = String::from_utf8(body.to_canonical_bytes()).unwrap();
    assert!(!kept.contains("5f4dcc3b5aa765d61d8327deb882cf99"), "{kept}");
    assert!(kept.contains("gitea"), "{kept}");
    assert!(
        kept.contains(r#""drops":2"#) && kept.contains(r#""unread":9"#),
        "{kept}"
    );
    assert!(kept.contains(&format!(r#""certificate":"{fp}""#)), "{kept}");

    // Migration 0220 lets a reading of kind `proxmox` be filed.
    let pool = support::migrated_pool().await;
    let ring = ring();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = a_member(&pool, &ring, &estate, "alice", Some(Capability::Draw)).await;
    let design = a_design(&pool, &estate).await;
    let t = target(&design, "10.20.0.42");
    let t1 = t.clone();
    let b = body.clone();
    as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move {
            device_reading::store(tx, auth, &keys, &t1, "proxmox", "cred_x", &b).await
        })
    })
    .await
    .expect("stored");
    let d = design.clone();
    let panel = as_who(&pool, &ring, org, &alice, move |tx, auth, keys| {
        Box::pin(async move { device_reading::panel(tx, auth, &keys, &d, "dev-1").await })
    })
    .await
    .expect("panel");
    let text = String::from_utf8(panel.to_canonical_bytes()).unwrap();
    assert!(text.contains(r#""proxmox":[{"#), "{text}");
    assert!(
        text.contains("gitea") && !text.contains("5f4dcc3b5aa765d61d8327deb882cf99"),
        "{text}"
    );
}

// ---------------------------------------------------------------------------
// A monitoring source's login and its seal (#579, the director's check 2026-12-26)
// ---------------------------------------------------------------------------

/// A Zabbix source is read only with a login the person who starts the read holds themselves, a
/// Steward lists only a login they hold, and a row edited, un-removed or added by hand in the
/// database fails closed.
#[tokio::test]
async fn a_zabbix_source_is_read_only_for_a_holder_and_a_changed_row_fails_closed() {
    use fathom_canon::Json;
    use fathom_server::device_read::{Range, Settings};
    use fathom_server::discovery::{self, Source};
    let _site = support::lock_the_site_chain().await;
    let pool = support::migrated_pool().await;
    let ring = ring();
    let fk = fathom_key();
    let estate = bootstrap(&pool, &ring).await;
    let org = estate.organisation;
    let alice = &estate.steward;
    let bob = a_member(&pool, &ring, &estate, "bob", Some(Capability::Draw)).await;
    let carol = a_member(&pool, &ring, &estate, "carol", Some(Capability::Draw)).await;
    let a = enrol_vault(&pool, &ring, org, alice).await;
    let b = enrol_vault(&pool, &ring, org, &bob).await;
    let _c = enrol_vault(&pool, &ring, org, &carol).await;
    let design = a_design(&pool, &estate).await;
    let meta = |name: &str| {
        Meta::clean(name, "api", vec![])
            .unwrap()
            .with_read_only(true)
    };
    // A login only bob holds: the Steward cannot list it.
    let bobs = a_login_with(
        &pool,
        &ring,
        &estate,
        &bob,
        meta("bobs-token"),
        &[(&b, bob.account.to_string())],
    )
    .await;
    // A login only alice (who lists it) holds, switched on for Fathom; bob and carol hold nothing of it.
    let shared = a_login_with(
        &pool,
        &ring,
        &estate,
        alice,
        meta("zabbix-token"),
        &[(&a, alice.account.to_string())],
    )
    .await;
    let c = consent(org, &shared, alice, &fk.id().to_string(), 1);
    turn_on_with(
        &pool,
        &ring,
        org,
        alice,
        &fk,
        &shared,
        c,
        b"{\"n\":\"\",\"p\":\"zabbix-api-token-0123456789\",\"u\":\"api\"}\n".to_vec(),
    )
    .await
    .expect("on");
    let settings = Settings {
        on: true,
        ranges: vec![Range::parse("10.20.0.0/16", None, None).unwrap()],
        set_by: None,
        set_at_ms: None,
    };
    let form = |login: &str| {
        Json::Obj(
            [
                ("name", "Zabbix"),
                ("address", "10.20.1.5"),
                ("login", login),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), Json::Str(v.to_string())))
            .collect(),
        )
    };
    let add = |login: String| {
        let (pool, ring, settings) = (&pool, &ring, settings.clone());
        async move {
            let new = Source::from_json(&form(&login), &settings).unwrap();
            with_auth(pool, ring, org, alice.account, move |tx, auth| {
                Box::pin(async move { discovery::add_source(tx, auth, new).await })
            })
            .await
        }
    };
    match add(bobs.id.clone()).await {
        Err(VaultError::NotAllowed(m)) => assert!(m.contains("hold yourself"), "{m}"),
        other => panic!(
            "a Steward listed a login they cannot open: {:?}",
            other.map(|x| x.id)
        ),
    }
    let source = add(shared.id.clone())
        .await
        .expect("alice lists a login she holds");

    // Reading: a person who can draw but does not hold the login is refused; a holder is served.
    let read_as = |who: &Person| {
        let (pool, ring, fk) = (&pool, &ring, &fk);
        let (login, design, id) = (shared.id.clone(), design.clone(), source.id.clone());
        let account = who.account;
        async move {
            let fk = Arc::clone(fk);
            with_auth(pool, ring, org, account, move |tx, auth| {
                Box::pin(async move {
                    vault_fathom::use_token_for_source(tx, auth, &fk, &login, &design, &id)
                        .await
                        .map(|l| l.password.clone())
                })
            })
            .await
        }
    };
    for who in [&carol, &bob] {
        match read_as(who).await {
            Err(VaultError::NotAllowed(m)) => assert!(m.contains("hold yourself"), "{m}"),
            other => panic!("a non-holder's read opened the token: {other:?}"),
        }
    }
    assert_eq!(
        read_as(alice).await.expect("a holder reads"),
        "zabbix-api-token-0123456789"
    );

    // The row: edited, or added by hand, it is not trusted: it is listed apart (to be removed),
    // never read, and one bad row does not hide the others.
    let list = || async {
        with_auth(&pool, &ring, org, alice.account, |tx, auth| {
            Box::pin(async move {
                discovery::listing(tx, auth.ring, &auth.ctx.tenant().to_string()).await
            })
        })
        .await
    };
    let counts = |l: &discovery::Listing| (l.trusted.len(), l.untrusted.len());
    assert_eq!(counts(&list().await.expect("sealed")), (1, 0));
    let su = support::superuser_client_on_test_database().await;
    let (o, id) = (org.to_string(), source.id.clone());
    for (change, undo) in [
        ("address = '10.20.9.9'", "address = '10.20.1.5'"),
        ("port = 8443", "port = 443"),
        ("path = '/elsewhere'", "path = '/zabbix/api_jsonrpc.php'"),
        ("tls_name = 'evil.example'", "tls_name = NULL"),
        ("ca_pem = 'x'", "ca_pem = NULL"),
        ("name = 'Renamed'", "name = 'Zabbix'"),
        ("row_version = 7", "row_version = 1"),
        ("chain_seq = 99", &format!("chain_seq = {}", source.seq)),
        ("row_seal = NULL", "name = name"),
    ] {
        let seal: Vec<u8> = su
            .query_one(
                "SELECT row_seal FROM device_read_sources WHERE organisation_id = $1 AND id = $2",
                &[&o, &id],
            )
            .await
            .unwrap()
            .get(0);
        su.execute(
            &format!(
                "UPDATE device_read_sources SET {change} WHERE organisation_id = $1 AND id = $2"
            ),
            &[&o, &id],
        )
        .await
        .unwrap();
        assert_eq!(
            counts(&list().await.expect("listed")),
            (0, 1),
            "{change} was believed"
        );
        su.execute(
            &format!("UPDATE device_read_sources SET {undo}, row_seal = $3 WHERE organisation_id = $1 AND id = $2"),
            &[&o, &id, &seal],
        )
        .await
        .unwrap();
        assert_eq!(counts(&list().await.expect("restored")), (1, 0), "{change}");
    }
    // A row put there by hand has no valid seal: listed apart, and the good one is still read.
    let hand = fathom_server::ids::new_ulid().to_string();
    su.execute(
        "INSERT INTO device_read_sources (organisation_id, id, system, name, address, port, path, \
             login, added_by) VALUES ($1, $2, 'zabbix', 'Hand', '10.20.1.6', 443, '/z', $3, $4)",
        &[&o, &hand, &shared.id, &alice.account.to_string()],
    )
    .await
    .unwrap();
    assert_eq!(counts(&list().await.expect("listed")), (1, 1));
    // ...and a Steward can remove it, though it cannot be trusted.
    let h = hand.clone();
    with_auth(&pool, &ring, org, alice.account, move |tx, auth| {
        Box::pin(async move { discovery::remove_source(tx, auth, &h).await })
    })
    .await
    .expect("an untrusted row is removed");
    assert_eq!(counts(&list().await.expect("listed")), (1, 0));
    // Removed through Fathom it is gone, and it stays gone: the old row, put back as it was, is
    // refused by the database.
    let before: (i32, i64, Vec<u8>) = {
        let r = su
            .query_one(
                "SELECT row_version, chain_seq, row_seal FROM device_read_sources \
                  WHERE organisation_id = $1 AND id = $2",
                &[&o, &id],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1), r.get(2))
    };
    let rid = source.id.clone();
    with_auth(&pool, &ring, org, alice.account, move |tx, auth| {
        Box::pin(async move { discovery::remove_source(tx, auth, &rid).await })
    })
    .await
    .expect("removed");
    assert_eq!(counts(&list().await.expect("none")), (0, 0));
    let back = su
        .execute(
            "UPDATE device_read_sources SET removed_at = NULL, removed_by = NULL, \
                    row_version = $3, chain_seq = $4, row_seal = $5 \
              WHERE organisation_id = $1 AND id = $2",
            &[&o, &id, &before.0, &before.1, &before.2],
        )
        .await;
    assert!(back.is_err(), "a removed source was put back in use");
    assert_eq!(counts(&list().await.expect("still none")), (0, 0));
}
