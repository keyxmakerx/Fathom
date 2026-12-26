//! Throwaway seed for `scripts/drive-purchases.mjs`: one organisation with Ann as its Steward
//! (her key comes from her browser, as in `seed_people.rs`), two members who have a password and
//! no grant (Rob, who will receive, and Tia, who will be on a team), and three made-up purchases
//! with slips, recorded by the server's own functions because the screen that records a slip is a
//! later step. There is one folder, for the design row the drive writes by hand when it claims a
//! unit, since no screen places one yet (a design made here would open itself at sign-in). The
//! drive makes the fourth purchase, and every grant, in the
//! browser.
//!
//! Written and deleted by the drive.

mod support;

use std::io::Write as _;

use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
use fathom_server::chains;
use fathom_server::credentials;
use fathom_server::grants::{self, Authority, EpochWatch, GenesisGrant};
use fathom_server::keyprovider::KeySource;
use fathom_server::keys::{self, KeyRing};
use fathom_server::purchase_slips::{
    self, Delivery, NewUnit, Receive, Start, StartLine, StartUnit,
};
use fathom_server::purchases::{self, Header, LineText, Price};
use fathom_server::repo::{self, AccountId, OrganisationId, ScopeKind};

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

#[tokio::test]
async fn seed_for_the_purchases_drive() {
    let master_spec =
        std::env::var("FATHOM_MASTER_KEY").expect("FATHOM_MASTER_KEY (file:// spec) must be set");
    let chain_spec =
        std::env::var("FATHOM_CHAIN_KEY").expect("FATHOM_CHAIN_KEY (file:// spec) must be set");
    let output_path =
        std::env::var("SEED_OUTPUT").expect("SEED_OUTPUT (a file path to write JSON to)");

    let master_source = KeySource::parse(&master_spec).expect("a valid FATHOM_MASTER_KEY spec");
    let chain_source = KeySource::parse(&chain_spec).expect("a valid FATHOM_CHAIN_KEY spec");
    // `create_if_missing = true`, exactly like `main.rs`'s own startup call:
    // this binary runs BEFORE the real server, so it is the one that mints
    // the two key files the server then loads unchanged.
    let ring = KeyRing::load(&master_source, &chain_source, true)
        .expect("the two key files must load or be creatable");

    let pool = support::migrated_pool().await;

    {
        let client = pool.get().await.expect("connection");
        chains::register_deployment(&**client)
            .await
            .expect("stamp the deployment identity, exactly as main.rs does at startup");
    }

    // ------------------------------------------------------------------
    // The organisation and its steward: `tests/design_api.rs`'s
    // `bootstrap()`, verbatim in shape, except the steward's scalar is kept
    // rather than thrown away.
    // ------------------------------------------------------------------
    let root = SoftwareKey::random().expect("an organisation root keypair");
    let salt = [0x5au8; 16];
    let organisation_id = authority::derive_organisation_id(&root.public_key(), &salt);
    let root_fpr = authority::key_fingerprint(&root.public_key());

    let steward_address = std::env::var("SEED_STEWARD_ADDRESS")
        .expect("SEED_STEWARD_ADDRESS (the address Ann signs in as)");
    let steward_public = unhex(
        &std::env::var("SEED_STEWARD_PUBKEY")
            .expect("SEED_STEWARD_PUBKEY (hex SEC1 point from her browser)"),
    );
    let steward_account = repo::create_account(&pool, &steward_address, "Ann Alder")
        .await
        .expect("create the steward's account shell")
        .id;

    let now = now_unix();
    let steward_subject_fpr = authority::key_fingerprint(&steward_public);
    let facts = GrantFacts {
        organisation: &organisation_id,
        root_pubkey_fpr: &root_fpr,
        scope: "",
        subject: &steward_account.to_string(),
        subject_key_fpr: &steward_subject_fpr,
        capability: Capability::Steward,
        granter: None,
        granter_key_fpr: &root_fpr,
        effective_from_unix: now,
        expires_at_unix: now + 365 * 24 * 3600,
        sole_steward_appointment: false,
        auth_epoch: 1,
    };
    let genesis_request = GenesisGrant {
        subject: steward_account,
        subject_key_fpr: steward_subject_fpr,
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
            steward_account,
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

    enrol(&pool, &ring, organisation, steward_account, &steward_public).await;
    set_password(&pool, &ring, steward_account, "@@STEWARD_PW@@").await;

    // Two members with a password and no key: neither signs anything.
    let mut members = Vec::new();
    for (env, name) in [
        ("SEED_RECEIVER_ADDRESS", "Rob Reece"),
        ("SEED_TEAM_ADDRESS", "Tia Tran"),
    ] {
        let address = std::env::var(env).expect(env);
        let who = repo::create_account(&pool, &address, name)
            .await
            .expect("account")
            .id;
        repo::add_member(
            &pool,
            organisation,
            steward_account,
            who,
            repo::Role::Member,
        )
        .await
        .expect("member");
        set_password(&pool, &ring, who, "@@STEWARD_PW@@").await;
        members.push(address);
    }

    purchases_of(&pool, &ring, organisation, steward_account).await;

    repo::create_scope(
        &pool,
        organisation,
        steward_account,
        None,
        ScopeKind::Network,
        "Head office",
    )
    .await
    .expect("a folder");

    let json = format!(
        "{{\"steward\": \"{steward_address}\", \"receiver\": \"{}\", \"teamMember\": \"{}\", \"organisation\": \"{organisation}\"}}\n",
        members[0], members[1]
    );
    let mut file = std::fs::File::create(&output_path).expect("create SEED_OUTPUT");
    file.write_all(json.as_bytes()).expect("write SEED_OUTPUT");
}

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

fn line(
    number: &str,
    part: &str,
    description: &str,
    quantity: i64,
    use_at: &str,
    condition: &str,
) -> LineText {
    LineText {
        part: part.into(),
        description: description.into(),
        quantity,
        use_at: use_at.into(),
        number: number.into(),
        condition: condition.into(),
        ..LineText::default()
    }
}

/// Three purchases: one part arrived, one on its way, one all here; and one started from a slip.
async fn purchases_of(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
    organisation: OrganisationId,
    ann: AccountId,
) {
    let supply = as_ann!(pool, ring, organisation, ann, |tx, auth| {
        purchases::create_supplier(&tx, &auth, "Example Supply")
            .await
            .expect("supplier")
            .body
            .id
    });
    let networks = as_ann!(pool, ring, organisation, ann, |tx, auth| {
        purchases::create_supplier(&tx, &auth, "Sample Networks")
            .await
            .expect("supplier")
            .body
            .id
    });

    // (supplier, PO, ordered on, due on, lines with a price, how many of each have come, slip)
    #[allow(clippy::type_complexity)]
    let orders: [(
        &str,
        &str,
        &str,
        &str,
        Vec<(LineText, &str, usize)>,
        &str,
        &str,
    ); 3] = [
        (
            &networks,
            "PO-2029",
            "2026-11-20",
            "",
            vec![(
                line(
                    "10",
                    "SFP-10G-LR",
                    "10G optic, long reach",
                    8,
                    "Head office",
                    "new",
                ),
                "80",
                8,
            )],
            "41190",
            "2026-12-02",
        ),
        (
            &networks,
            "PO-2038",
            "2026-12-15",
            "2026-12-29",
            vec![(
                line(
                    "10",
                    "EX2300-C-12P",
                    "Switch, 12 port",
                    2,
                    "Head office",
                    "new",
                ),
                "575",
                0,
            )],
            "",
            "",
        ),
        (
            &supply,
            "PO-2041",
            "2026-12-03",
            "",
            vec![
                (
                    line("10", "EX4100-48P", "Switch, 48 port", 6, "Branch A", "new"),
                    "980",
                    4,
                ),
                (
                    line(
                        "20",
                        "EX2300-24P",
                        "Switch EX2300-48P, 48 port",
                        5,
                        "Branch B",
                        "refurbished",
                    ),
                    "410",
                    3,
                ),
                (
                    line("30", "SFP-10G-SR", "10G optic", 10, "Branch A", "new"),
                    "49",
                    10,
                ),
            ],
            "77310",
            "2026-12-19",
        ),
    ];
    for (supplier, po, ordered_on, due_on, lines, slip, received_on) in orders {
        let header = Header {
            po_number: po.into(),
            ordered_on: ordered_on.into(),
            due_on: due_on.into(),
            supplier_order: if po == "PO-2041" {
                "SO-55120".into()
            } else {
                String::new()
            },
            deliver_to: "Head office store".into(),
            ..Header::default()
        };
        let mut view = as_ann!(pool, ring, organisation, ann, |tx, auth| purchases::create(
            &tx, &auth, supplier, &header
        )
        .await
        .expect("purchase")
        .body);
        let id = view.seen().id.clone();
        let mut units = Vec::new();
        for (text, amount, came) in &lines {
            let version = view.seen().version;
            view = as_ann!(pool, ring, organisation, ann, |tx, auth| {
                purchases::add_line(&tx, &auth, &id, version, text)
                    .await
                    .expect("line")
                    .body
            });
            let new = view
                .seen()
                .lines
                .iter()
                .find(|l| l.text.number == text.number)
                .expect("the line")
                .id
                .clone();
            let price = Price {
                amount: (*amount).into(),
                currency: "GBP".into(),
            };
            let at = match &view {
                purchases::PurchaseView::Full(f) => f.price_version,
                purchases::PurchaseView::Receiver(_) => unreachable!("Ann has Edit"),
            };
            view = as_ann!(pool, ring, organisation, ann, |tx, auth| {
                purchases::set_price(&tx, &auth, &id, &new, at, &price)
                    .await
                    .expect("price")
                    .body
            });
            for n in 0..*came {
                units.push(NewUnit {
                    line: new.clone(),
                    new_line: None,
                    serial: format!("DEMO-{po}-{}-{n:02}", text.number),
                });
            }
        }
        if !slip.is_empty() {
            let receive = Receive {
                receive_id: fathom_server::ids::new_ulid().to_string(),
                if_version: view.seen().version,
                number: slip.into(),
                delivery: Delivery {
                    received_on: received_on.into(),
                    ..Delivery::default()
                },
                units,
                ..Receive::default()
            };
            as_ann!(pool, ring, organisation, ann, |tx, auth| {
                purchase_slips::record(&tx, &auth, &id, &receive)
                    .await
                    .expect("slip")
            });
        }
    }

    // A slip with no PO, and one item still to come.
    let start = Start {
        receive_id: fathom_server::ids::new_ulid().to_string(),
        supplier_name: "Example Supply".into(),
        number: "77001".into(),
        delivery: Delivery {
            received_on: "2026-12-17".into(),
            ..Delivery::default()
        },
        lines: vec![StartLine {
            part: "PSU-600-AC".into(),
            description: "Power supply".into(),
            backorder: Some(2),
            ..StartLine::default()
        }],
        units: vec![StartUnit {
            line: 0,
            serial: "DEMO-PSU-0001".into(),
        }],
        ..Start::default()
    };
    as_ann!(pool, ring, organisation, ann, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &start)
            .await
            .expect("slip-started purchase")
    });
}

/// `tests/design_api.rs`'s own `enrol`, verbatim: enrol `key`'s public half
/// for `account` inside `organisation`.
async fn enrol(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
    organisation: fathom_server::repo::OrganisationId,
    account: fathom_server::repo::AccountId,
    public_key: &[u8],
) {
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    let ctx = repo::open_tenant_context(&tx, organisation, account)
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
    grants::enrol_software_key(&tx, &auth, public_key)
        .await
        .expect("enrol");
    tx.commit().await.expect("commit");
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
