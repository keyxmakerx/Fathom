//! Shared support for the tests that need a real PostgreSQL.
//!
//! **This crate's tests use a real database, not a mock**, for the
//! repository layer and for the table-allowlist test that used to be
//! `stores_nothing.rs`. That needs somewhere to connect to; this is the one
//! place that decides where.
//!
//! # Why the connecting role must not be a superuser
//!
//! `migrations/0002_identity_and_scope.sql` enables row-level security and
//! `FORCE`s it, so that it binds even for the role that owns the tables. It
//! still cannot bind for an actual Postgres superuser -- Postgres exempts
//! superusers from row security unconditionally, regardless of `FORCE`. A
//! test role that happened to be superuser would make every isolation
//! assertion in `tests/repo.rs` pass whether or not the policies actually
//! work, which is worse than not testing it at all. `.github/workflows/ci.yml`
//! provisions a dedicated, deliberately non-superuser `fathom_test` role and
//! database for exactly this reason; the default below matches it.
//!
//! # Two roles, since `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §15.0
//!
//! [`migrated_pool`] now does exactly what `src/main.rs` does at startup:
//! connects as the MIGRATION role (`migrate_test_database_url`, `fathom_test`
//! -- unchanged, still `CREATEROLE`, still the owner) to run
//! `migrate::run` and `db::provision_runtime_login`, then hands back a pool
//! connected as the RUNTIME role (`test_database_url`, `fathom_app` --
//! new, `migrations/0006_runtime_role.sql` creates it `NOLOGIN` and this
//! provisioning step is what turns it into one the driver can actually
//! connect as). **`fathom_app` is the same literal name here and in
//! production** -- unlike the migration role, it is created inside the
//! migration chain itself, so its name is part of the checksummed SQL and
//! cannot vary per deployment the way `fathom`/`fathom_test` does. Every
//! other test in this crate keeps calling
//! [`migrated_pool`] exactly as before; what changed is what is on the other
//! end of the connection it returns.

use deadpool_postgres::Pool;
use tokio_postgres::NoTls;

use fathom_server::config::Config;

/// Where to find PostgreSQL's MIGRATION role for these tests -- the one that
/// owns the schema and holds `CREATEROLE`.
///
/// `FATHOM_MIGRATE_DATABASE_URL`, if set -- so a developer's own database can
/// be used locally -- otherwise the fixed default `.github/workflows/ci.yml`
/// provisions. `fathom_test_pw` is not a production secret; it exists only
/// inside an ephemeral CI service container and a local developer's own
/// throwaway database. **Unchanged from before the role split** -- this is
/// the same role and the same default `test_database_url` used to return.
pub fn migrate_test_database_url() -> String {
    std::env::var("FATHOM_MIGRATE_DATABASE_URL").unwrap_or_else(|_| {
        "postgres://fathom_test:fathom_test_pw@127.0.0.1:5432/fathom_test".to_string()
    })
}

/// Where to find PostgreSQL's RUNTIME role for these tests -- data
/// privileges only, no ownership, no DDL, no `CREATEROLE`. This is the
/// connection every isolation assertion in `tests/repo.rs` and elsewhere
/// runs against, and the one `rls_startup.rs` checks `assert_rls_binds`
/// against, exactly as `DATABASE_URL` is in the shipped deployment.
///
/// `DATABASE_URL`, if set. Otherwise **the same database
/// [`migrate_test_database_url`] names, not an independent hard-coded one**.
/// Before 2026-09-13 this fell back to a literal `.../fathom_test` no matter
/// what `FATHOM_MIGRATE_DATABASE_URL` pointed at, which is exactly the fixed
/// default `.github/workflows/ci.yml` provisions too -- so the mismatch was
/// invisible there. It stopped being invisible the moment a caller pointed
/// only `FATHOM_MIGRATE_DATABASE_URL` at a database of its own (precisely
/// what running these tests against a fresh, disposable database requires):
/// `migrated_pool` would migrate and corrupt-and-restore bookkeeping in that
/// database, while every RUNTIME-role read silently kept hitting the
/// unrelated, already-migrated `fathom_test`, which had never seen either
/// change. A test asserting on the runtime role's own view of that
/// bookkeeping (`tests/migrate_gate.rs`'s
/// `verify_current_reflects_the_bookkeeping_from_the_runtime_role_alone`)
/// then observed the untouched database's bookkeeping and reported the
/// corruption as absent -- deterministically, not intermittently, and
/// reproducing with that one test run alone. Deriving the default from
/// [`migrate_test_database_url`] instead means the two connections always
/// agree on WHICH database unless a caller deliberately points them apart.
pub fn test_database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        url_for_role(&migrate_test_database_url(), "fathom_app", "fathom_app_pw")
    })
}

/// The password half of a `postgres://` URL, parsed with the driver's own
/// parser rather than by string surgery -- the same reasoning
/// `superuser_client_on_test_database` below already uses for the database
/// name.
fn password_in(url: &str) -> Option<String> {
    let parsed: tokio_postgres::Config = url.parse().ok()?;
    parsed
        .get_password()
        .map(|p| String::from_utf8_lossy(p).into_owned())
}

/// A pool connected to a real PostgreSQL as the MIGRATION role, migrated to
/// the current schema. `#[allow(dead_code)]`: only `tests/migrate_gate.rs`
/// needs to act as this role directly; every other test needs only the
/// runtime pool [`migrated_pool`] returns.
#[allow(dead_code)]
pub async fn migration_pool() -> Pool {
    let url = migrate_test_database_url();
    let config = Config::from_lookup(|k| (k == "DATABASE_URL").then(|| url.clone()))
        .expect("a DATABASE_URL-only config must always parse");
    fathom_server::db::pool(&config).expect("the pool builds without touching the database")
}

/// A pool connected to a real PostgreSQL **as the runtime role**, migrated
/// to the current schema and with that role's login freshly provisioned.
///
/// Mirrors `src/main.rs`'s own startup sequence exactly, rather than a copy
/// of it: connect as the migration role, run `migrate::run`, provision the
/// runtime role's login with `db::provision_runtime_login`, drop the
/// migration connection, then hand back a pool connected as the runtime
/// role. Panics with a message naming what to do, rather than silently
/// skipping -- the brief this crate's tests answer to is explicit that these
/// must run against a real database, not be quietly optional.
///
/// `#[allow(dead_code)]`: `mod support;` is compiled fresh into every test
/// binary in this crate, and `tests/operators.rs` uses only
/// [`isolated_deployment`] — §6.3's first operator is minted once per
/// deployment, and the shared database is one deployment several binaries
/// write `operators` rows to.
#[allow(dead_code)]
pub async fn migrated_pool() -> Pool {
    let migrate_url = migrate_test_database_url();
    let migrate_config =
        Config::from_lookup(|k| (k == "DATABASE_URL").then(|| migrate_url.clone()))
            .expect("a DATABASE_URL-only config must always parse");
    let migrate_pool = fathom_server::db::pool(&migrate_config)
        .expect("the pool builds without touching the database");

    let mut client = migrate_pool.get().await.unwrap_or_else(|e| {
        panic!(
            "could not reach a real PostgreSQL at {migrate_url:?} ({e}). Set \
             FATHOM_MIGRATE_DATABASE_URL to point at one, or see `.github/workflows/ci.yml` for \
             how CI provisions the non-superuser, CREATEROLE-holding `fathom_test` role and \
             database this default expects."
        )
    });
    // Every test in this crate calls `migrated_pool`, and `#[tokio::test]`s
    // run concurrently by default -- so without serialising, many of them
    // issue `ALTER ROLE fathom_app ... PASSWORD` at once and PostgreSQL's
    // catalog update can lose that race with "tuple concurrently updated".
    // `migrate::run` already takes `MIGRATION_LOCK_KEY` for its own duration;
    // holding it across the provisioning step too is the same fix
    // `src/main.rs` applies, and `pg_advisory_lock` is session-level and
    // re-entrant, so `run`'s own acquisition nests inside this one without
    // deadlocking against it.
    //
    // **That lock covers this database and no other, and the comment above
    // used to imply otherwise — corrected 2026-09-14.** Advisory locks are
    // scoped to the database: measured on PostgreSQL 16 that day, the same key
    // held in database A is still free in database B on one cluster. `ALTER
    // ROLE` writes the cluster-wide `pg_authid`, so two test runs in two
    // databases — which is exactly what `docs/NEXT.md` rule 3 asks builders to
    // do — still collide, and did, with "tuple concurrently updated". The fix
    // lives in `db::provision_runtime_login` as a bounded retry, because the
    // two-container deployment races there at startup for the same reason and
    // a test-only fix would have left that standing.
    client
        .execute(
            "SELECT pg_advisory_lock($1)",
            &[&fathom_server::migrate::MIGRATION_LOCK_KEY],
        )
        .await
        .expect("take the migration lock");

    let migrate_result = fathom_server::migrate::run(&mut client).await;

    let app_url = test_database_url();
    let app_config = Config::from_lookup(|k| (k == "DATABASE_URL").then(|| app_url.clone()))
        .expect("a DATABASE_URL-only config must always parse");
    let runtime_role = fathom_server::db::runtime_role(&app_config)
        .expect("the runtime test URL must name a user");
    let provision_result = fathom_server::db::provision_runtime_login(
        &client,
        &runtime_role,
        password_in(&app_url).as_deref(),
    )
    .await;

    // `src/main.rs` stamps the deployment identity at startup, and since the
    // authority layer seals `account_keys` under the SITE chain key -- the one
    // key that is the same for every organisation, which is what an
    // account-scoped row has to be sealed under -- that identity is a
    // precondition for enrolling a key at all, not just for the site chain.
    // Registering it here, inside the migration lock, mirrors that startup
    // order rather than leaving each test to discover it as `NoDeployment`.
    // Idempotent: `deployments` is a one-row table and this returns the
    // existing id.
    let deployment_result = fathom_server::chains::register_deployment(&**client).await;

    let _ = client
        .execute(
            "SELECT pg_advisory_unlock($1)",
            &[&fathom_server::migrate::MIGRATION_LOCK_KEY],
        )
        .await;

    migrate_result
        .expect("migrations must apply cleanly against a fresh or already-migrated database");
    provision_result.expect("provisioning the runtime test role's login must succeed");
    deployment_result.expect("stamping the deployment identity must succeed");

    fathom_server::db::pool(&app_config).expect("the pool builds without touching the database")
}

/// Where to find PostgreSQL's bootstrap superuser -- the role
/// `src/rls.rs`'s startup gate must refuse, and the role
/// `.github/workflows/ci.yml`'s `postgres` service already runs as.
///
/// `SUPERUSER_DATABASE_URL`, if set, otherwise the fixed default the CI
/// service container's own `POSTGRES_USER`/`POSTGRES_PASSWORD` matches.
/// **Not a production credential** -- exactly like `test_database_url`'s
/// `fathom_test_pw`, this exists only inside an ephemeral CI service
/// container or a local developer's own throwaway database.
///
/// `#[allow(dead_code)]`: `mod support;` is compiled fresh into every test
/// binary in this crate, and only `tests/rls_startup.rs` calls this one --
/// the others have no reason to hold a superuser connection at all.
#[allow(dead_code)]
pub fn superuser_database_url() -> String {
    std::env::var("SUPERUSER_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@127.0.0.1:5432/postgres".to_string())
}

/// A raw connection as the bootstrap superuser, but to the **test
/// database** rather than to the superuser's own.
///
/// `migrations/0004_principals.sql` builds a fence out of composite foreign
/// keys precisely because a constraint binds at every privilege level:
/// PostgreSQL exempts superusers from row security, but not from referential
/// integrity. Proving that needs the most privileged role available pointed
/// at the schema the migrations built, which is neither of the two
/// connections above -- [`migrated_pool`] is deliberately restricted, and
/// [`superuser_client`] is deliberately connected elsewhere.
///
/// Built by parsing both URLs with the driver's own parser and moving the
/// database name across, rather than by string surgery on a URL that may
/// carry a password.
///
/// `#[allow(dead_code)]`: `mod support;` compiles into every test binary in
/// this crate, and only the plane and principal fence tests need this one.
#[allow(dead_code)]
pub async fn superuser_client_on_test_database() -> tokio_postgres::Client {
    let test: tokio_postgres::Config = test_database_url()
        .parse()
        .expect("the test DATABASE_URL must parse");
    let mut config: tokio_postgres::Config = superuser_database_url()
        .parse()
        .expect("the superuser database URL must parse");
    config.dbname(test.get_dbname().expect("a database name"));

    let (client, connection) = config.connect(NoTls).await.unwrap_or_else(|e| {
        panic!(
            "could not reach a PostgreSQL superuser on the test database ({e}). Set \
             SUPERUSER_DATABASE_URL to a bootstrap superuser on the same cluster as \
             DATABASE_URL -- see `.github/workflows/ci.yml`."
        )
    });
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

/// The chain master every test that touches the **site chain** must use.
///
/// There is exactly one site chain per database (`0009`'s one-row
/// `deployments` table), and these tests share a database. A suite that
/// appended under its own chain master would leave entries no other suite can
/// verify -- and the symptom is `BROKEN AT ENTRY 1`, which reads as a forgery
/// alarm rather than as a fixture problem.
///
/// Per-design and per-organisation chains need no such agreement: those chains
/// are per id, so each test's own design or organisation is already isolated.
#[allow(dead_code)]
pub const SITE_CHAIN_MASTER: [u8; 32] = [83; 32];

/// The advisory lock key that serialises access to the shared site chain.
const SITE_CHAIN_LOCK: i64 = 0x5f17_e0a1_7a11_0001u64 as i64;

/// The advisory lock key that serialises access to the shared audit spool.
const SPOOL_LOCK: i64 = 0x5f17_e0a1_7a11_0002u64 as i64;

/// The advisory lock key that serialises [`tamper`].
const TAMPER_LOCK: i64 = 0x5f17_e0a1_7a11_0003u64 as i64;

/// Hold the site chain against every other test, in this binary and in every
/// other one.
///
/// Two tests deliberately break a site entry to prove the verifier reports it,
/// and there is exactly one site chain per database. A process-local mutex
/// would not do: `cargo test` runs each test BINARY in parallel, so
/// `design_storage`, `append_only_fence` and `audit_chains` are separate
/// processes against one PostgreSQL. A session-level advisory lock is the
/// thing that spans them, and it needs no privilege and no cleanup -- it is
/// released when the returned connection drops at the end of the test.
///
/// Returned rather than dropped, and named `_site` at the call sites, because
/// what keeps the lock is the connection being alive.
#[allow(dead_code)]
pub async fn lock_the_site_chain() -> tokio_postgres::Client {
    let client = superuser_client_on_test_database().await;
    client
        .execute("SELECT pg_advisory_lock($1)", &[&SITE_CHAIN_LOCK])
        .await
        .expect("take the site chain lock");
    client
}

/// Act as **the** shipper, exclusively.
///
/// `audit_spool` is one queue per deployment and `audit::drain_once` takes the
/// oldest batch of it, whoever queued them -- which is the design, because in
/// production there is one shipper. So two tests draining at once each ship
/// some of the other's entries, and both then find their own queue short. The
/// lock makes "I am the shipper" true for the duration of a test, which is the
/// condition the code was written under.
///
/// Other test binaries may still QUEUE entries while this is held; that is
/// harmless, because every assertion is scoped to its own `chain_id`.
///
/// Take it AFTER [`lock_the_site_chain`] where both are needed -- one order,
/// so two tests cannot each hold one and wait for the other.
#[allow(dead_code)]
pub async fn lock_the_spool() -> tokio_postgres::Client {
    let client = superuser_client_on_test_database().await;
    client
        .execute("SELECT pg_advisory_lock($1)", &[&SPOOL_LOCK])
        .await
        .expect("take the spool lock");
    client
}

/// Tamper with an append-only table, the way a **tier-3** attacker would have
/// to.
///
/// `migrations/0009_chains_at_three_levels.sql` puts a `BEFORE UPDATE OR
/// DELETE ... FOR EACH ROW` trigger on `chain_entries` and `deployments`, plus
/// a statement-level one for `TRUNCATE`. A trigger fires for whoever is
/// connected, so it binds a superuser too -- which is the point, and
/// `tests/append_only_fence.rs` proves it by trying and failing.
///
/// But several tests in `design_storage.rs` need to PRODUCE a tampered row, so
/// that the verifier can be shown to catch it. `ALTER TABLE ... DISABLE
/// TRIGGER USER` is the only way in, and that is exactly the point: the
/// migration's own header says the fence *"does not bind someone who alters
/// the table first"* and rates that a tier-3 move. So these tests now also
/// demonstrate the escape they depend on, rather than quietly having a
/// privilege the fence was supposed to remove.
///
/// Not a weakening of anything: every assertion those tests made about what
/// the verifier reports is unchanged. What changed is the cost of getting
/// there, which is now visible in the test body.
///
/// # Serialised across every test binary, and that is not optional
///
/// `ALTER TABLE ... DISABLE TRIGGER USER` is **table-wide, not row-wide**. Two
/// tests tampering with `chain_entries` at once — and `design_storage.rs`,
/// `audit_chains.rs` and `append_only_fence.rs` are three separate processes
/// against one PostgreSQL — interleave as: A disables, B disables, A
/// re-enables, B performs its `UPDATE` **with the fence back on** and the
/// statement is refused. The observed symptom was a test failing with the
/// append-only exception, at random, in whichever binary lost the race.
///
/// A session-level advisory lock on its own connection is what spans
/// processes, exactly as [`lock_the_site_chain`] does; it needs no privilege,
/// and it is released when this function's own connection drops at the end of
/// the call. Taken and released inside one `tamper`, so it cannot deadlock
/// against [`lock_the_site_chain`] or [`lock_the_spool`] however a test
/// orders them.
#[allow(dead_code)]
pub async fn tamper(
    client: &tokio_postgres::Client,
    table: &str,
    sql: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> u64 {
    let gate = superuser_client_on_test_database().await;
    gate.execute("SELECT pg_advisory_lock($1)", &[&TAMPER_LOCK])
        .await
        .expect("take the tamper lock");
    let result = tamper_locked(client, table, sql, params).await;
    // Explicit, rather than relying on the connection dropping: the lock must
    // be gone before the next `tamper` in this same test tries to take it.
    let _ = gate
        .execute("SELECT pg_advisory_unlock($1)", &[&TAMPER_LOCK])
        .await;
    drop(gate);
    result
}

/// Hold [`TAMPER_LOCK`] across a tamper window opened by hand.
///
/// [`tamper`] serialises the one-statement case. A window that needs several
/// statements between the `DISABLE` and the `ENABLE` — reading rows, deriving
/// a seal over each, writing them back — cannot go through it, and
/// `authority.rs` opens eight such windows against the shared test database.
///
/// **They need the same lock.** The interleaving [`tamper`]'s header describes
/// does not care who opened the window: A disables, B disables, A re-enables,
/// and B's statement is refused with the append-only exception. That is not
/// hypothetical — on 2026-09-13 it failed in CI, in
/// `an_expired_co_steward_does_not_keep_the_survivor_from_appointing`, which
/// re-seals every grant row in a loop and lost the race against another
/// authority test's window. It had passed locally every run until then, which
/// is what a race does.
///
/// Take this immediately before the `DISABLE`, release it immediately after
/// the `ENABLE`, and **never call [`tamper`] while holding it** — that would
/// wait on a lock this gate is holding, on another connection, forever.
///
/// A test whose database is its own (`isolated_deployment`) does not need it,
/// because nothing else is in that database at all.
#[allow(dead_code)]
pub struct TamperGate {
    gate: tokio_postgres::Client,
}

/// Take [`TAMPER_LOCK`] and hold it until the returned gate is released or
/// dropped.
#[allow(dead_code)]
pub async fn hold_the_tamper_lock() -> TamperGate {
    let gate = superuser_client_on_test_database().await;
    gate.execute("SELECT pg_advisory_lock($1)", &[&TAMPER_LOCK])
        .await
        .expect("take the tamper lock");
    TamperGate { gate }
}

impl TamperGate {
    /// Give the lock back now.
    ///
    /// Dropping the gate closes its connection and PostgreSQL releases the
    /// session lock with it, so this is not required for correctness — but it
    /// is deterministic, where the drop path waits on a socket closing, and
    /// the next window in the same test would otherwise block on it.
    #[allow(dead_code)]
    pub async fn release(self) {
        let _ = self
            .gate
            .execute("SELECT pg_advisory_unlock($1)", &[&TAMPER_LOCK])
            .await;
    }
}

async fn tamper_locked(
    client: &tokio_postgres::Client,
    table: &str,
    sql: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> u64 {
    client
        .batch_execute(&format!("ALTER TABLE {table} DISABLE TRIGGER USER"))
        .await
        .unwrap_or_else(|e| {
            panic!(
                "disabling the append-only trigger on {table} needs ownership -- a tier-3 move, \
                 which is what this helper exists to make visible: {e}"
            )
        });
    let result = client.execute(sql, params).await;
    client
        .batch_execute(&format!("ALTER TABLE {table} ENABLE TRIGGER USER"))
        .await
        .expect("re-enable the append-only trigger");
    result.expect("the tampering statement itself must succeed once the trigger is off")
}

/// A migrated pool against **a database of this test's own**, for the one
/// operation that is deployment-wide.
///
/// `keys::rewrap_master_key` retires the deployment's active master key and
/// activates another, for every tenant, and commits. There is one active
/// master key per database (ADR-0043 §4, 0007's `master_keys_one_active_idx`),
/// so running it against the shared test database would change the key every
/// other test in every other binary has configured — and the symptom would be
/// `MasterKeyError::Mismatch` in whichever test happened to be running. The
/// old per-organisation re-wrap tests avoided that by rolling back, which is
/// no longer available: the fix for the defect is precisely that the function
/// owns its transaction and commits it.
///
/// So a deployment-wide operation gets a deployment of its own: a database
/// created for this test, migrated from nothing, dropped and recreated on the
/// next run. It also makes "no entry was written anywhere" a statement about
/// the whole database rather than about the rows this test happens to know
/// about.
///
/// `tag` must be unique per test and a bare identifier — it becomes part of a
/// database name.
#[allow(dead_code)]
pub async fn isolated_deployment(tag: &str) -> Pool {
    assert!(
        tag.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
        "an isolated deployment's tag becomes a database name: {tag:?}"
    );
    let database = isolated_database_name(tag);

    let su = superuser_client().await;
    let owner: tokio_postgres::Config = migrate_test_database_url()
        .parse()
        .expect("the migration URL must parse");
    let owner_role = owner.get_user().expect("a migration role").to_string();

    // Dropped at the START of the run rather than the end: a previous run's
    // process is gone, so its connections are too, and a test that fails part
    // way through leaves its database behind to be looked at.
    su.batch_execute(&format!(
        "DROP DATABASE IF EXISTS \"{database}\" WITH (FORCE)"
    ))
    .await
    .expect("drop any database left by a previous run");
    su.batch_execute(&format!(
        "CREATE DATABASE \"{database}\" OWNER \"{owner_role}\""
    ))
    .await
    .expect("create this test's own database");

    let migrate_url = url_for_database(&migrate_test_database_url(), &database);
    let app_url = url_for_database(&test_database_url(), &database);

    let migrate_config =
        Config::from_lookup(|k| (k == "DATABASE_URL").then(|| migrate_url.clone()))
            .expect("a DATABASE_URL-only config must always parse");
    let migrate_pool = fathom_server::db::pool(&migrate_config).expect("pool");
    let mut client = migrate_pool.get().await.expect("connect as the owner");
    fathom_server::migrate::run(&mut client)
        .await
        .expect("migrate this test's own database");

    let app_config = Config::from_lookup(|k| (k == "DATABASE_URL").then(|| app_url.clone()))
        .expect("a DATABASE_URL-only config must always parse");
    let runtime_role =
        fathom_server::db::runtime_role(&app_config).expect("the runtime URL must name a user");

    // **A role is cluster-wide and an advisory lock is not.** `ALTER ROLE
    // fathom_app ... PASSWORD` touches `pg_authid`, which every database in
    // this cluster shares, so it races with `migrated_pool`'s identical
    // statement and PostgreSQL reports "tuple concurrently updated". The lock
    // `migrated_pool` already takes lives in the SHARED test database, so this
    // takes it there too -- taking it in this test's own database would lock
    // nothing anybody else can see.
    let gate = migration_lock_on_the_shared_database().await;
    let provisioned = fathom_server::db::provision_runtime_login(
        &client,
        &runtime_role,
        password_in(&app_url).as_deref(),
    )
    .await;
    drop(gate);
    provisioned.expect("provision the runtime role's login");
    drop(client);

    fathom_server::db::pool(&app_config).expect("pool")
}

/// A database of its own, created and left EMPTY: the owner's connection to it and the
/// superuser's, for a test that migrates it by hand to an older version. `tag` as for
/// [`isolated_deployment`].
#[allow(dead_code)]
pub async fn isolated_unmigrated(tag: &str) -> (tokio_postgres::Client, tokio_postgres::Client) {
    assert!(
        tag.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
        "an isolated database's tag becomes its name: {tag:?}"
    );
    let database = isolated_database_name(tag);
    let su = superuser_client().await;
    let owner: tokio_postgres::Config = migrate_test_database_url()
        .parse()
        .expect("the migration URL must parse");
    let owner_role = owner.get_user().expect("a migration role").to_string();
    su.batch_execute(&format!(
        "DROP DATABASE IF EXISTS \"{database}\" WITH (FORCE)"
    ))
    .await
    .expect("drop any database left by a previous run");
    su.batch_execute(&format!(
        "CREATE DATABASE \"{database}\" OWNER \"{owner_role}\""
    ))
    .await
    .expect("create this test's own database");
    let url = url_for_database(&migrate_test_database_url(), &database);
    let (as_owner, connection) = tokio_postgres::connect(&url, NoTls)
        .await
        .expect("connect as the owner");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    (as_owner, superuser_on_isolated(tag).await)
}

/// Hold `migrate::MIGRATION_LOCK_KEY` in the shared test database, for the
/// length of a statement that changes something the whole cluster shares.
async fn migration_lock_on_the_shared_database() -> tokio_postgres::Client {
    let (client, connection) = tokio_postgres::connect(&migrate_test_database_url(), NoTls)
        .await
        .expect("connect to the shared test database");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
        .execute(
            "SELECT pg_advisory_lock($1)",
            &[&fathom_server::migrate::MIGRATION_LOCK_KEY],
        )
        .await
        .expect("take the migration lock");
    client
}

/// What [`isolated_deployment`] calls its database. It carries a fingerprint of
/// the shared test database, so two checkouts testing at once never drop each other's.
#[allow(dead_code)]
pub fn isolated_database_name(tag: &str) -> String {
    let shared: tokio_postgres::Config = migrate_test_database_url()
        .parse()
        .expect("the migration URL must parse");
    // FNV-1a: stable across runs and toolchains, and always eight characters.
    let mut scope: u32 = 0x811c_9dc5;
    for byte in shared.get_dbname().unwrap_or("fathom_test").bytes() {
        scope = (scope ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    let name = format!("fathom_isolated_{scope:08x}_{tag}");
    // PostgreSQL cuts longer names silently, and two cut names could collide.
    assert!(name.len() <= 63, "isolated database name too long: {name}");
    name
}

/// The RUNTIME role's connection string for one isolated deployment's own
/// database.
///
/// For the one test that has to run the SHIPPED BINARY rather than call into
/// this library: `tests/bootstrap_reissue.rs` proves that
/// `fathom-server reissue-bootstrap-token` never prints the token it mints,
/// and the only honest way to prove what a program prints is to run it and
/// read what it printed. That needs a `DATABASE_URL` to hand the child
/// process, which is this.
#[allow(dead_code)]
pub fn isolated_database_url(tag: &str) -> String {
    url_for_database(&test_database_url(), &isolated_database_name(tag))
}

/// A superuser connection to one isolated deployment's own database -- for the
/// tamper and the catalogue reads that have to see past every policy.
#[allow(dead_code)]
pub async fn superuser_on_isolated(tag: &str) -> tokio_postgres::Client {
    let mut config: tokio_postgres::Config = superuser_database_url()
        .parse()
        .expect("the superuser database URL must parse");
    config.dbname(isolated_database_name(tag));
    let (client, connection) = config
        .connect(NoTls)
        .await
        .expect("connect as superuser to the isolated database");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

/// The same connection string, pointed at another database.
///
/// Rebuilt from the driver's own parse rather than by string surgery, for the
/// same reason `superuser_client_on_test_database` does it that way. Test
/// credentials only: a password with a `@` or a `/` in it would need
/// percent-encoding, and these are `fathom_test_pw` and `fathom_app_pw`.
#[allow(dead_code)]
fn url_for_database(url: &str, database: &str) -> String {
    let parsed: tokio_postgres::Config = url.parse().expect("the URL must parse");
    let user = parsed.get_user().expect("a user");
    let password = parsed
        .get_password()
        .map(|p| format!(":{}", String::from_utf8_lossy(p)))
        .unwrap_or_default();
    let (host, port) = match (parsed.get_hosts().first(), parsed.get_ports().first()) {
        (Some(tokio_postgres::config::Host::Tcp(host)), Some(port)) => (host.clone(), *port),
        _ => ("127.0.0.1".to_string(), 5432),
    };
    format!("postgres://{user}{password}@{host}:{port}/{database}")
}

/// [`url_for_database`]'s counterpart: the same connection string, with a
/// different role's credentials, pointed at the SAME database rather than a
/// different one. What [`test_database_url`]'s default uses to stay pointed
/// at whatever database [`migrate_test_database_url`] names, rather than
/// carrying an independent, literal database name of its own that can drift
/// out of step with it.
fn url_for_role(url: &str, user: &str, password: &str) -> String {
    let parsed: tokio_postgres::Config = url.parse().expect("the URL must parse");
    let database = parsed.get_dbname().expect("a database name");
    let (host, port) = match (parsed.get_hosts().first(), parsed.get_ports().first()) {
        (Some(tokio_postgres::config::Host::Tcp(host)), Some(port)) => (host.clone(), *port),
        _ => ("127.0.0.1".to_string(), 5432),
    };
    format!("postgres://{user}:{password}@{host}:{port}/{database}")
}

/// A raw connection authenticated as the PostgreSQL bootstrap superuser --
/// deliberately not a pool, because the only thing this is ever used for is
/// proving `rls::assert_rls_binds` refuses it.
///
/// Panics with a message naming what to do, rather than silently skipping,
/// for the same reason `migrated_pool` does: this crate's tests answer to a
/// brief that requires a real database, not a mock.
#[allow(dead_code)]
pub async fn superuser_client() -> tokio_postgres::Client {
    let url = superuser_database_url();
    let (client, connection) = tokio_postgres::connect(&url, NoTls)
        .await
        .unwrap_or_else(|e| {
            panic!(
                "could not reach a real PostgreSQL superuser at {url:?} ({e}). Set \
             SUPERUSER_DATABASE_URL to point at one, or see `.github/workflows/ci.yml` for the \
             bootstrap `postgres` role this default expects."
            )
        });
    // The connection object drives the actual I/O; it must be polled for the
    // client to do anything. Spawned and deliberately dropped rather than
    // held: this connection lives exactly as long as the test that asked for
    // it, and there is no pool here to outlive it.
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

/// What a real client sends for a recovery code: `op_` plus lower-case hex,
/// exactly as typed. `credentials::parse_recovery_code` decodes it
/// server-side; a test must not hand `redeem_setup`/`check_setup` raw bytes.
#[allow(dead_code)]
pub fn recovery_code_text(token: &[u8]) -> Vec<u8> {
    let mut out = String::with_capacity(3 + token.len() * 2);
    out.push_str("op_");
    for byte in token {
        out.push_str(&format!("{byte:02x}"));
    }
    out.into_bytes()
}

/// A copy of the repository's `corpus/` in a fresh directory named for `name`, for a test that
/// builds an altered image from it (`EngineContext::load` on the returned root). The caller
/// removes it when done.
#[allow(dead_code)]
pub fn corpus_copy(name: &str) -> std::path::PathBuf {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let at = std::env::temp_dir().join(format!("fathom-engines-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&at);
    copy(&root.join("corpus"), &at.join("corpus"));
    at
}

/// Put a password (when given) and a confirmed app code on `account`, the state a mailed
/// reset needs (ADR-0055 decision 7). The code's secret is filler that nothing in a reset
/// opens, so a test that signs in with a real code enrols one instead.
#[allow(dead_code)]
pub async fn give_password_and_app_code(
    pool: &Pool,
    ring: &fathom_server::keys::KeyRing,
    account: &str,
    password: Option<&str>,
) {
    use fathom_server::credentials;
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    tx.execute("SELECT set_config('app.reset_custody', 'yes', true)", &[])
        .await
        .expect("reset custody");
    let mut next = credentials::read_credentials(&tx, ring, account)
        .await
        .expect("read")
        .expect("the account exists");
    if let Some(password) = password {
        next.password_hash = Some(credentials::hash_password(password).expect("hash"));
    }
    let now = fathom_server::crypto::now_unix();
    next.totp_secret_ct = Some(vec![0x5a; 36]);
    next.totp_secret_nonce = Some(vec![0x01; 12]);
    next.totp_secret_key_epoch = Some(1);
    next.totp_enrolled = true;
    next.totp_enrolled_at_unix = now;
    next.totp_last_step = Some(now / 30);
    let seal = credentials::seal_for_write(&tx, ring, account, &mut next, None)
        .await
        .expect("seal the credential columns");
    tx.execute(
        "UPDATE accounts SET password_hash = $2, totp_secret_ct = $3, totp_secret_nonce = $4, \
                totp_secret_key_epoch = $5, totp_enrolled_at = to_timestamp($6::bigint), \
                totp_last_step = $7, credential_seal = $8, credential_row_version = $9, \
                credential_seq = $10 \
          WHERE id = $1",
        &[
            &account,
            &next.password_hash,
            &next.totp_secret_ct,
            &next.totp_secret_nonce,
            &next.totp_secret_key_epoch,
            &next.totp_enrolled_at_unix,
            &next.totp_last_step,
            &seal,
            &next.credential_row_version,
            &next.seq_column(),
        ],
    )
    .await
    .expect("give the account a password and an app code");
    tx.commit().await.expect("commit");
}

/// An organisation made by §6.1's genesis, with one root Steward holding an enrolled key, so the
/// sealed grant walk (`grants::holds`, `members_holding`) answers for real. Answers the
/// organisation and its Steward. Added for the mail tests (ADR-0106); `tests/orders.rs` has the
/// same genesis with several stewards.
#[allow(dead_code)]
pub async fn a_stewarded_organisation(
    pool: &Pool,
    ring: &fathom_server::keys::KeyRing,
    name: &str,
) -> (
    fathom_server::repo::OrganisationId,
    fathom_server::repo::AccountId,
) {
    use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
    use fathom_server::grants::{self, Authority, EpochWatch, GenesisGrant};
    use fathom_server::repo;
    let unique = format!(
        "{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let steward = repo::create_account(pool, &format!("{unique}@example.org"), name)
        .await
        .expect("steward account")
        .id;
    let key = SoftwareKey::random().unwrap();
    let root = SoftwareKey::random().unwrap();
    let salt = [0x5au8; 16];
    let organisation_id = authority::derive_organisation_id(&root.public_key(), &salt);
    let root_fpr = authority::key_fingerprint(&root.public_key());
    let subject_key_fpr = authority::key_fingerprint(&key.public_key());
    let now = fathom_server::crypto::now_unix();
    let year = now + 365 * 24 * 3600;
    let facts = GrantFacts {
        organisation: &organisation_id,
        root_pubkey_fpr: &root_fpr,
        scope: "",
        subject: &steward.to_string(),
        subject_key_fpr: &subject_key_fpr,
        capability: Capability::Steward,
        granter: None,
        granter_key_fpr: &root_fpr,
        effective_from_unix: now,
        expires_at_unix: year,
        sole_steward_appointment: false,
        auth_epoch: 1,
    };
    let request = GenesisGrant {
        subject: steward,
        subject_key_fpr,
        capability: Capability::Steward,
        effective_from_unix: now,
        expires_at_unix: year,
        signature: root.sign(&authority::grant_bytes(&facts)),
    };
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let genesis = grants::bootstrap_organisation(
        &tx,
        ring,
        steward,
        &unique,
        &root.public_key(),
        &salt,
        &[request],
    )
    .await
    .expect("genesis");
    tx.commit().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let ctx = repo::open_tenant_context(&tx, genesis.organisation, steward)
        .await
        .expect("tenant context");
    let tenant_key = fathom_server::keys::tenant_key(&tx, ring, &ctx)
        .await
        .expect("tenant key");
    let watch = EpochWatch::new();
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    grants::enrol_software_key(&tx, &auth, &key.public_key())
        .await
        .expect("enrol");
    tx.commit().await.unwrap();
    (genesis.organisation, steward)
}

/// The backend a transaction runs on, for [`waits_on_a_lock`].
#[allow(dead_code)]
pub async fn backend_pid(tx: &tokio_postgres::Transaction<'_>) -> i32 {
    tx.query_one("SELECT pg_backend_pid()", &[])
        .await
        .expect("a backend pid")
        .get(0)
}

/// Return once backend `pid` is waiting on a lock that backend `holder` holds.
///
/// How a race test makes its interleaving happen rather than hoping for it: the other side
/// commits only after this returns. Panics after ten seconds, so an act that never waits fails
/// the test instead of hanging it.
#[allow(dead_code)]
pub async fn waits_on_a_lock(watcher: &tokio_postgres::Client, pid: i32, holder: i32) {
    for _ in 0..500 {
        let waiting: bool = watcher
            .query_one("SELECT $2 = ANY(pg_blocking_pids($1))", &[&pid, &holder])
            .await
            .expect("pg_blocking_pids")
            .get(0);
        if waiting {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("backend {pid} never waited on backend {holder}");
}
