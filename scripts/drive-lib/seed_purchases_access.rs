//! Throwaway seed for `scripts/drive-purchases-access.mjs`: one organisation with Ann as its
//! Steward and one folder. Bea may edit purchases and draws there; Rob may only receive and draws
//! there. The team Stores holds Receive: Tia is in it and may also read until 31 March 2027, Lena
//! leads it, and Uma was added by Lena after the grant was signed, so it does not cover her. Vic
//! has had access taken away. The design is made in the browser.
//!
//! Written and deleted by the drive.

mod support;
#[macro_use]
mod purchase_support;

use std::io::Write as _;

use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
use fathom_server::chains;
use fathom_server::credentials;
use fathom_server::grants::{self, Authority, EpochWatch, GenesisGrant, GrantRequest};
use fathom_server::keyprovider::KeySource;
use fathom_server::keys::{self, KeyRing};
use fathom_server::purchase_grants::Level;
use fathom_server::repo::{self, ScopeKind};
use fathom_server::teams;

use purchase_support::{
    a_team, enrol, give, join, make_lead, staff, team_act, team_request, Give, Org, Person,
};

/// 1 April 2027, so the last day is 31 March.
const UNTIL: i64 = 1_806_537_600;

/// One act as Ann, in its own transaction, as a request is.
macro_rules! as_ann {
    ($pool:expr, $ring:expr, $organisation:expr, $who:expr, |$tx:ident, $auth:ident| $act:expr) => {{
        let mut client = $pool.get().await.expect("connection");
        let $tx = client.transaction().await.expect("begin");
        let ctx = repo::open_tenant_context(&$tx, $organisation, $who)
            .await
            .expect("tenant context");
        let tenant_key = keys::tenant_key(&$tx, $ring, &ctx)
            .await
            .expect("tenant key");
        let watch = EpochWatch::new();
        let $auth = Authority {
            ring: $ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let out = $act;
        $tx.commit().await.expect("commit");
        out
    }};
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn seed_for_the_access_drive() {
    let master_spec = std::env::var("FATHOM_MASTER_KEY").expect("FATHOM_MASTER_KEY");
    let chain_spec = std::env::var("FATHOM_CHAIN_KEY").expect("FATHOM_CHAIN_KEY");
    let output_path = std::env::var("SEED_OUTPUT").expect("SEED_OUTPUT");
    let master_source = KeySource::parse(&master_spec).expect("a valid FATHOM_MASTER_KEY spec");
    let chain_source = KeySource::parse(&chain_spec).expect("a valid FATHOM_CHAIN_KEY spec");
    // Run before the real server, so this mints the two key files it loads.
    let ring = KeyRing::load(&master_source, &chain_source, true).expect("the two key files");
    let pool = support::migrated_pool().await;
    {
        let client = pool.get().await.expect("connection");
        chains::register_deployment(&**client)
            .await
            .expect("stamp the deployment identity");
    }

    let mut people = Vec::new();
    for (address, name) in [
        ("ann.alder@northwind.example", "Ann Alder"),
        ("bea.birch@northwind.example", "Bea Birch"),
        ("rob.reece@northwind.example", "Rob Reece"),
        ("tia.tran@northwind.example", "Tia Tran"),
        ("lena.lowe@northwind.example", "Lena Lowe"),
        ("uma.ulm@northwind.example", "Uma Ulm"),
        ("vic.vale@northwind.example", "Vic Vale"),
    ] {
        people.push(Person {
            account: repo::create_account(&pool, address, name)
                .await
                .expect("account")
                .id,
            address: address.to_string(),
            key: SoftwareKey::random().expect("a key"),
        });
    }
    let mut people = people.into_iter();
    let mut next = || people.next().expect("a person");
    let (ann, bea, rob, tia, lena, uma, vic) =
        (next(), next(), next(), next(), next(), next(), next());

    let root = SoftwareKey::random().expect("an organisation root keypair");
    let salt = [0x5au8; 16];
    let organisation_id = authority::derive_organisation_id(&root.public_key(), &salt);
    let root_fpr = authority::key_fingerprint(&root.public_key());
    let now = now_unix();
    let subject_key_fpr = authority::key_fingerprint(&ann.key.public_key());
    let facts = GrantFacts {
        organisation: &organisation_id,
        root_pubkey_fpr: &root_fpr,
        scope: "",
        subject: &ann.account.to_string(),
        subject_key_fpr: &subject_key_fpr,
        capability: Capability::Steward,
        granter: None,
        granter_key_fpr: &root_fpr,
        effective_from_unix: now,
        expires_at_unix: now + 365 * 24 * 3600,
        sole_steward_appointment: false,
        auth_epoch: 1,
    };
    let genesis_request = GenesisGrant {
        subject: ann.account,
        subject_key_fpr,
        capability: Capability::Steward,
        effective_from_unix: now,
        expires_at_unix: now + 365 * 24 * 3600,
        signature: root.sign(&authority::grant_bytes(&facts)),
    };
    let organisation = {
        let mut client = pool.get().await.expect("connection");
        let tx = client.transaction().await.expect("begin");
        let genesis = grants::bootstrap_organisation(
            &tx,
            &ring,
            ann.account,
            "Northwind",
            &root.public_key(),
            &salt,
            &[genesis_request],
        )
        .await
        .expect("genesis");
        tx.commit().await.expect("commit");
        genesis.organisation
    };
    enrol(&pool, &ring, organisation, &ann).await;
    let org = Org {
        id: organisation,
        stewards: vec![ann],
    };
    let ann = &org.stewards[0];
    set_password(&pool, &ring, ann.account, "@@PW@@").await;
    for who in [&bea, &rob, &tia, &lena, &uma, &vic] {
        join(&pool, organisation, ann, who).await;
        enrol(&pool, &ring, organisation, who).await;
        set_password(&pool, &ring, who.account, "@@PW@@").await;
    }

    let folder = repo::create_scope(
        &pool,
        organisation,
        ann.account,
        None,
        ScopeKind::Network,
        "Head office",
    )
    .await
    .expect("a folder")
    .id;
    for who in [&bea, &rob] {
        for capability in [Capability::Read, Capability::Draw] {
            as_ann!(pool, &ring, organisation, ann.account, |tx, auth| {
                let request = GrantRequest {
                    scope: Some(folder),
                    subject: who.account,
                    capability,
                    expires_at_unix: now + 30 * 24 * 3600,
                };
                let proposal = grants::propose_grant(&tx, &auth, &request)
                    .await
                    .expect("proposed");
                let signature = ann.key.sign(&proposal.bytes);
                grants::sign_grant(&tx, &auth, &proposal, &signature)
                    .await
                    .expect("signed")
            });
        }
    }

    let team = a_team(&pool, &ring, &org).await;
    let by_ann = (ann, teams::BY_STEWARD);
    let mut covers = Vec::new();
    for who in [&tia, &lena] {
        covers.push(
            staff(
                &pool,
                &ring,
                &org,
                &team,
                by_ann,
                teams::ACT_MEMBER_ADD,
                who,
            )
            .await,
        );
    }
    make_lead(&pool, &ring, &org, &team, &lena).await;
    let mut folder_act = team_request(Some(&team), teams::ACT_GRANT, teams::BY_STEWARD);
    folder_act.scope = Some(folder.to_string());
    folder_act.capability = Some(Capability::Read);
    team_act(&pool, &ring, &org, ann, &folder_act, None).await;

    for what in [
        Give::person(&bea, &[Level::Edit]),
        Give::person(&rob, &[Level::Receive]),
        Give::person(&vic, &[]),
        Give {
            ends_unix: UNTIL,
            ..Give::person(&tia, &[Level::Read])
        },
        Give::team(&team, &[Level::Receive], covers),
    ] {
        give(&pool, &ring, &org, ann, &what).await.expect("a grant");
    }
    // Added by the lead after the grant was signed: on no list.
    staff(
        &pool,
        &ring,
        &org,
        &team,
        (&lena, teams::BY_LEAD),
        teams::ACT_MEMBER_ADD,
        &uma,
    )
    .await;

    let json = format!("{{\"organisation\": \"{organisation}\"}}\n");
    let mut file = std::fs::File::create(&output_path).expect("create SEED_OUTPUT");
    file.write_all(json.as_bytes()).expect("write SEED_OUTPUT");
}

/// `tests/credentials.rs`'s own `set_password_directly`, verbatim: a
/// password set without a session, the way `/enrolment/operator/setup` and
/// `/credentials/reset/redeem` do. Used only to bootstrap this fixture into
/// the state this proof is actually about. The hash and its seal go in ONE
/// statement, the shape `0025`'s own constraint trigger requires of anything
/// that puts a first credential on a row.
async fn set_password(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
    account: fathom_server::repo::AccountId,
    password: &str,
) {
    let hash = credentials::hash_password(password).expect("hash the seed password");
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    tx.execute("SELECT set_config('app.reset_custody', 'yes', true)", &[])
        .await
        .expect("reset custody");
    let account_text = account.to_string();
    let mut next = credentials::read_credentials(&tx, ring, &account_text)
        .await
        .expect("read credentials")
        .expect("the account exists");
    next.password_hash = Some(hash.clone());
    let seal = credentials::seal_for_write(&tx, ring, &account_text, &mut next, None)
        .await
        .expect("seal the credential columns");
    tx.execute(
        "UPDATE accounts SET password_hash = $2, credential_seal = $3,                 credential_row_version = $4, credential_seq = $5           WHERE id = $1",
        &[
            &account_text,
            &hash,
            &seal,
            &next.credential_row_version,
            &next.seq_column(),
        ],
    )
    .await
    .expect("set the password");
    tx.commit().await.expect("commit");
}
