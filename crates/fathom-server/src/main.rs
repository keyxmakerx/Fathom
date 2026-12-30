//! The binary. See `lib.rs` for what this server is and is not.
#![forbid(unsafe_code)]

use std::process::ExitCode;
use std::sync::Arc;

use fathom_server::config::Config;
use fathom_server::engine::EngineState;
use fathom_server::health::HealthState;
use fathom_server::{db, keys, log_startup, migrate, rls, AppState};

/// **ADR-0055 decision 3 retired `FATHOM_SINGLE_OPERATOR`; a deployment that
/// still sets it is refused, not quietly ignored.**
///
/// An installer who set it and got a running server would believe a control was
/// in force that no longer exists. The quorum is now `min(2, live independent
/// operators)`, counted off the register at every act. CLAUDE.md rule 2's spirit,
/// applied to configuration.
const RETIRED_SINGLE_OPERATOR: &str = "FATHOM_SINGLE_OPERATOR is set, and it was retired by ADR-0055 decision 3. Remove it from the environment and start again. The second signature is now min(2, live independent operators), counted from the operator register: a deployment with one operator adds a colleague alone, after the 24-hour delay, and needs no switch to do it.";

/// What the routers share: one session store, one epoch watch, one key ring, one address policy.
struct Shared {
    sessions: Arc<fathom_server::sessions::SessionStore>,
    watch: Arc<fathom_server::grants::EpochWatch>,
    operators: Arc<fathom_server::operators::OperatorStore>,
    ring: Arc<keys::KeyRing>,
    client_address: fathom_server::client_address::ClientAddress,
    engine_ctx: Arc<fathom_server::engines::EngineContext>,
    device_reader: Option<Arc<dyn fathom_server::device_read::Transport>>,
}

/// The routers an account's requests reach, each built from its own state.
struct Routers {
    api: fathom_server::api::ApiState,
    credential_api: fathom_server::api::CredentialApiState,
    claim_api: fathom_server::api::ClaimApiState,
    designs: fathom_server::design_api::DesignApiState,
    ai_api: fathom_server::ai_api::AiApiState,
}

#[tokio::main]
async fn main() -> ExitCode {
    // `43` §5.4: distroless has no shell or curl, so the binary is its own health
    // check. Handled first: it needs no configuration and must not fail for want of
    // DATABASE_URL, since the container running the probe is the one being probed.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = subcommand(&args).await {
        return code;
    }

    match serve().await {
        Ok(code) | Err(code) => code,
    }
}

/// One start, in order. A step that cannot go on answers the exit code the process ends with;
/// the order of these lines is the order of the start, and several steps depend on an earlier one.
async fn serve() -> Result<ExitCode, ExitCode> {
    let config = load_config()?;
    let engine = load_schema(&config)?;
    init_logging(&config);
    let pool = open_database(&config).await?;

    // ---- The keys, and the check that must run before any read ----
    //
    // ADR-0043 §4: a restore with the wrong key must say so, not surface as an AEAD tag failure.
    // `Arc` because the shipper holds the ring too.
    let ring = load_key_ring(&config)?;
    let fathom_key = load_vault_key(&config, &ring)?;
    let outside = outside_vaults(&config)?;
    register_keys(&pool, &ring).await?;

    let deployment = start_site_chain(&pool, &ring).await?;
    start_shippers(&config, &pool, &ring, &deployment);

    // ---- Sessions, and the first routes that need one ----
    //
    // `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §4. The store holds the pool, the
    // chain master (for the site-scoped row key a session MAC uses), the deployment
    // identity (in every challenge) and §13 item 7's limits. `EpochWatch` is the one
    // per-process value §3.4 step 3 asks for.
    let passkey_rp = passkey_relying_party(&config);
    let sessions = Arc::new(
        fathom_server::sessions::SessionStore::new(
            pool.clone(),
            Arc::clone(&ring),
            deployment.clone(),
            config.sign_in_limits,
        )
        .with_address_check(config.session_address_check)
        .with_passkeys(passkey_rp.clone()),
    );
    let watch = Arc::new(fathom_server::grants::EpochWatch::new());
    // ADR-0092: the overdue clock also runs on a timer, so an order's overdue rules are carried
    // out when nobody is signed in. It reads only each order's plain next-due time, and opens an
    // order as the system account once that time has passed.
    fathom_server::orders::spawn_clock(pool.clone(), Arc::clone(&ring), Arc::clone(&watch));
    let client_address = client_address_policy(&config);
    let api = fathom_server::api::ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::clone(&watch),
        ring: Arc::clone(&ring),
        client_address: client_address.clone(),
    };

    // The design routes share the session store and epoch watch with the session
    // routes: two `SessionStore`s would be two nonce tables in one process, and two
    // `EpochWatch`es would defeat §3.4 step 3's single per-process value.
    //
    // The catalogue is read once, here, never from a request: a per-request disk
    // read would let an authenticated caller force disk work. A catalogue that will
    // not load is a startup failure with file and line. `load_catalogue` wants the
    // directory holding both `corpus/` and `schema/`, `schema_root`'s parent.
    let (catalogue, explainers, engine_ctx) = load_corpus(&config, &engine)?;
    // ADR-0063: the design heads and the stream hub, and the one connection that
    // listens for commits and authority changes made by any process.
    let live = start_live(&config)?;
    // ADR-0072 decision 13: the connector exists only when the operator named the address
    // AI apps reach this server at.
    let ai_connector = config.ai_connector.clone().map(Arc::new);
    match &ai_connector {
        Some(c) => tracing::info!(
            mcp = %c.resource(),
            sign_in = %c.sign_in_origin(),
            "the AI connector is on"
        ),
        None => tracing::info!("the AI connector is off (FATHOM_AI_PUBLIC_URL is unset)"),
    }
    // ADR-0072: the AI router has its own state and its own extractor; it is given the
    // pool and one budget, never the session store, so nothing on it can verify a session.
    let ai_api = fathom_server::ai_api::AiApiState {
        pool: sessions.pool().clone(),
        ring: Arc::clone(&ring),
        watch: Arc::clone(&watch),
        live: Arc::clone(&live),
        client_address: client_address.clone(),
        registrations: fathom_server::sessions::AppRegistrationBudget::new(Arc::clone(&sessions)),
        connector: ai_connector.clone(),
    };
    // ADR-0082: the reader's socket, shared by the Steward routes and Admin › Settings.
    let device_reader = config.device_reader.clone().map(|path| {
        Arc::new(fathom_server::device_read::SocketTransport { path })
            as Arc<dyn fathom_server::device_read::Transport>
    });
    // The log shipping worker opens an HTTPS token's vault login under the same key.
    let ship_fathom_key = fathom_key.clone();
    let designs = fathom_server::design_api::DesignApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::clone(&watch),
        ring: Arc::clone(&ring),
        fathom_key,
        outside,
        catalogue,
        explainers,
        client_address: client_address.clone(),
        live,
        invitation_limits: fathom_server::invitations::Limits::STANDARD,
        picture_count_budget: fathom_server::picture_count::Budget::STANDARD,
        ai_connector,
        termix: config.termix.clone(),
        device_reader: device_reader.clone(),
        engines: Some(Arc::clone(&engine_ctx)),
        log_ship: Arc::new(config.log_ship.clone()),
    };

    // The operator plane. ADR-0055 decision 3: the quorum is `min(2, live
    // independent operators)`, counted off the register at every act, not
    // configured.
    let operators = Arc::new(fathom_server::operators::OperatorStore::new(
        pool.clone(),
        Arc::clone(&ring),
        deployment.clone(),
    ));

    let mail = start_mail(&config, &pool, &ring, &operators)?;
    start_log_shipping(&config, &pool, &ring, ship_fathom_key);
    let (placement, placement_refresher) = start_placement(&pool, &ring, &deployment).await?;

    // First start mints the first operator. ADR-0057 decision 1: no token file; the
    // one-time setup secret is minted once below, after this block, for every
    // shape (first start, adoption, any still-pending start).
    //
    // The first operator is named after the notice address, which the installer
    // already knows and which the console shows beside their operator id.
    let notice_address = config.operator_notice_address.clone().unwrap_or_default();
    reseal_legacy_operators(&operators).await?;
    seed_image_engines(&pool, &ring, &deployment, &engine_ctx).await?;
    bootstrap_first_operator(&operators, &config, &notice_address).await?;
    let (credentials_for_setup, setup_secret) = open_setup(
        &config,
        &pool,
        &ring,
        &deployment,
        &operators,
        &notice_address,
    )
    .await;
    report_operator_register(&operators).await?;
    let firmware = open_firmware(&config, &pool, &operators, &client_address)?;
    let client_root = open_client_root(&config)?;

    // ---- ADR-0055 stream (a): the credential routes ----
    //
    // Built before `AdminState` takes `sessions` and `operators` by value. Its own
    // state, not a widened `ApiState` (see `api::CredentialApiState`).
    let credential_api = fathom_server::api::CredentialApiState {
        sessions: Arc::clone(&sessions),
        // The same store the setup-secret check built: one pool, ring and deployment id.
        credentials: Arc::new(credentials_for_setup.with_mail(Arc::clone(&mail))),
        operators: Arc::clone(&operators),
        setup_secret,
        client_address: client_address.clone(),
        watch: Arc::clone(&watch),
        passkeys: Some(Arc::new(fathom_server::passkeys::PasskeyStore::new(
            pool.clone(),
            Arc::clone(&ring),
            deployment.clone(),
            passkey_rp,
        ))),
    };

    // ---- ADR-0057 decision 5: the organisation claim ----
    //
    // Built before `AdminState` takes `operators` by value.
    let claim_api = fathom_server::api::ClaimApiState {
        sessions: Arc::clone(&sessions),
        operators: Arc::clone(&operators),
        client_address: client_address.clone(),
    };

    let admin = fathom_server::admin::AdminState {
        // ADR-0055 stream (c): cloned, not moved; the placement router needs the same
        // session store.
        sessions: Arc::clone(&sessions),
        operators: Arc::clone(&operators),
        ring: Arc::clone(&ring),
        client_address: client_address.clone(),
    };
    tracing::info!(
        window_seconds = config.sign_in_limits.window.as_secs(),
        max_per_account = config.sign_in_limits.max_per_account,
        max_per_source = config.sign_in_limits.max_per_source,
        "sign-in limits"
    );

    let health = Arc::new(HealthState {
        pool,
        timeout: config.health_timeout,
    });

    let listener = match tokio::net::TcpListener::bind(&config.bind).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(error = %e, bind = %config.bind, "could not bind");
            return Err(ExitCode::from(6));
        }
    };

    tracing::info!(bind = %config.bind, "listening");

    let exposure = console_exposure(&config, &client_address, &placement);
    let shared = Shared {
        sessions: Arc::clone(&sessions),
        watch: Arc::clone(&watch),
        operators: Arc::clone(&operators),
        ring: Arc::clone(&ring),
        client_address: client_address.clone(),
        engine_ctx: Arc::clone(&engine_ctx),
        device_reader: device_reader.clone(),
    };
    let admin_router = admin_router(&shared, admin, &placement, &exposure);
    let routers = Routers {
        api,
        credential_api,
        claim_api,
        designs,
        ai_api,
    };
    let app = assemble_app(
        &shared,
        &config,
        health,
        engine,
        exposure,
        routers,
        admin_router,
        firmware,
        client_root,
    );
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await;

    // Stopped here so a shutdown does not leave a task holding a pooled connection.
    placement_refresher.abort();

    match served {
        Ok(()) => {
            tracing::info!("stopped cleanly");
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            tracing::error!(error = %e, "stopped with an error");
            Ok(ExitCode::FAILURE)
        }
    }
}

/// The configuration, before logging, so a bad one fails on stderr.
fn load_config() -> Result<Config, ExitCode> {
    // Configuration BEFORE logging, so a bad configuration fails on stderr.
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fathom-server: {e}");
            return Err(ExitCode::from(2));
        }
    };

    // ADR-0055 stream (b). Before the schema, logging or database: a deployment
    // that believes a retired control is in force must not get a running server.
    // See `RETIRED_SINGLE_OPERATOR`.
    if config.single_operator {
        eprintln!("fathom-server: {RETIRED_SINGLE_OPERATOR}");
        return Err(ExitCode::from(2));
    }
    Ok(config)
}

/// The schema tree, read before logging like the configuration.
fn load_schema(config: &Config) -> Result<Arc<EngineState>, ExitCode> {
    // The schema tree, like the config: read before logging, fail on stderr. A
    // schema that fails to parse or fails its own gates (`engine::EngineState::load`)
    // is as fundamental as a missing DATABASE_URL (`FATHOM_SCHEMA_ROOT`,
    // `config.rs`).
    let engine = match EngineState::load(std::path::Path::new(&config.schema_root)) {
        Ok(e) => Arc::new(e),
        Err(e) => {
            eprintln!("fathom-server: {e}");
            return Err(ExitCode::from(7));
        }
    };
    Ok(engine)
}

/// The log subscriber, and the one line that says what is configured.
fn init_logging(config: &Config) {
    tracing_subscriber::fmt()
        .with_max_level(config.log_level.to_tracing())
        // No ANSI. RUSTSEC-2025-0055 is untrusted input logged with escape sequences
        // intact; 0.3.23 escapes them and the `ansi` feature is off in the manifest.
        // This line is the third layer.
        .with_ansi(false)
        .with_target(true)
        .init();

    // The redacted URL, never the real one. `Config::database_for_logging` fails
    // safe: anything it cannot parse confidently is fully redacted. It lives in the
    // library so G6's test drives this exact line.
    log_startup(config);
}

/// The master and chain keys.
fn load_key_ring(config: &Config) -> Result<Arc<keys::KeyRing>, ExitCode> {
    // ---- The keys, and the check that must run before any read ----
    //
    // ADR-0043 §4: *"a restore with the wrong key must report 'this database was
    // encrypted under master key a41f...; the configured key is 9c02...' rather than
    // surfacing as an AEAD tag failure that reads like corruption."*
    //
    // `Arc` because the shipper holds it too: `audit::spawn`'s threshold entries are
    // sealed site-chain entries, so the background task needs the chain master.
    let ring = match keys::KeyRing::load(&config.master_key, &config.chain_key, true) {
        Ok(r) => Arc::new(r),
        Err(e) => {
            tracing::error!(
                error = %e,
                master_key = %config.master_key.describe(),
                chain_key = %config.chain_key.describe(),
                "refusing to start: the key material could not be loaded"
            );
            return Err(ExitCode::from(10));
        }
    };
    Ok(ring)
}

/// The vault key, which may be absent (the vault's copies are then off).
fn load_vault_key(
    config: &Config,
    ring: &keys::KeyRing,
) -> Result<Option<Arc<fathom_server::vault_fathom::FathomKey>>, ExitCode> {
    // ADR-0071: the vault's own root, for Fathom's copies of the logins people let it use. A
    // third key so that the database and the master key together still open no login; refused
    // if it is either of the other two.
    // A keys volume from before 2026-10-25 has no `vault.key`, and an install whose compose
    // front end kept the old compose text never runs the key step that writes one (the `db`
    // container's start since 2026-10-31, a one-shot `keys-init` before that). That
    // server starts with the vault's Fathom copies and outside vaults off and says what to do,
    // rather than crash-looping on an image update (`FathomKey::load_at_startup`).
    let fathom_key = match fathom_server::vault_fathom::FathomKey::load_at_startup(
        &config.vault_key,
    ) {
        Ok(Some(k)) if k.id() == ring.master_key_id() || k.id() == ring.chain_key_id() => {
            tracing::error!(
                vault_key = %config.vault_key.describe(),
                "refusing to start: vault.key is the same 32 bytes as the master key or the chain key"
            );
            return Err(ExitCode::from(10));
        }
        Ok(Some(k)) => {
            tracing::info!(
                vault_key_id = %k.id(),
                vault_key_source = %k.describe_source(),
                "vault key loaded"
            );
            Some(Arc::new(k))
        }
        Ok(None) => {
            tracing::warn!(
                vault_key = %config.vault_key.describe(),
                "vault.key does not exist and this server cannot create it, so letting Fathom \
                 use logins and outside vaults are off; everything else works. Update this \
                 install's compose file to the current compose.yaml and redeploy: its db container \
                 makes vault.key at start and leaves the other keys alone (docs/RUNNING-IT.md)"
            );
            None
        }
        Err(e) => {
            tracing::error!(
                error = %e,
                vault_key = %config.vault_key.describe(),
                "refusing to start: the vault key could not be loaded"
            );
            return Err(ExitCode::from(10));
        }
    };
    Ok(fathom_key)
}

/// The one outbound HTTPS client, for people's outside vaults.
fn outside_vaults(config: &Config) -> Result<Arc<fathom_server::vault_outside::Outside>, ExitCode> {
    // ADR-0071 part four: the one outbound HTTPS client, for people's outside vaults.
    let outside = match fathom_server::vault_outside::https::Https::new(
        config.outside_vault_ca.as_deref(),
        config.outside_vault_hosts.clone().unwrap_or_default(),
    ) {
        Ok(net) => Arc::new(fathom_server::vault_outside::Outside {
            net: Box::new(net),
            allowed_hosts: config.outside_vault_hosts.clone(),
            pgp: config.passbolt_helper.clone().map(|path| {
                Box::new(fathom_server::vault_outside::passbolt::SocketPgp { path })
                    as Box<dyn fathom_server::vault_outside::passbolt::Pgp>
            }),
        }),
        Err(e) => {
            tracing::error!(error = %e, "refusing to start: the outside vault CA file could not be read");
            return Err(ExitCode::from(10));
        }
    };
    Ok(outside)
}

/// Says where the keys came from, and stamps both with the database that holds their data.
async fn register_keys(
    pool: &deadpool_postgres::Pool,
    ring: &keys::KeyRing,
) -> Result<(), ExitCode> {
    {
        let (master_source, chain_source) = ring.describe_sources();
        // ADR-0043 §10: the key file gets its own named volume and a startup log line
        // saying that volume must never be archived with the database. "Tar all the
        // volumes" would otherwise put both halves in one archive.
        tracing::info!(
            master_key_id = %ring.master_key_id(),
            master_key_source = %master_source,
            chain_key_id = %ring.chain_key_id(),
            chain_key_source = %chain_source,
            "keys loaded. The key volume must never be archived with a database backup: \
             together they are both halves. Copy it off the machine, somewhere the database \
             backups are not, and test a restore with it."
        );
    }

    match pool.get().await {
        Ok(client) => {
            if let Err(e) = keys::register_master_key(&client, ring).await {
                tracing::error!(error = %e, "refusing to start");
                return Err(ExitCode::from(11));
            }
            // The same stamp for the other root. Without it a lost chain key file (which
            // `KeyRing::load(..., true)` silently recreates) makes every history report
            // "broken at entry 1": an operator error rendered as an attack.
            if let Err(e) = keys::register_chain_master_key(&client, ring).await {
                tracing::error!(error = %e, "refusing to start");
                return Err(ExitCode::from(11));
            }
        }
        Err(e) => {
            tracing::error!(kind = %summarise(&e), "could not reach the database at startup");
            return Err(ExitCode::from(5));
        }
    }
    Ok(())
}

/// The deployment identity, and this start's entry on the site chain.
async fn start_site_chain(
    pool: &deadpool_postgres::Pool,
    ring: &keys::KeyRing,
) -> Result<String, ExitCode> {
    // ---- The site chain, and the deployment identity it is sealed under ----
    //
    // `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §7.1 derives the site chain key over
    // a `deployment_id`, stamped on first start and never changed. §7.2's
    // `deployment_started` is appended on every start, so an unauthorised restart
    // is a row somebody can point at.
    let deployment = match pool.get().await {
        Ok(mut client) => {
            let registered = match fathom_server::chains::register_deployment(&**client).await {
                Ok(id) => id,
                Err(e) => {
                    tracing::error!(error = %e, "could not establish this deployment's identity");
                    return Err(ExitCode::from(12));
                }
            };
            let tx = match client.transaction().await {
                Ok(tx) => tx,
                Err(e) => {
                    tracing::error!(error = %e, "could not open a transaction for the site chain");
                    return Err(ExitCode::from(12));
                }
            };
            let appended = fathom_server::chains::record_deployment_started(
                &tx,
                ring,
                &registered,
                // The newest migration's number, not the count: numbers can have gaps while
                // work that claimed them is still unmerged (0064 to 0067 against 0068).
                migrate::MIGRATIONS.last().map_or(0, |m| m.version),
            )
            .await;
            match appended {
                Ok(entry) => {
                    if let Err(e) = tx.commit().await {
                        tracing::error!(error = %e, "could not commit the site chain entry");
                        return Err(ExitCode::from(12));
                    }
                    tracing::info!(
                        deployment = %registered,
                        site_chain_seq = entry.seq,
                        "site chain appended: deployment_started"
                    );
                }
                Err(e) => {
                    // Refuse to start rather than serve with no site chain: an audit trail that
                    // begins whenever it happened to work cannot be reasoned about.
                    tracing::error!(error = %e, "could not append to the site chain");
                    return Err(ExitCode::from(12));
                }
            }
            registered
        }
        Err(e) => {
            tracing::error!(kind = %summarise(&e), "could not reach the database at startup");
            return Err(ExitCode::from(5));
        }
    };
    Ok(deployment)
}

/// Shipping the audit trail and the access lines off the box, when a destination is named.
fn start_shippers(
    config: &Config,
    pool: &deadpool_postgres::Pool,
    ring: &Arc<keys::KeyRing>,
    deployment: &str,
) {
    // ---- Shipping the trail off the box (§9) ----
    //
    // **The absence of a destination is stated, not tolerated silently.** §9 permits
    // no witness but requires it to be permanently marked; §7.4 forbids calling an
    // un-countersigned target an anchor. Receipts are deferred (§15.6), so the
    // deployment is `unwitnessed` either way and the line says so in both branches.
    match &config.audit_syslog {
        Some(target) => {
            tracing::info!(
                destination = %target,
                deployment = %deployment,
                "audit shipping enabled: one RFC 5424 line per sealed entry over TCP. Entries \
                 spool in PostgreSQL when the destination is unreachable and drain in order when \
                 it returns; nothing is dropped and shipping never blocks a write. This \
                 deployment is UNWITNESSED: no countersigned receipt exists yet, so the \
                 destination is a folder and not an anchor."
            );
            fathom_server::audit::spawn(
                pool.clone(),
                target.clone(),
                fathom_server::audit::DEFAULT_INTERVAL,
                config.audit_spool_bounds,
                Arc::clone(ring),
                deployment.to_owned(),
                fathom_server::db::listener_config(config).ok(),
            );
        }
        None => {
            tracing::info!(
                deployment = %deployment,
                "FATHOM_AUDIT_SYSLOG is not set: audit entries are SPOOL-ONLY. Every sealed \
                 entry is written and queued in PostgreSQL, and nothing ships anywhere. This \
                 deployment is UNWITNESSED: nothing outside this machine holds a copy of the \
                 audit trail, so a party who holds the machine holds all of it."
            );
        }
    }

    // ---- The access lines, to a log server too, when one is named ----
    if let Some(target) = &config.access_syslog {
        tracing::info!(
            destination = %target,
            "access lines for the operator console and sign-in are also sent to this log \
             server, one RFC 5424 line each over TCP, best effort: a line that cannot be sent \
             is dropped and counted, and this log keeps it."
        );
        fathom_server::access_ship::start(target.clone());
    }
}

/// Passkeys are scoped to `FATHOM_PUBLIC_URL`'s host; without a usable one they are off.
fn passkey_relying_party(config: &Config) -> Option<fathom_server::webauthn::RelyingParty> {
    // ADR-0100: passkeys are scoped to FATHOM_PUBLIC_URL's host, the one address people open
    // Fathom at (the same setting mail links use). Unset, or an address that cannot be an RP ID
    // (an IP address), turns passkeys off and says why; the app code is unaffected.
    match config.public_url.as_deref() {
        None => {
            tracing::warn!(
                "FATHOM_PUBLIC_URL is not set, so passkeys are off: people sign in with the code \
                 from their authenticator app. Set it to the address people open Fathom at."
            );
            None
        }
        Some(url) => match fathom_server::webauthn::RelyingParty::from_public_url(url) {
            Ok(rp) => Some(rp),
            Err(why) => {
                tracing::warn!(
                    reason = why,
                    "FATHOM_PUBLIC_URL cannot scope a passkey, so passkeys are off; a passkey \
                     needs https:// and a domain name, or http://localhost"
                );
                None
            }
        },
    }
}

/// One address policy for every route that counts one.
fn client_address_policy(config: &Config) -> fathom_server::client_address::ClientAddress {
    // One address policy for every route that counts one
    // (`src/client_address.rs`). Parsed from text the config already validated, so
    // the `expect` cannot fire.
    let client_address = fathom_server::client_address::ClientAddress::new(
        config.trusted_client_ip_header.clone(),
        fathom_server::client_address::parse_trusted_proxies(&config.trusted_proxies.join(","))
            .expect("config refuses an unparseable FATHOM_TRUSTED_PROXIES"),
    )
    .with_hops(config.forwarded_hops);
    match client_address.header_name() {
        None => tracing::warn!(
            "client addresses: the peer. Behind a reverse proxy that is the proxy, so every \
             client shares one sign-in rate-limit bucket and one address in the audit trail, \
             and ADR-0057 decision 7's session address binding compares the proxy with itself \
             and never ends a session; \
             set FATHOM_TRUSTED_PROXIES to the proxy's address or range to count clients apart"
        ),
        Some(header) => tracing::info!(
            header,
            trusted_proxies = ?config.trusted_proxies,
            hops = client_address.hops(),
            "client addresses: the forwarding header, believed only from the trusted proxies"
        ),
    }
    client_address
}

/// The equipment catalogue, the explainers and the image's engines, each read once, here.
#[allow(clippy::type_complexity)]
fn load_corpus(
    config: &Config,
    engine: &EngineState,
) -> Result<
    (
        Arc<Vec<fathom_corpus::catalogue::Model>>,
        Arc<Vec<fathom_corpus::model::ExplainerEntry>>,
        Arc<fathom_server::engines::EngineContext>,
    ),
    ExitCode,
> {
    let corpus_root = std::path::Path::new(&config.schema_root)
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf();
    let catalogue = match fathom_server::design_api::load_catalogue(&corpus_root) {
        Ok(models) => {
            tracing::info!(
                models = models.len(),
                root = %corpus_root.display(),
                "equipment catalogue loaded"
            );
            Arc::new(models)
        }
        Err(e) => {
            tracing::error!(
                file = %e.file,
                line = e.line,
                gate = ?e.gate,
                message = %e.message,
                root = %corpus_root.display(),
                "the equipment catalogue could not be loaded; refusing to start"
            );
            return Err(ExitCode::from(8));
        }
    };
    let explainers = match fathom_server::design_api::load_explainers(&corpus_root) {
        Ok(entries) => {
            tracing::info!(entries = entries.len(), "explainers loaded");
            Arc::new(entries)
        }
        Err(e) => {
            tracing::error!(
                file = %e.file,
                line = e.line,
                message = %e.message,
                root = %corpus_root.display(),
                "the corpus could not be loaded; refusing to start"
            );
            return Err(ExitCode::from(8));
        }
    };
    // ADR-0044 Phase 5: the image's engines, built from the tree and checked once here. One the
    // tree cannot build, or that fails its own check, would be an engine the image cannot serve,
    // so it stops the start like a catalogue that will not load.
    let engine_ctx = match fathom_server::engines::EngineContext::load(
        &corpus_root,
        engine.schema(),
    ) {
        Ok((ctx, warnings)) => {
            for warning in warnings {
                tracing::warn!(%warning, "an image engine's signature was left off");
            }
            Arc::new(ctx)
        }
        Err(e) => {
            tracing::error!(error = %e, "the image's engines could not be built; refusing to start");
            return Err(ExitCode::from(8));
        }
    };
    Ok((catalogue, explainers, engine_ctx))
}

/// The design heads and the stream hub, and the one connection that listens for commits and
/// authority changes made by any process.
fn start_live(config: &Config) -> Result<Arc<fathom_server::live::Live>, ExitCode> {
    let head_bytes = std::env::var("FATHOM_HEAD_CACHE_BYTES")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(fathom_server::live::DEFAULT_HEAD_BYTES);
    let live =
        fathom_server::live::Live::new(fathom_server::live::DEFAULT_HEAD_THREADS, head_bytes);
    match fathom_server::db::listener_config(config) {
        Ok(listener) => live.listen(listener),
        Err(e) => {
            tracing::error!(error = %e, "the live listener could not be configured; refusing to start");
            return Err(ExitCode::from(8));
        }
    }
    Ok(live)
}

/// Mail: the relay's TLS settings, where links point, and the worker that empties the outbox.
fn start_mail(
    config: &Config,
    pool: &deadpool_postgres::Pool,
    ring: &Arc<keys::KeyRing>,
    operators: &Arc<fathom_server::operators::OperatorStore>,
) -> Result<Arc<fathom_server::mail::Mail>, ExitCode> {
    // ---- ADR-0085: mail ----
    //
    // The TLS settings for the relay (Mozilla's roots, plus `FATHOM_SMTP_CA`), where links
    // point (`FATHOM_PUBLIC_URL`), and the worker that empties the outbox. A bad CA file stops
    // the start, as `FATHOM_OUTSIDE_VAULT_CA` does: a mail relay Fathom cannot verify is one it
    // will not send to.
    let mail_tls = match fathom_server::mail::smtp::Tls::new(config.smtp_ca.as_deref()) {
        Ok(t) => Arc::new(t),
        Err(e) => {
            tracing::error!(error = %e, "could not build the mail TLS settings; refusing to start");
            return Err(ExitCode::from(6));
        }
    };
    let mail = Arc::new(
        fathom_server::mail::Mail::new(config.public_url.clone(), Arc::clone(&mail_tls))
            .with_operators(Arc::clone(operators)),
    );
    fathom_server::mail::install(Arc::clone(&mail));
    if config.public_url.is_none() {
        tracing::warn!(
            "FATHOM_PUBLIC_URL is not set, so no mail with a link is written: no password reset \
             and no invitation by mail. Set it to the address people open Fathom at."
        );
    }
    tokio::spawn(fathom_server::mail::run(
        pool.clone(),
        Arc::clone(ring),
        Arc::clone(operators),
        mail_tls,
    ));
    // Decided cable corrections are kept a year (#126, migration 0145).
    tokio::spawn(fathom_server::corrections::run_sweeps(pool.clone()));
    Ok(mail)
}

/// Each organisation's trail to its own log server, when the operator lists one.
fn start_log_shipping(
    config: &Config,
    pool: &deadpool_postgres::Pool,
    ring: &Arc<keys::KeyRing>,
    ship_fathom_key: Option<Arc<fathom_server::vault_fathom::FathomKey>>,
) {
    // Sign-off d49: each organisation's trail to its own log server, when the operator lists one.
    if config.log_ship.hosts.is_empty() {
        tracing::info!(
            "FATHOM_LOG_SHIPPING_HOSTS is not set: no organisation can ship its trail to a log server"
        );
    } else {
        tracing::info!(
            hosts = ?config.log_ship.hosts,
            "log shipping: Stewards may send their organisation's trail to these hosts only, over \
             TLS to a certificate they pin"
        );
    }
    // Run either way: with no host listed it sends nothing, but still bounds what waits for
    // an organisation that had turned shipping on (attack round, finding 3).
    fathom_server::log_ship::worker::spawn(
        pool.clone(),
        Arc::clone(ring),
        Arc::new(config.log_ship.clone()),
        fathom_server::db::listener_config(config).ok(),
        ship_fathom_key,
    );
}

/// Where the console answers, as the console set it, and the task that keeps that fresh.
async fn start_placement(
    pool: &deadpool_postgres::Pool,
    ring: &Arc<keys::KeyRing>,
    deployment: &str,
) -> Result<
    (
        Arc<fathom_server::placement::PlacementStore>,
        tokio::task::JoinHandle<()>,
    ),
    ExitCode,
> {
    // ADR-0055 stream (c): where the console answers, as the console set it
    // (`src/placement.rs`). Loaded once; refreshed on every placement write, by the
    // sweep, and every `placement::SNAPSHOT_TTL` by the task below, so no query per
    // request and a placement written by another process is honoured without a
    // restart.
    let placement = Arc::new(fathom_server::placement::PlacementStore::new(
        pool.clone(),
        Arc::clone(ring),
        deployment.to_owned(),
    ));
    match placement.refresh().await {
        Ok(_) => {}
        Err(e) => {
            tracing::error!(
                error = ?e,
                "the console placement could not be read; refusing to start rather than \
                 answering the console on every host because a query failed"
            );
            return Err(ExitCode::from(14));
        }
    }
    // The snapshot re-reads on a timer, so `fathom-server console-placement --reset`
    // (decision 11's way back from a lockout) takes effect on THIS process without
    // a restart.
    let placement_refresher =
        fathom_server::placement::PlacementStore::spawn_snapshot_refresher(Arc::clone(&placement));
    tracing::info!(
        ttl_seconds = fathom_server::placement::SNAPSHOT_TTL.as_secs(),
        "the console placement snapshot re-reads on this interval, so a placement written by \
         another process -- `console-placement --reset` on the host, or the other container -- \
         is honoured here without a restart"
    );
    Ok((placement, placement_refresher))
}

/// Brings every `operators` row sealed by an older build up to this build's seal.
async fn reseal_legacy_operators(
    operators: &fathom_server::operators::OperatorStore,
) -> Result<(), ExitCode> {
    // **Before either of them**: every `operators` row sealed by a build older than
    // ADR-0055's fix round is brought up to this build's seal.
    //
    // `first_independent_signin_at` is now inside the operator row seal (it decides
    // whether a second signature is required). Older rows fail `verify_operator_row`
    // on the sign-in, seconding and adoption paths, so an upgrade would refuse to
    // start. Runs first, every start; idempotent.
    match operators.reseal_legacy_operator_rows().await {
        Ok(0) => {}
        Ok(rows) => tracing::warn!(
            rows,
            "re-sealed {rows} operator row(s) written by a build before ADR-0055's fix \
             round. Their seal did not cover first_independent_signin_at; it does now, \
             and nothing else about the rows changed"
        ),
        Err(e) => {
            tracing::error!(
                error = ?e,
                "an operator row verifies under neither this build's row seal nor the one \
                 every build before ADR-0055's fix round wrote, so it was not written by \
                 this server; refusing to start. This is an integrity alarm and not a \
                 permission error: the row named in the error was edited in the database, \
                 and the way back is a restore"
            );
            return Err(ExitCode::from(9));
        }
    }
    Ok(())
}

/// The image's engines, installed on a server that has never had them.
async fn seed_image_engines(
    pool: &deadpool_postgres::Pool,
    ring: &Arc<keys::KeyRing>,
    deployment: &str,
    engine_ctx: &Arc<fathom_server::engines::EngineContext>,
) -> Result<(), ExitCode> {
    // The image's engines, installed on a server that has never had them and kept in step while
    // the image is what installed them (`engines::seed_from_image`). Sealed on the site chain as
    // `image`. A failure here leaves the browser's gate without dictionaries, so it stops the start.
    {
        let seeded =
            fathom_server::engines::seed_on_start(pool, ring, deployment, engine_ctx).await;
        match seeded {
            Ok(did) => {
                for line in did {
                    tracing::info!(%line, "engines from the image");
                }
            }
            Err(e) => {
                tracing::error!(error = %e, "the image's engines could not be installed; refusing to start");
                return Err(ExitCode::from(8));
            }
        }
    }
    Ok(())
}

/// A first start mints the first operator; every later start finds it, and an upgrade adopts it.
async fn bootstrap_first_operator(
    operators: &fathom_server::operators::OperatorStore,
    config: &Config,
    notice_address: &str,
) -> Result<(), ExitCode> {
    match operators
        .bootstrap_first_operator(notice_address, notice_address)
        .await
    {
        Ok(bootstrap) => {
            // The invitation `bootstrap_first_operator` mints is never handed to anybody (no
            // token file, ADR-0057 decision 1), so it is inert and expires on its own. The
            // setup secret a person redeems is minted below from `FATHOM_SETUP_PASSWORD`.
            tracing::warn!(
                operator_id = %bootstrap.operator_id,
                "FIRST START: an operator was created for FATHOM_OPERATOR_NOTICE_ADDRESS. \
                 Whether setup is open, and how, is decided below."
            );
        }
        // Every start after the first; not an error.
        //
        // **It is also where an upgrade lands.** A deployment whose first start ran
        // before ADR-0055 has an operator and an install record but no binding, so
        // nobody could sign in and `recover-operator` refused (it resolves an address
        // through the binding). `adopt_first_operator_from_install` answers
        // `Adoption::Nothing` on every deployment without that shape, and a NAMED
        // refusal on shapes that have something to adopt and cannot.
        Err(fathom_server::operators::OperatorError::AlreadyBootstrapped) => {
            use fathom_server::operators::{Adoption, AdoptionRefusal};
            match operators.adopt_first_operator_from_install().await {
                // The ADR-0055-native case, and the only silent one: every operator already
                // holds a binding, or the first start has not run. Every other shape says
                // something, so "nothing happened" is distinguishable from "nothing needed to
                // happen".
                Ok(Adoption::Nothing) => {}
                Ok(Adoption::Adopted(adopted)) => match adopted.invitation {
                    // As the first-start arm: this invitation is never handed out (ADR-0057
                    // decision 1), so it is inert. The setup secret is minted below.
                    Some(_) => {
                        tracing::warn!(
                            operator_id = %adopted.operator_id,
                            notice_address = %adopted.notice_address,
                            retired_keys = adopted.retired_keys,
                            ended_sessions = adopted.ended_sessions,
                            "UPGRADE: the operator created before this build was bound to \
                             the install address. Whether setup is open, and how, is \
                             decided below."
                        );
                    }
                    // ADR-0055 decision 9: the account already holds a credential and a confirmed
                    // authenticator, so there is nothing to hand anybody. A token would be a second
                    // bearer secret beside a stronger route.
                    //
                    // **The words below are the words on the screen** (ADR-0056 decision 4): the
                    // factor is an authenticator app wherever a person reads it.
                    None => tracing::warn!(
                        operator_id = %adopted.operator_id,
                        notice_address = %adopted.notice_address,
                        retired_keys = adopted.retired_keys,
                        ended_sessions = adopted.ended_sessions,
                        "UPGRADE: the operator created before this build was bound to the \
                         install address, and WHOEVER HOLDS THE ACCOUNT AT THAT ADDRESS NOW \
                         HOLDS THE OPERATOR CUSTODY. No token was written and none is needed: \
                         that account already holds a credential and a confirmed \
                         authenticator, so it signs in with those and registers an operator \
                         key from the \
                         console. Its own sessions were not ended -- only the operator \
                         principal's were -- so a browser already signed in to that account \
                         stays signed in."
                    ),
                },
                // ---- the refusals ----
                //
                // None is a reason to take a running site down. Each is said once per start,
                // distinctly, until somebody acts on it.
                Ok(Adoption::Refused(AdoptionRefusal::AccountDisabled {
                    operator_id,
                    account_id,
                    address,
                })) => tracing::error!(
                    operator_id = %operator_id,
                    account_id = %account_id,
                    notice_address = %address,
                    "the account at the install address is disabled, so the operator was not \
                     bound; enable it or restore. Binding it would have been permanent -- a \
                     binding cannot be rewritten at any privilege level -- and the token it \
                     would have minted would redeem into a sign-in that refuses"
                ),
                Ok(Adoption::Refused(AdoptionRefusal::AccountAlreadyBound {
                    operator_id,
                    account_id,
                    address,
                    bound_to,
                })) => tracing::error!(
                    operator_id = %operator_id,
                    already_bound_to_operator_id = %bound_to,
                    account_id = %account_id,
                    notice_address = %address,
                    "the account at the install address already holds the custody of another \
                     operator, so the operator created before this build was not bound: one \
                     account holds one operator custody and a binding cannot be moved. \
                     Whoever is meant to hold this seat needs an account at an address of \
                     their own, or a restore"
                ),
                Ok(Adoption::Refused(AdoptionRefusal::OperatorDisabled {
                    operator_id,
                    address,
                })) => tracing::warn!(
                    operator_id = %operator_id,
                    notice_address = %address,
                    "the operator created before this build is disabled, so it was not bound \
                     to the install address and nobody gained a way in from it. Nothing here \
                     re-enables an operator; if this deployment has no other live operator, \
                     the way back is a restore"
                ),
                Ok(Adoption::Refused(AdoptionRefusal::NoInstallRecord { operators })) => {
                    tracing::warn!(
                        operators,
                        "this deployment has operators and no site_install row, so there is no \
                         notice address to bind one to and nothing was adopted. That row is \
                         written on the first start and no role can rewrite it, so this is a \
                         restore that left it behind"
                    )
                }
                Ok(Adoption::Refused(AdoptionRefusal::SeveralCandidates {
                    operator_ids,
                    address,
                })) => tracing::error!(
                    operator_ids = ?operator_ids,
                    notice_address = %address,
                    "more than one operator has no creator and no binding, so which of them \
                     the install address belongs to is not this server's to guess; none was \
                     bound. Disable the ones that are not the seat, and this start will adopt \
                     the one that is"
                ),
                Err(e) => {
                    tracing::error!(
                        error = ?e,
                        "the operator created before this build could not be bound to the install \
                         address; refusing to start rather than running a deployment nobody can \
                         sign in to"
                    );
                    return Err(ExitCode::from(9));
                }
            }
        }
        Err(e) => {
            tracing::error!(
                error = ?e,
                notice_address_set = config.operator_notice_address.is_some(),
                "could not bootstrap the first operator; refusing to start. On a first start, set FATHOM_OPERATOR_NOTICE_ADDRESS to the address that should receive operator notices."
            );
            return Err(ExitCode::from(9));
        }
    }
    Ok(())
}

/// ADR-0057 decision 1: the setup password. Answers the store it built, and the secret when
/// setup is open.
async fn open_setup(
    config: &Config,
    pool: &deadpool_postgres::Pool,
    ring: &Arc<keys::KeyRing>,
    deployment: &str,
    operators: &fathom_server::operators::OperatorStore,
    notice_address: &str,
) -> (
    fathom_server::credentials::CredentialStore,
    Option<fathom_server::credentials::SetupSecret>,
) {
    // ---- ADR-0057 decision 1: the setup password, replacing the token file ----
    //
    // Every start while setup is pending means the first operator has no stored
    // credential: the first start, the adoption path, and any later pending start.
    // One check covers all three: `credentials::CredentialStore::operator_pending_setup`.
    let credentials_for_setup = fathom_server::credentials::CredentialStore::new(
        pool.clone(),
        Arc::clone(ring),
        deployment.to_owned(),
    );
    // A `docker compose restart` does NOT re-read `.env`; it keeps the container's
    // existing environment (docker/compose `docs/reference/compose_restart.md`).
    // Messages asking for `.env` to be edited therefore say what does re-read it.
    const REREAD_ENV: &str = "run `docker compose up -d` -- a plain `docker compose restart` \
         does not re-read .env";
    let setup_secret = match &config.setup_password {
        None => {
            tracing::warn!(
                "FATHOM_SETUP_PASSWORD is not set; setup is closed. Set FATHOM_SETUP_PASSWORD \
                 (15+ characters, in single quotes) in .env, then {REREAD_ENV}; setup then stays \
                 open for 30 minutes."
            );
            None
        }
        Some(setup_password) => match fathom_server::credentials::check_password(
            setup_password.expose(),
            notice_address,
        ) {
            Err(rule) => {
                tracing::warn!(
                    rule = %rule,
                    "FATHOM_SETUP_PASSWORD does not meet the account password policy; setup is \
                     closed. Set FATHOM_SETUP_PASSWORD (15+ characters, in single quotes) in \
                     .env, then {REREAD_ENV}; setup then stays open for 30 minutes."
                );
                None
            }
            Ok(()) => match credentials_for_setup.operator_pending_setup().await {
                Ok(None) => {
                    // Decision 1's own warning: a secret left in `.env` after it no longer does
                    // anything.
                    tracing::warn!(
                        "FATHOM_SETUP_PASSWORD is set, and this deployment's first operator has \
                         already finished setup; remove FATHOM_SETUP_PASSWORD from .env, then \
                         {REREAD_ENV}."
                    );
                    None
                }
                Ok(Some(operator_id)) => match operators.issue_setup_token(&operator_id).await {
                    Ok(invitation) => {
                        // `Instant`, not `SystemTime`: this process's monotonic clock, so a wall-clock
                        // step (NTP, manual change, leap second) cannot open or close the window early.
                        let closes_at = std::time::Instant::now()
                            + fathom_server::credentials::SETUP_SECRET_WINDOW;
                        tracing::warn!(
                            operator_id = %operator_id,
                            window_seconds = fathom_server::credentials::SETUP_SECRET_WINDOW
                                .as_secs(),
                            "SETUP IS OPEN for 30 minutes: open this server in a browser and \
                             enter the setup password FATHOM_SETUP_PASSWORD holds in .env. No \
                             token file is written; the password is the only thing to type."
                        );
                        Some(fathom_server::credentials::SetupSecret::new(
                            setup_password.expose(),
                            invitation.token,
                            closes_at,
                        ))
                    }
                    Err(e) => {
                        tracing::error!(
                            error = ?e,
                            operator_id = %operator_id,
                            "could not open setup for the first operator this start; setup is \
                             closed until the next start"
                        );
                        None
                    }
                },
                Err(e) => {
                    tracing::error!(
                        error = ?e,
                        "could not tell whether this deployment's first operator has finished \
                         setup; setup is closed this start"
                    );
                    None
                }
            },
        },
    };
    (credentials_for_setup, setup_secret)
}

/// What this start says about the operator register, and the quorum it records.
async fn report_operator_register(
    operators: &fathom_server::operators::OperatorStore,
) -> Result<(), ExitCode> {
    // ---- colleagues a pre-ADR-0055 build created ----
    //
    // The adoption above binds exactly one operator: the one with no `created_by`.
    // An operator created through the console before ADR-0055 has a `created_by` and
    // no binding, and sign-in resolves operator custody THROUGH the binding, so
    // that person cannot get in and nothing can give them a route.
    //
    // They still count towards the quorum (the count uses `disabled_at` and
    // `first_independent_signin_at`, not the binding). Changing what a second
    // signature means on a live deployment is a decision, not a fix, so their ids
    // are named at every start for an operator to disable from the console.
    match operators.operators_without_a_binding().await {
        Ok(ids) if ids.is_empty() => {}
        Ok(ids) => tracing::warn!(
            operator_ids = ?ids,
            count = ids.len(),
            "these operators hold no account custody, so nobody can sign in as them: they were \
             created by a build before ADR-0055 and only the first operator can be adopted. \
             They still count towards the operator quorum. Disable them from the console, or \
             the number of signatures this deployment thinks it has is not the number it has"
        ),
        Err(e) => {
            // Not fatal: a warning about a shape somebody must act on by hand; failing to
            // compute it is no reason to refuse a start.
            tracing::error!(
                error = ?e,
                "could not check for operators with no account custody; the start continues \
                 and this check runs again at the next one"
            )
        }
    }

    // ---- ADR-0055 stream (b): what this start says out loud ----
    //
    // §5.3 wanted `single_operator_mode` on the site chain *"at every startup, so
    // nobody can later claim two-person control was in force"*. Decision 3 makes it
    // a DERIVED fact, written at every start: an auditor sees how many pairs of
    // hands the deployment ran on, and when, without trusting any process's
    // environment.
    //
    // **After the bootstrap**: on a first start the register is empty until then,
    // and "zero operators" would be true of a moment nobody cares about.
    let live_operators = match operators.record_single_operator_mode().await {
        Ok(seq) => match operators.live_independent_operators().await {
            Ok(live) => {
                tracing::info!(
                    site_chain_seq = seq,
                    live_independent_operators = live,
                    "the operator quorum for this start was recorded on the site chain"
                );
                live
            }
            Err(e) => {
                tracing::error!(error = ?e, "could not count the operator register; refusing to start");
                return Err(ExitCode::from(9));
            }
        },
        Err(e) => {
            tracing::error!(error = ?e, "could not record the operator quorum; refusing to start");
            return Err(ExitCode::from(9));
        }
    };

    // ADR-0055 decision 4: *"with one live operator the server warns at every start
    // and the console shows a standing banner that escalates weekly. It never blocks
    // work."* This is the first half; `GET /admin/notices` is the second.
    if live_operators < 2 {
        tracing::warn!(
            live_independent_operators = live_operators,
            "THIS DEPLOYMENT HAS ONE OPERATOR who can act. GitHub's own advice, verbatim: 'if \
             an organisation only has one owner, the organisation's projects can become \
             inaccessible if the owner is unreachable.' Add a colleague in the console: one \
             operator may do it alone, and it applies after the 24-hour delay. Until then, the \
             only way back from a lost browser is `fathom-server recover-operator <address>` on \
             this host."
        );
    }

    // ADR-0055 decision 7's last sentence: *"Until SMTP is applied, every start
    // logs: 'recovery by mail is unavailable until SMTP is set in the console; until
    // then the only recovery is fathom-server recover-operator'."*
    //
    // A read that FAILS is not treated as "no SMTP": a settings row that does not
    // stand up to its sealed entry is an incident
    // (`operators::OperatorError::SettingUnresolvable`) and would be buried.
    match operators.effective_setting("smtp").await {
        Ok(None) => tracing::warn!(
            "recovery by mail is unavailable until SMTP is set in the console; until then the \
             only recovery is `fathom-server recover-operator`"
        ),
        Ok(Some(_)) => {}
        Err(e) => tracing::error!(
            error = ?e,
            "the SMTP setting could not be resolved. This is not the same as it being unset: \
             treat it as an incident and read the site chain"
        ),
    }
    Ok(())
}

/// Firmware staging (ADR-0045). Absent configuration means the routes are not mounted.
fn open_firmware(
    config: &Config,
    pool: &deadpool_postgres::Pool,
    operators: &fathom_server::operators::OperatorStore,
    client_address: &fathom_server::client_address::ClientAddress,
) -> Result<Option<Arc<fathom_server::firmware::FirmwareStore>>, ExitCode> {
    // Firmware staging (ADR-0045). Absent configuration means the routes are not
    // mounted: a route that answers is a route an attacker can probe. The directory
    // is proved writable HERE with a probe file, so a deployment that cannot stage
    // learns it at startup, not mid-maintenance-window.
    let firmware = match &config.firmware_dir {
        None => {
            tracing::info!("firmware is off: FATHOM_FIRMWARE=off");
            None
        }
        Some(dir) if config.firmware_dir_defaulted && !std::path::Path::new(dir).is_dir() => {
            tracing::info!(
                directory = %dir,
                "firmware is off: no FATHOM_FIRMWARE_DIR, and the default folder is not here \
                 (it is in the container image)"
            );
            None
        }
        Some(dir) => {
            let base = config.firmware_fetch_base_url.clone();
            match fathom_server::firmware::FirmwareStore::open(
                std::path::PathBuf::from(dir),
                config.firmware_max_bytes,
                base.clone(),
                client_address.clone(),
            )
            .map(|store| {
                store.with_space_limits(
                    config.firmware_organisation_max_bytes,
                    config.firmware_total_max_bytes,
                )
            })
            .and_then(|store| {
                // The opt-in SCP/SFTP add-on (deploy/ssh-fetch): off unless its spool is named.
                match fathom_server::firmware::SshFetchConfig::from_env(|k| std::env::var(k).ok()) {
                    Ok(Some(ssh)) => {
                        tracing::info!(host = %ssh.host, port = ssh.port, "the SCP/SFTP add-on is on");
                        Ok(store.with_ssh_fetch(Some(ssh)))
                    }
                    Ok(None) => Ok(store),
                    Err(why) => Err(fathom_server::firmware::StoreUnusable {
                        directory: std::path::PathBuf::from(dir),
                        why,
                    }),
                }
            }) {
                Ok(store) => {
                    tracing::info!(
                        directory = %dir,
                        max_image_bytes = config.firmware_max_bytes,
                        organisation_max_bytes = config.firmware_organisation_max_bytes,
                        total_max_bytes = config.firmware_total_max_bytes,
                        fetch_base_url = base.as_deref().unwrap_or("(none: set it on Admin › Firmware)"),
                        "firmware staging enabled. The download address must be one a DEVICE \
                         can reach, which is often not the one a browser uses."
                    );
                    let store = Arc::new(store);
                    // Sign-off r71: Admin › Firmware shows these as the starting values.
                    operators.set_firmware_file(store.file_values());
                    tracing::info!(
                        every_days = fathom_server::firmware::RECHECK_EVERY_DAYS,
                        "each stored firmware image is hashed again once a week; one that \
                         no longer matches is marked and logged, and is never sent"
                    );
                    fathom_server::firmware::spawn_recheck(pool.clone(), Arc::clone(&store));
                    if let Some(cfg) = store.ssh_fetch() {
                        // Expired and orphaned spool files go, and a closed window's stuck grants are retried,
                        // with nobody pressing anything.
                        fathom_server::firmware::ssh::spawn_sweep(pool.clone(), cfg.clone());
                    }
                    Some(store)
                }
                // The image's own folder, not named by anyone, and not writable: a compose
                // with a read-only root and no firmware volume. Start with firmware off and
                // say what to add, rather than refusing a server that started yesterday.
                Err(e) if config.firmware_dir_defaulted => {
                    tracing::warn!(
                        error = %e,
                        directory = %dir,
                        "firmware is off: mount a writable volume at this folder, owned by \
                         65532, to turn it on (docs/RUNNING-IT.md)"
                    );
                    None
                }
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        directory = %dir,
                        "the firmware staging directory is unusable; refusing to start"
                    );
                    return Err(ExitCode::from(11));
                }
            }
        }
    };
    Ok(firmware)
}

/// The web client, served by this binary.
fn open_client_root(
    config: &Config,
) -> Result<Option<fathom_server::client::ClientRoot>, ExitCode> {
    // The web client, served by this binary (`src/client.rs`). A root with no
    // `index.html` is refused at startup, not found as a 404 on the first visit.
    let client_root = match &config.client_root {
        None => {
            tracing::info!("no FATHOM_CLIENT_ROOT; serving the API only");
            None
        }
        Some(dir) => match fathom_server::client::ClientRoot::open(dir) {
            Ok(root) => {
                tracing::info!(directory = %root.path().display(), "serving the web client");
                Some(root)
            }
            Err(e) => {
                tracing::error!(
                    error = %e,
                    directory = %dir,
                    "FATHOM_CLIENT_ROOT is not a built client; refusing to start"
                );
                return Err(ExitCode::from(13));
            }
        },
    };
    Ok(client_root)
}

/// Where the operator console answers: confined to the configured hosts and sources, or open.
fn console_exposure(
    config: &Config,
    client_address: &fathom_server::client_address::ClientAddress,
    placement: &fathom_server::placement::PlacementStore,
) -> fathom_server::admin_exposure::AdminExposure {
    // `into_make_service_with_connect_info`, not the router directly: §13 item 7's
    // source bucket needs the peer address, or every sign-in would count into one
    // bucket named "unknown".
    //
    // Where the operator console answers (`src/admin_exposure.rs`): confined to the
    // configured hosts and sources, or open, which the log says plainly.
    let exposure = fathom_server::admin_exposure::AdminExposure::new(
        config.admin_hosts.clone(),
        config
            .admin_sources
            .iter()
            .filter_map(|s| fathom_server::admin_exposure::Cidr::parse(s)),
        client_address.clone(),
    );
    // ADR-0055 stream (c): the policy also reads the console's own placement, so the
    // gate is ALWAYS mounted; a layer not mounted at startup cannot start enforcing
    // a placement written later.
    let exposure = exposure.with_placement(placement.view());
    if exposure.environment_wins() {
        tracing::info!(
            hosts = ?exposure.hosts(),
            sources = ?config.admin_sources,
            "the operator console answers only on these hosts and from these addresses; \
             elsewhere its paths are 404. FATHOM_ADMIN_HOSTS/FATHOM_ADMIN_SOURCES win over any \
             placement set in the console, and the console's form is read-only"
        );
    } else if exposure.confines() {
        tracing::info!(
            "the operator console answers only where its placement says (set in the console \
             itself, ADR-0055 decision 11); elsewhere its paths are 404"
        );
    } else {
        tracing::warn!(
            "the operator console (/admin, /enrolment/operator) answers on every host and from \
             every address; set FATHOM_ADMIN_HOSTS and/or FATHOM_ADMIN_SOURCES, or move it from \
             the console itself, to confine it"
        );
    }
    exposure
}

/// The operator console's routes, inside the exposure gate.
fn admin_router(
    shared: &Shared,
    admin: fathom_server::admin::AdminState,
    placement: &Arc<fathom_server::placement::PlacementStore>,
    exposure: &fathom_server::admin_exposure::AdminExposure,
) -> axum::Router {
    fathom_server::admin::router(admin)
        // `POST /admin/placement`, INSIDE the same gate: moving the console is a console
        // act.
        .merge(fathom_server::placement::router(
            fathom_server::placement::PlacementState {
                sessions: Arc::clone(&shared.sessions),
                placement: Arc::clone(placement),
                client_address: shared.client_address.clone(),
            },
        ))
        // ADR-0070: `GET /admin/backups`, the Backups panel. It reads what the nightly
        // service wrote into the backups volume (`FATHOM_BACKUP_DIR`, mounted read-only).
        .merge(fathom_server::backup_status::router(
            fathom_server::backup_status::BackupStatusState {
                sessions: Arc::clone(&shared.sessions),
                client_address: shared.client_address.clone(),
                dir: std::env::var("FATHOM_BACKUP_DIR")
                    .ok()
                    .filter(|d| !d.trim().is_empty())
                    .map(std::path::PathBuf::from),
                current: fathom_server::backup_cli::current_ids(
                    shared.ring.master_key_id(),
                    shared.ring.chain_key_id(),
                ),
            },
        ))
        // ADR-0082 §4.4: `GET /admin/device-read`, whether this server reads devices. Shown,
        // never set: it is `FATHOM_DEVICE_READ`, an environment setting.
        .merge(fathom_server::device_read_admin::router(
            fathom_server::device_read_admin::DeviceReadAdminState {
                sessions: Arc::clone(&shared.sessions),
                client_address: shared.client_address.clone(),
                reader: shared.device_reader.clone(),
            },
        ))
        // ADR-0108: what waits for a second admin, cancel, and a new admin's setup code.
        .merge(fathom_server::admin_console::router(
            fathom_server::admin_console::AdminConsoleState {
                sessions: Arc::clone(&shared.sessions),
                operators: Arc::clone(&shared.operators),
                client_address: shared.client_address.clone(),
            },
        ))
        // ADR-0044 Phase 5: Admin › Engines, inside the same gate.
        .merge(fathom_server::engines::admin_router(
            fathom_server::engines::EnginesAdminState {
                sessions: Arc::clone(&shared.sessions),
                operators: Arc::clone(&shared.operators),
                client_address: shared.client_address.clone(),
                ctx: Arc::clone(&shared.engine_ctx),
            },
        ))
        // The confirmation and the sweep: the first verified `/admin` request on the new
        // host inside the window confirms; an expired window writes its sealed revert.
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(placement),
            fathom_server::placement::confirm_on_the_new_host,
        ))
        .layer(axum::middleware::from_fn_with_state(
            exposure.clone(),
            fathom_server::admin_exposure::gate,
        ))
}

/// Every router, merged, with the access log and the two security headers over all of it.
#[allow(clippy::too_many_arguments)]
fn assemble_app(
    shared: &Shared,
    config: &Config,
    health: Arc<HealthState>,
    engine: Arc<EngineState>,
    exposure: fathom_server::admin_exposure::AdminExposure,
    routers: Routers,
    admin_router: axum::Router,
    firmware: Option<Arc<fathom_server::firmware::FirmwareStore>>,
    client_root: Option<fathom_server::client::ClientRoot>,
) -> axum::Router {
    let mut app = fathom_server::router_with_placement(
        AppState { health, engine },
        // The same policy as the console's gate, so the flag and the 404 never disagree.
        exposure,
    )
    .merge(fathom_server::api::router(routers.api))
    // ADR-0055 stream (a). Account-plane, on every host like `/session`;
    // deliberately NOT inside `admin_router`, so not behind `admin_exposure`.
    .merge(fathom_server::api::credential_router(
        routers.credential_api,
    ))
    // ADR-0057 decision 5. Account-plane, on every host, like the credential routes.
    .merge(fathom_server::api::claim_router(routers.claim_api))
    .merge(fathom_server::design_api::router(routers.designs))
    // ADR-0072 decision 2. Account-plane, on every host; a separate router so its surface
    // is one file.
    .merge(fathom_server::ai_api::router(routers.ai_api))
    // Cards r134 and r135: `GET /about`, the build and which outside connections are on.
    // Account-plane, on every host, so everyone signed in can see where their data may go.
    .merge(fathom_server::about::router(
        fathom_server::about::AboutState {
            sessions: Arc::clone(&shared.sessions),
            client_address: shared.client_address.clone(),
            connections: fathom_server::about::Connections {
                device_read: shared.device_reader.is_some(),
                outside_vaults: config
                    .outside_vault_hosts
                    .as_ref()
                    .is_some_and(|h| !h.is_empty()),
                passbolt: config.passbolt_helper.is_some(),
                offsite_backup: false,
                audit_syslog: config.audit_syslog.is_some(),
                access_syslog: config.access_syslog.is_some(),
                termix: config.termix.is_some(),
            },
            reader: shared.device_reader.clone(),
            backup_dir: std::env::var("FATHOM_BACKUP_DIR")
                .ok()
                .filter(|d| !d.trim().is_empty())
                .map(std::path::PathBuf::from),
        },
    ))
    // ADR-0044 Phase 5: `GET /engines/dictionaries`, what the browser's redaction gate loads.
    // Account-plane, on every host, like `/about`.
    .merge(fathom_server::engines::router(
        fathom_server::engines::EnginesState {
            sessions: Arc::clone(&shared.sessions),
            client_address: shared.client_address.clone(),
            ring: Arc::clone(&shared.ring),
            ctx: Arc::clone(&shared.engine_ctx),
        },
    ))
    .merge(admin_router);
    if let Some(store) = firmware {
        app = app.merge(fathom_server::firmware::router(
            fathom_server::firmware::FirmwareState {
                sessions: Arc::clone(&shared.sessions),
                watch: Arc::clone(&shared.watch),
                ring: Arc::clone(&shared.ring),
                store,
            },
        ));
    }
    // Last, so every API route wins over a file of the same name.
    if let Some(root) = client_root {
        app = root.attach(app);
    }
    // One line per console request and per sign-in, with the client's own address
    // beside the proxy's (`access_log.rs`). Outside the console's gate, so the 404s
    // it answers off the console's hosts are logged too.
    let app = app.layer(axum::middleware::from_fn_with_state(
        shared.client_address.clone(),
        fathom_server::access_log::log,
    ));
    // ADR-0055 stream (c), decision 12's two headers, over EVERYTHING including the
    // fallback serving the client's files.
    fathom_server::client::with_security_headers(
        app,
        fathom_server::client::SecurityHeaders::new(shared.client_address.clone())
            .with_termix(config.termix.as_ref()),
    )
}

/// The subcommands, or `None` to run the server. Each one exits the process with its own code.
async fn subcommand(args: &[String]) -> Option<ExitCode> {
    if args.first().map(String::as_str) == Some("healthcheck") {
        let addr = match args.iter().position(|a| a == "--addr") {
            Some(i) => args.get(i + 1).cloned(),
            None => None,
        }
        .unwrap_or_else(|| "127.0.0.1:8080".to_string());

        return Some(match fathom_server::healthcheck::probe(&addr).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                // stderr, not tracing: no subscriber is installed and this process lives one
                // second.
                eprintln!("fathom-server: unhealthy: {why}");
                ExitCode::FAILURE
            }
        });
    }
    // `recover-operator`: prints a ten-minute setup code for an operator who
    // ALREADY EXISTS, records the act on the site chain, and mints no operator
    // (ADR-0055 decision 8). `recover_operator` below carries the argument. Unlike
    // `healthcheck` it needs the full configuration, database and keys.
    if args.first().map(String::as_str) == Some("recover-operator") {
        let Some(address) = args.get(1) else {
            eprintln!("fathom-server: recover-operator takes one argument, the operator's address");
            return Some(ExitCode::from(2));
        };
        if args.len() > 2 {
            eprintln!("fathom-server: recover-operator takes exactly one argument");
            return Some(ExitCode::from(2));
        }
        return Some(recover_operator(address, false).await);
    }
    // ADR-0055 decision 8: `reissue-bootstrap-token` folds into `recover-operator`.
    // Kept as an alias (it is in `docs/OPERATING.md`'s drill). With no address it
    // falls back to FATHOM_OPERATOR_NOTICE_ADDRESS.
    if args.first().map(String::as_str) == Some("reissue-bootstrap-token") {
        if args.len() > 2 {
            eprintln!("fathom-server: reissue-bootstrap-token takes at most one argument");
            return Some(ExitCode::from(2));
        }
        let address = match args.get(1) {
            Some(a) => a.clone(),
            None => match std::env::var("FATHOM_OPERATOR_NOTICE_ADDRESS") {
                Ok(a) if !a.trim().is_empty() => a.trim().to_string(),
                _ => {
                    eprintln!(
                        "fathom-server: reissue-bootstrap-token is an alias for \
                         `recover-operator <address>` (ADR-0055 decision 8) and needs an \
                         address: pass one, or set FATHOM_OPERATOR_NOTICE_ADDRESS"
                    );
                    return Some(ExitCode::from(2));
                }
            },
        };
        return Some(recover_operator(&address, true).await);
    }
    // ADR-0055 stream (c), decision 11's last sentence: the way back in when a
    // placement locked everyone out of the console. Run ON THE HOST, where the key
    // volume is mounted; needs the full configuration and keys.
    if args.first().map(String::as_str) == Some("console-placement") {
        if args.get(1).map(String::as_str) != Some("--reset") || args.len() > 2 {
            eprintln!("fathom-server: console-placement takes exactly `--reset`");
            return Some(ExitCode::from(2));
        }
        return Some(reset_console_placement().await);
    }
    // ADR-0070: backups. None of the three needs the database or the full
    // configuration; `pg_dump` and `pg_restore` do the database's part.
    match args.first().map(String::as_str) {
        Some("backup") => return Some(fathom_server::backup_cli::backup(&args[1..])),
        Some("engine") => return Some(fathom_server::engine_cli::run(&args[1..])),
        Some("keys-file") => return Some(fathom_server::backup_cli::keys_file(&args[1..])),
        Some("restore") => return Some(fathom_server::backup_cli::restore(&args[1..])),
        Some("dump-from") => return Some(fathom_server::backup_cli::dump_from(&args[1..])),
        _ => {}
    }
    if !args.is_empty() {
        eprintln!(
            "fathom-server: the subcommands are `healthcheck [--addr HOST:PORT]`, \
             `recover-operator <address>` (with `reissue-bootstrap-token` kept as a deprecated \
             alias), `console-placement --reset`, `backup`, `keys-file`, `restore` and \
             `dump-from` (docs/OPERATING.md, Backups), and `engine` (docs/ENGINES.md); with no \
             arguments it runs the server"
        );
        return Some(ExitCode::from(2));
    }
    None
}

/// Migrate as the migration role (then drop it), open the runtime pool, and refuse to go on
/// unless row-level security binds that pool's role. The error is the process's exit code.
async fn open_database(config: &Config) -> Result<deadpool_postgres::Pool, ExitCode> {
    // ---- The migration role, used once, then dropped ----
    //
    // `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §15.0: the migration role owns the
    // schema and holds `CREATEROLE`. It applies outstanding migrations and makes the
    // runtime role (`migrations/0006_runtime_role.sql`, `NOLOGIN`) able to log in
    // (`db::provision_runtime_login`). Then this pool goes out of scope, so nothing
    // past this block holds the migration credential.
    //
    // `FATHOM_MIGRATE_DATABASE_URL` unset is supported: the server still starts if
    // the schema is already current, checked below against the runtime connection by
    // `migrate::verify_current`.
    match db::migration_pool(config) {
        Ok(Some(migrate_pool)) => {
            if let Some(migrate_url) = config.migrate_database_for_logging() {
                tracing::info!(migrate_database = %migrate_url, "migrating");
            }

            let mut migrate_client = match migrate_pool.get().await {
                Ok(c) => c,
                Err(e) => {
                    tracing::error!(
                        kind = %summarise(&e),
                        "could not reach the database as the migration role"
                    );
                    return Err(ExitCode::from(5));
                }
            };

            // Same gate as the runtime role's below: `FORCE ROW LEVEL SECURITY` does not
            // bind a superuser or `BYPASSRLS`, and the migration role owns every table.
            if let Err(e) = rls::assert_rls_binds(&migrate_client).await {
                tracing::error!(error = %e, "refusing to start (migration role)");
                return Err(ExitCode::from(8));
            }

            // `migrate::run`'s advisory lock covers only `run`, and
            // `provision_runtime_login` writes cluster-wide state (`pg_authid`) that two
            // racing processes could both touch. Held across both calls; `pg_advisory_lock`
            // is session-level and re-entrant, so `run`'s own acquisition nests.
            if let Err(e) = migrate_client
                .execute(
                    "SELECT pg_advisory_lock($1)",
                    &[&migrate::MIGRATION_LOCK_KEY],
                )
                .await
            {
                tracing::error!(error = %e, "could not take the migration lock");
                return Err(ExitCode::from(4));
            }

            // Migrations before the listener binds: a half-migrated schema serves from a
            // state nobody designed.
            let migration_result = migrate::run(&mut migrate_client).await;

            // Determined while the lock is held, reported only after release, so the lock
            // is never left taken behind an early return.
            let runtime_role_result = db::runtime_role(config);
            let provision_result = match &runtime_role_result {
                Ok(role) => {
                    let runtime_password = config.runtime_login_password();
                    let runtime_password = runtime_password.as_ref().map(|p| p.expose().as_str());
                    Some(db::provision_runtime_login(&migrate_client, role, runtime_password).await)
                }
                Err(_) => None,
            };

            let _ = migrate_client
                .execute(
                    "SELECT pg_advisory_unlock($1)",
                    &[&migrate::MIGRATION_LOCK_KEY],
                )
                .await;

            match migration_result {
                Ok(0) => tracing::info!("schema is up to date"),
                Ok(n) => tracing::info!(applied = n, "migrations applied"),
                Err(e) => {
                    tracing::error!(error = %e, "migrations failed");
                    return Err(ExitCode::from(4));
                }
            }
            if let Err(e) = runtime_role_result {
                tracing::error!(error = %e, "could not determine the runtime role's name");
                return Err(ExitCode::from(3));
            }
            if let Err(e) = provision_result.expect("Ok(_) checked just above") {
                tracing::error!(error = %e, "could not provision the runtime role's login");
                return Err(ExitCode::from(4));
            }
            // `migrate_client` and `migrate_pool` drop at the end of this arm.
        }
        Ok(None) => {
            tracing::info!(
                "no migration credential configured; the runtime role must already exist, be \
                 able to log in, and be at the schema version this binary expects"
            );
        }
        Err(e) => {
            tracing::error!(error = %e, "could not build the migration connection pool");
            return Err(ExitCode::from(3));
        }
    }

    // ---- The runtime pool: serves every request from here on ----
    let pool = match db::pool(config) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(error = %e, "could not build the connection pool");
            return Err(ExitCode::from(3));
        }
    };

    // The tenant-isolation gate, before the listener binds, against the RUNTIME
    // role, which every request uses. Migration `0002` FORCEs row-level security,
    // but Postgres exempts superusers and `BYPASSRLS` roles unconditionally. The
    // shipped `compose.yaml` once connected as such a role, so every isolation
    // policy was inert in production while tests (which use a restricted role)
    // passed. This asks the database what the role is and refuses to start rather
    // than warn.
    match pool.get().await {
        Ok(client) => {
            if let Err(e) = rls::assert_rls_binds(&client).await {
                tracing::error!(error = %e, "refusing to start");
                return Err(ExitCode::from(8));
            }

            if config.migrate_database_url.is_none() {
                match migrate::verify_current(&client).await {
                    Ok(true) => {
                        tracing::info!("schema is up to date (no migration credential configured)")
                    }
                    Ok(false) => {
                        tracing::error!(
                            "the schema is not at the version this binary expects, and no \
                             migration credential was configured to bring it there"
                        );
                        return Err(ExitCode::from(9));
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "the schema does not match what this binary expects");
                        return Err(ExitCode::from(4));
                    }
                }
            }
        }
        Err(e) => {
            // deadpool's error Display does not carry the password, but that is not this
            // binary's guarantee to make, so it is summarised.
            tracing::error!(kind = %summarise(&e), "could not reach the database at startup");
            return Err(ExitCode::from(5));
        }
    }
    Ok(pool)
}

/// **`fathom-server recover-operator <address>`**: ADR-0055 decision 8's
/// break-glass, and the one command here that mints a bearer secret with no
/// session behind it.
///
/// Read `operators::OperatorStore::recover_operator` first: it carries the
/// argument for why a host command that works AFTER an operator key exists is not
/// a backdoor, and what it refuses (it mints no operator; an unknown address
/// writes nothing).
///
/// - **The code goes to stdout, and nowhere else**: not the log, a file or an
///   error message. The person who typed the command reads it off the terminal
///   and it dies in ten minutes (`operators::RECOVERY_SETUP_TOKEN_LIFETIME`). The
///   log line names the operator, the expiry and the site-chain `seq`: nothing an
///   attacker holding the logs can use.
/// - **Key material is loaded, never created.** Startup passes
///   `create_if_missing: true`; this passes `false`, because a chain key invented
///   here would make every entry sealed under the real one unverifiable, reading
///   as tampering.
/// - **`reissue-bootstrap-token` is an alias** (decision 8). Optional address,
///   falling back to `FATHOM_OPERATOR_NOTICE_ADDRESS`; prints a deprecation line.
async fn recover_operator(address: &str, called_as_reissue: bool) -> ExitCode {
    // Configuration BEFORE logging, as the server does: a bad configuration fails
    // on stderr.
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fathom-server: {e}");
            return ExitCode::from(2);
        }
    };
    if config.single_operator {
        eprintln!("fathom-server: {RETIRED_SINGLE_OPERATOR}");
        return ExitCode::from(2);
    }

    // **The log goes to stderr here, and only here.** Elsewhere the subscriber
    // writes to stdout, which a container runtime collects. This subcommand prints
    // ONE secret to stdout, the setup code, and a deployment shipping logs off the
    // box (`audit.rs`) must not ship it. `recover-operator a@b > code` stays a
    // working sentence.
    tracing_subscriber::fmt()
        .with_max_level(config.log_level.to_tracing())
        .with_ansi(false)
        .with_target(true)
        .with_writer(std::io::stderr)
        .init();

    if called_as_reissue {
        tracing::warn!(
            "`reissue-bootstrap-token` is deprecated and is now an alias for \
             `recover-operator <address>` (ADR-0055 decision 8). It no longer refuses once an \
             operator key is enrolled, it takes an address, and it prints the code to stdout \
             instead of writing a file. Use the new name."
        );
    }

    tracing::info!(
        database = %config.database_for_logging(),
        "recovering an operator from the host. This is a loud act: it appends a sealed \
         `operator_recovered_from_host` entry and banners every operator session for seven days"
    );

    let pool = match db::pool(&config) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(error = %e, "could not build the connection pool");
            return ExitCode::from(3);
        }
    };

    let client = match pool.get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(kind = %summarise(&e), "could not reach the database");
            return ExitCode::from(5);
        }
    };

    // The same gate the server refuses to start without: this command writes rows
    // and appends to the site chain through the runtime role, and a superuser
    // connection would make every isolation policy inert.
    if let Err(e) = rls::assert_rls_binds(&client).await {
        tracing::error!(error = %e, "refusing");
        return ExitCode::from(8);
    }

    // `false`: load the keys, never create them (see this function's doc).
    let ring = match keys::KeyRing::load(&config.master_key, &config.chain_key, false) {
        Ok(r) => Arc::new(r),
        Err(e) => {
            tracing::error!(
                error = %e,
                master_key = %config.master_key.describe(),
                chain_key = %config.chain_key.describe(),
                "refusing: the key material could not be loaded. This command seals a site-chain \
                 entry like every other operator act, so it needs the same keys the server runs \
                 with -- and it will not invent one"
            );
            return ExitCode::from(10);
        }
    };

    // ADR-0043 §4's check: a wrong key must report which key this database was
    // encrypted under, not surface as an AEAD failure that reads like corruption.
    if let Err(e) = keys::register_master_key(&client, &ring).await {
        tracing::error!(error = %e, "refusing");
        return ExitCode::from(11);
    }
    if let Err(e) = keys::register_chain_master_key(&client, &ring).await {
        tracing::error!(error = %e, "refusing");
        return ExitCode::from(11);
    }

    let deployment = match fathom_server::chains::deployment_id(&**client).await {
        Ok(id) => id,
        Err(e) => {
            tracing::error!(
                error = %e,
                "this deployment has no identity, so it has never started and has no operator \
                 to recover. Start the server once"
            );
            return ExitCode::from(12);
        }
    };
    drop(client);

    let operators =
        fathom_server::operators::OperatorStore::new(pool.clone(), Arc::clone(&ring), deployment);

    let recovered = match operators.recover_operator(address).await {
        Ok(r) => r,
        Err(fathom_server::operators::OperatorError::NotFound(_)) => {
            // **Nothing was written.** Decision 8's line: recovery restores a seat somebody
            // already held and never creates one.
            tracing::error!(
                "no operator is bound to that address, so nothing was recovered and nothing \
                 was minted -- not an account, not an operator, not a code. Check the address \
                 against `GET /admin/operators`, or bootstrap a deployment that has none. An \
                 operator created by a build before ADR-0055 is bound on the first start of \
                 this build; start the server once, then run this again"
            );
            return ExitCode::from(9);
        }
        Err(e) => {
            tracing::error!(error = %e, "no code was issued");
            return ExitCode::from(9);
        }
    };

    // stdout, and only here. `println!`, not `tracing`, so a deployment shipping
    // logs off the box (`audit.rs`) does not ship the one bearer secret this command
    // exists to hand to a human.
    let mut code = String::with_capacity(69);
    code.push_str(fathom_server::operators::BOOTSTRAP_TOKEN_PREFIX);
    for byte in &recovered.invitation.token {
        code.push_str(&format!("{byte:02x}"));
    }
    println!("{code}");

    tracing::warn!(
        operator_id = %recovered.operator_id,
        expires_at_unix = recovered.invitation.expires_at_unix,
        site_chain_seq = recovered.issued_seq,
        expired_tokens = recovered.expired.len(),
        "a one-shot setup code was printed to stdout and is NOT in this log. It is good for ten \
         minutes. Any previously issued and unredeemed setup or operator token for this \
         operator is now dead. Every operator session banners this recovery for seven days"
    );
    ExitCode::SUCCESS
}

// ---- ADR-0055 stream (c): `fathom-server console-placement --reset` ----

/// **The way back in when a placement locked everyone out of the console**
/// (ADR-0055 decision 11's last sentence), for when the window WAS confirmed and
/// the host later died.
///
/// Run on the host, where the key volume is mounted. It clears every live
/// placement, writes a sealed `console_placement_reverted` entry for each
/// (`revert_reason = 'host_reset'`), and leaves the console answering wherever
/// `FATHOM_ADMIN_HOSTS`/`FATHOM_ADMIN_SOURCES` say, or everywhere. A RUNNING
/// server follows within `placement::SNAPSHOT_TTL`, since it holds its own
/// snapshot. It is loud on purpose: ADR-0043 §2 puts the host inside tier 3, so
/// what protects this is custody of the host plus the record (decision 8's
/// argument for `recover-operator`).
///
/// It mints nothing and grants nobody anything.
async fn reset_console_placement() -> ExitCode {
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fathom-server: {e}");
            return ExitCode::from(2);
        }
    };
    tracing_subscriber::fmt()
        .with_max_level(config.log_level.to_tracing())
        .with_ansi(false)
        .with_target(true)
        .init();

    let pool = match db::pool(&config) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(error = %e, "could not build the connection pool");
            return ExitCode::from(3);
        }
    };
    let client = match pool.get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(kind = %summarise(&e), "could not reach the database");
            return ExitCode::from(5);
        }
    };
    // The same gate the server refuses to start without: a superuser connection
    // would make every isolation policy inert under these writes.
    if let Err(e) = rls::assert_rls_binds(&client).await {
        tracing::error!(error = %e, "refusing");
        return ExitCode::from(8);
    }
    // `false`: load the keys, never create them; a chain key invented here would
    // make every entry sealed under the real one unverifiable.
    let ring = match keys::KeyRing::load(&config.master_key, &config.chain_key, false) {
        Ok(r) => Arc::new(r),
        Err(e) => {
            tracing::error!(
                error = %e,
                "refusing: the key material could not be loaded. This command seals a site-chain \
                 entry like every other operator act"
            );
            return ExitCode::from(10);
        }
    };
    if let Err(e) = keys::register_master_key(&client, &ring).await {
        tracing::error!(error = %e, "refusing");
        return ExitCode::from(11);
    }
    if let Err(e) = keys::register_chain_master_key(&client, &ring).await {
        tracing::error!(error = %e, "refusing");
        return ExitCode::from(11);
    }
    let deployment = match fathom_server::chains::deployment_id(&**client).await {
        Ok(id) => id,
        Err(e) => {
            tracing::error!(
                error = %e,
                "this deployment has no identity, so it has never started and has no console \
                 placement to clear. Start the server once"
            );
            return ExitCode::from(12);
        }
    };
    drop(client);

    let placement =
        fathom_server::placement::PlacementStore::new(pool.clone(), Arc::clone(&ring), deployment);
    match placement.reset_from_host().await {
        Ok(0) => {
            tracing::warn!(
                "no console placement was in force; nothing to clear. The console answers \
                 wherever FATHOM_ADMIN_HOSTS / FATHOM_ADMIN_SOURCES say, or everywhere if they \
                 are unset"
            );
            ExitCode::SUCCESS
        }
        Ok(cleared) => {
            // States what is true: the serving process re-reads on `placement::SNAPSHOT_TTL`.
            tracing::warn!(
                cleared,
                takes_effect_within_seconds = fathom_server::placement::SNAPSHOT_TTL.as_secs(),
                "the console placement was cleared FROM THE HOST and the act is on the site \
                 chain. A running server picks this up within the seconds named above, \
                 without a restart; after that the console answers wherever \
                 FATHOM_ADMIN_HOSTS / FATHOM_ADMIN_SOURCES say, or everywhere if they are \
                 unset. Set it again from the console as soon as there is somewhere to set \
                 it to"
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!(error = ?e, "the console placement was NOT cleared");
            ExitCode::from(9)
        }
    }
}

/// One word for a pool error, so nothing the driver formatted reaches a log line.
fn summarise(_e: &deadpool_postgres::PoolError) -> &'static str {
    "unreachable"
}

/// SIGTERM or Ctrl-C. **SIGTERM matters**: it is what a container runtime sends
/// to stop a service (`43` §5.4), and a process that ignores it is killed
/// mid-request.
async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => tracing::info!("interrupt received, shutting down"),
        () = terminate => tracing::info!("SIGTERM received, shutting down"),
    }
}
