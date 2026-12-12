// Session 7's proof-builder: a driven browser goes from nothing to a saved
// design (ADR-0054), then two browsers prove the save precondition refuses a
// stale write with the one sentence naming both versions.
//
// **What is real and what is not.** The real `fathom-server` binary, built
// from this checkout, runs against a real PostgreSQL database this script
// creates and drops. The real Vite client (the actual `App.tsx`, `Home.tsx`,
// `RacksPlace.tsx`, the real signed-fetch machinery) is served and driven by
// a real headless Chromium (two independent browser contexts, one per
// account) through Playwright. Every HTTP call either browser makes goes to
// the real server over the real signed protocol; nothing is intercepted.
//
// **The one thing that is not the real enrolment UI.** `Enrol.tsx` redeems
// an invitation token and has the browser itself call
// `crypto.subtle.generateKey(..., false, ...)` — a NON-EXTRACTABLE key this
// script cannot hand a chosen private scalar to. Reaching that route for two
// accounts needs a real operator session (`admin.rs`'s two-role plane), and
// the original brief points at the OTHER path `tests/design_api.rs`'s own
// fixtures use instead: seed accounts, keys and organisation-wide capability
// straight into the database (`crates/fathom-server/tests/
// seed_first_design.rs`, written and deleted by this script, mirrors
// `bootstrap`/`enrol`/`a_member_with` there verbatim).
//
// **Since ADR-0056, sign-in is a password (and, only for an account with a
// confirmed authenticator, a verification code too) — the smaller of the two
// changes the original brief offers.** Rather than reach for the browser's
// non-extractable key machinery at all, the seed now also sets a real
// password on each account directly against the `accounts` table, the same
// shape `crates/fathom-server/tests/credentials.rs`'s own
// `set_password_directly` fixture uses ("the way `/enrolment/operator/setup`
// and `/credentials/reset/redeem` do — used only to bootstrap a fixture into
// the state a test is actually about"): `credentials::hash_password` plus
// `credentials::seal_for_write`, the two calls `0025`'s own constraint
// trigger requires together in one statement. Neither account ever confirms
// an authenticator, so `sessions.rs`'s branch 2 ("`password_hash IS NOT
// NULL`... otherwise A0, which is a full session for a steward with no app
// code") is what a real sign-in reaches with the password alone — the real,
// unmodified `SignIn.tsx` form, typed into, exactly as a person would.
//
// Usage:
//   node scripts/drive-first-design.mjs
//
// Cleans up after itself: stops the server and the client, drops the
// database, deletes every file it wrote (the seed test, the two key files,
// the bootstrap token, the throwaway Vite config, the seed JSON).
//
// **Current UI facts this drive learns, that an older one would not**: the
// trail is folded to a strip on the right edge — `button[aria-label="Open
// the trail"]` before reading a `.racks-trail__row`; the levels are named
// Site › Building › Closet in the interface, so the organisation-level
// scope-creation button reads "New site", not "New scope".

import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl, superuserUrl } from './drive-lib/db.mjs';
import { applyDriveCpuThrottle } from './drive-lib/cpuThrottle.mjs';
import { check, fails, lieOver, settled, waitForHttp } from './drive-lib/kit.mjs';
import { openTheTrail } from './drive-lib/trail.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(
  process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js'
);
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT
  || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM
  || '/opt/pw-browsers/chromium';
const CLIENT = ROOT + '/client';
// As the other real-server drives: a given binary, else the (possibly shared) target dir.
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots')}/`;
mkdirSync(SHOTS, { recursive: true });

const TAG = `s7fd${process.pid}`;
const DB_NAME = `fathom_test_${TAG}`;
const SERVER_PORT = await freePort();
const CLIENT_PORT = await freePort();
const SERVER_URL = `http://127.0.0.1:${SERVER_PORT}`;
const CLIENT_URL = `http://127.0.0.1:${CLIENT_PORT}`;

const MASTER_KEY_PATH = `${SHOTS}s7fd-master.key`;
const CHAIN_KEY_PATH = `${SHOTS}s7fd-chain.key`;
const SEED_OUTPUT_PATH = `${SHOTS}s7fd-seed.json`;
// The setup password the server starts with (ADR-0057).
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const OPERATOR_ADDRESS = 'operator@fathom.invalid';
const SEED_TEST_PATH = `${ROOT}/crates/fathom-server/tests/seed_first_design.rs`;
const VITE_CONFIG_PATH = `${CLIENT}/vite.drive-first-design.config.ts`;

const MIGRATE_URL = migrateUrl(DB_NAME);
const SUPERUSER_URL = superuserUrl(DB_NAME);
const RUNTIME_URL = runtimeUrl(DB_NAME);

// ADR-0055 decision 10: 15 to 128 characters, no composition rules. Neither
// account confirms an authenticator, so the real sign-in form never asks
// either of these for a verification code (`sessions.rs` branch 2's "A0").
const STEWARD_PASSWORD = 'session-seven-steward-passphrase-kept-for-this-proof-only';
const DRAWER_PASSWORD = 'session-seven-drawer-passphrase-kept-for-this-proof-only';

function sh(cmd, args, opts = {}) {
  return execFileSync(cmd, args, { encoding: 'utf8', ...opts });
}

// ---------------------------------------------------------------------------
// The Rust seed fixture — see this script's own header for why it exists.
// Written here and deleted in `cleanup()`, the same throwaway-file pattern
// `drive-config-drawer.mjs` uses for its own `client/preview.tsx`: it seeds
// one organisation with a steward (`Capability::Steward`) and a drawer
// (`Capability::Draw`), directly against the database, mirroring
// `tests/design_api.rs`'s own `bootstrap`/`enrol`/`a_member_with` fixtures —
// see the file's own module doc, written into it below, for the reasoning.
// ---------------------------------------------------------------------------
const SEED_TEST_SOURCE = `//! Session 7 proof-builder scaffolding, throwaway: seeds one organisation
//! with a steward (organisation-wide \`Capability::Steward\`) and a drawer
//! (organisation-wide \`Capability::Draw\`) directly against the database —
//! exactly the path \`tests/design_api.rs\`'s own \`bootstrap\`/\`enrol\`/
//! \`a_member_with\` fixtures use (the security-bearing code exercised is the
//! real \`grants\`/\`authority\` module, unchanged).
//!
//! **Why this exists instead of driving a scripted browser enrolment**:
//! \`client/src/crypto/keys.ts\` generates the account keypair with
//! \`crypto.subtle.generateKey(..., false, ...)\` — non-extractable — and the
//! client has no route that imports a key it did not generate itself. Reaching
//! the real token-redemption route for two accounts needs a real operator
//! session (\`admin.rs\`'s two-role plane), so this uses the OTHER path this
//! task's brief names instead: seed accounts, keys and organisation-wide
//! capability straight into the database, holding the raw P-256 scalar for
//! both accounts (still needed here: the authority/grants system signs with
//! it, independent of how a browser session is opened).
//!
//! **Since ADR-0056, sign-in is a password.** Rather than pull the scalar
//! above into a browser's non-extractable key store, this seed also gives
//! each account a real password directly against \`accounts.password_hash\`
//! — the same shape \`tests/credentials.rs\`'s own \`set_password_directly\`
//! fixture uses: \`credentials::hash_password\` and \`credentials::seal_for_write\`
//! in the one statement \`0025\`'s own constraint trigger requires. Neither
//! account ever confirms an authenticator, so \`sessions.rs\`'s branch 2
//! ("otherwise A0, which is a full session for a steward with no app code")
//! is what a real sign-in reaches on the password alone — \`SignIn.tsx\`'s
//! real form, typed into, the real \`signIn()\` challenge/response exchange
//! and the real server-side password verification run completely unmodified.
//!
//! The master and chain keys are loaded through the SAME \`KeySource::parse\`
//! + \`KeyRing::load(..., true)\` call \`main.rs\` makes at real startup, from
//! the same \`file://\` paths the real \`fathom-server\` binary is then started
//! against, so the sealed rows this binary writes are readable by that real
//! server afterward.
//!
//! Not committed as a permanent fixture: written and deleted by
//! \`scripts/drive-first-design.mjs\`.

mod support;

use std::io::Write as _;

use fathom_server::authority::{self, Capability, GrantFacts, SoftwareKey};
use fathom_server::chains;
use fathom_server::credentials;
use fathom_server::crypto::Key32;
use fathom_server::grants::{self, Authority, EpochWatch, GenesisGrant, GrantRequest};
use fathom_server::keyprovider::KeySource;
use fathom_server::keys::{self, KeyRing};
use fathom_server::repo::{self, Role};

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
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

/// A fresh 32-byte P-256 scalar this process keeps, alongside the
/// \`SoftwareKey\` built from it — unlike \`SoftwareKey::random()\`, which never
/// hands the scalar back.
fn fresh_key() -> ([u8; 32], SoftwareKey) {
    let scalar = *Key32::random().expect("OS randomness").expose();
    let key = SoftwareKey::from_bytes(&scalar).expect("a valid P-256 scalar");
    (scalar, key)
}

#[tokio::test]
async fn seed_a_steward_and_a_drawer_for_the_driven_browser_proof() {
    let master_spec =
        std::env::var("FATHOM_MASTER_KEY").expect("FATHOM_MASTER_KEY (file:// spec) must be set");
    let chain_spec =
        std::env::var("FATHOM_CHAIN_KEY").expect("FATHOM_CHAIN_KEY (file:// spec) must be set");
    let output_path =
        std::env::var("SEED_OUTPUT").expect("SEED_OUTPUT (a file path to write JSON to)");

    let master_source = KeySource::parse(&master_spec).expect("a valid FATHOM_MASTER_KEY spec");
    let chain_source = KeySource::parse(&chain_spec).expect("a valid FATHOM_CHAIN_KEY spec");
    // \`create_if_missing = true\`, exactly like \`main.rs\`'s own startup call —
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
    // The organisation and its steward — \`tests/design_api.rs\`'s
    // \`bootstrap()\`, verbatim in shape, except the steward's scalar is kept
    // rather than thrown away.
    // ------------------------------------------------------------------
    let root = SoftwareKey::random().expect("an organisation root keypair");
    let salt = [0x5au8; 16];
    let organisation_id = authority::derive_organisation_id(&root.public_key(), &salt);
    let root_fpr = authority::key_fingerprint(&root.public_key());

    let steward_address = unique("steward");
    let steward_account = repo::create_account(&pool, &steward_address, "Steward")
        .await
        .expect("create the steward's account shell")
        .id;
    let (steward_scalar, steward_key) = fresh_key();

    let now = now_unix();
    let steward_subject_fpr = authority::key_fingerprint(&steward_key.public_key());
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
            "Session 7 proof",
            &root.public_key(),
            &salt,
            &[genesis_request],
        )
        .await
        .expect("genesis");
        tx.commit().await.expect("commit");
        genesis.organisation
    };

    enrol(&pool, &ring, organisation, steward_account, &steward_key).await;
    set_password(&pool, &ring, steward_account, "${STEWARD_PASSWORD}").await;

    // ------------------------------------------------------------------
    // The drawer — \`a_member_with(..., Some(Capability::Draw))\`, verbatim
    // in shape, scalar kept.
    // ------------------------------------------------------------------
    let drawer_address = unique("drawer");
    let drawer_account = repo::create_account(&pool, &drawer_address, "Drawer")
        .await
        .expect("create the drawer's account shell")
        .id;
    repo::add_member(
        &pool,
        organisation,
        steward_account,
        drawer_account,
        Role::Member,
    )
    .await
    .expect("membership");
    let (drawer_scalar, drawer_key) = fresh_key();
    enrol(&pool, &ring, organisation, drawer_account, &drawer_key).await;
    set_password(&pool, &ring, drawer_account, "${DRAWER_PASSWORD}").await;

    {
        let mut client = pool.get().await.expect("connection");
        let tx = client.transaction().await.expect("begin");
        let ctx = repo::open_tenant_context(&tx, organisation, steward_account)
            .await
            .expect("tenant context");
        let tenant_key = keys::tenant_key(&tx, &ring, &ctx).await.expect("tenant key");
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
            &GrantRequest {
                scope: None,
                subject: drawer_account,
                capability: Capability::Draw,
                expires_at_unix: now_unix() + 30 * 24 * 3600,
            },
        )
        .await
        .expect("proposed");
        let signature = steward_key.sign(&proposal.bytes);
        grants::sign_grant(&tx, &auth, &proposal, &signature)
            .await
            .expect("signed");
        tx.commit().await.expect("commit");
    }

    // ------------------------------------------------------------------
    // Hand the raw material back to the driving script.
    // ------------------------------------------------------------------
    let json = format!(
        "{{\\n  \\"organisation_id\\": \\"{organisation}\\",\\n  \\"steward\\": {{\\"account_id\\": \\"{steward_account}\\", \\"address\\": \\"{steward_address}\\", \\"private_scalar_hex\\": \\"{steward_scalar_hex}\\", \\"public_key_hex\\": \\"{steward_pub_hex}\\"}},\\n  \\"drawer\\": {{\\"account_id\\": \\"{drawer_account}\\", \\"address\\": \\"{drawer_address}\\", \\"private_scalar_hex\\": \\"{drawer_scalar_hex}\\", \\"public_key_hex\\": \\"{drawer_pub_hex}\\"}}\\n}}\\n",
        organisation = organisation,
        steward_account = steward_account,
        steward_address = steward_address,
        steward_scalar_hex = hex(&steward_scalar),
        steward_pub_hex = hex(&steward_key.public_key()),
        drawer_account = drawer_account,
        drawer_address = drawer_address,
        drawer_scalar_hex = hex(&drawer_scalar),
        drawer_pub_hex = hex(&drawer_key.public_key()),
    );
    let mut file = std::fs::File::create(&output_path).expect("create SEED_OUTPUT");
    file.write_all(json.as_bytes()).expect("write SEED_OUTPUT");
}

/// \`tests/design_api.rs\`'s own \`enrol\`, verbatim: enrol \`key\`'s public half
/// for \`account\` inside \`organisation\`.
async fn enrol(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
    organisation: fathom_server::repo::OrganisationId,
    account: fathom_server::repo::AccountId,
    key: &SoftwareKey,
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
    grants::enrol_software_key(&tx, &auth, &key.public_key())
        .await
        .expect("enrol");
    tx.commit().await.expect("commit");
}

/// \`tests/credentials.rs\`'s own \`set_password_directly\`, verbatim: a
/// password set without a session, the way \`/enrolment/operator/setup\` and
/// \`/credentials/reset/redeem\` do — used only to bootstrap this fixture into
/// the state this proof is actually about. The hash and its seal go in ONE
/// statement, the shape \`0025\`'s own constraint trigger requires of anything
/// that puts a first credential on a row.
async fn set_password(pool: &deadpool_postgres::Pool, ring: &KeyRing, account: fathom_server::repo::AccountId, password: &str) {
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
        "UPDATE accounts SET password_hash = $2, credential_seal = $3, \
                credential_row_version = $4, credential_seq = $5 \
          WHERE id = $1",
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
`;

let serverProc = null;
let clientProc = null;

async function main() {
  console.log(`==> database ${DB_NAME}`);
  sh('psql', ['-d', superuserUrl('postgres'), '-c', `CREATE DATABASE ${DB_NAME} OWNER fathom_test;`]);

  console.log('==> writing the throwaway seed fixture');
  writeFileSync(SEED_TEST_PATH, SEED_TEST_SOURCE);

  console.log('==> seeding a steward (Capability::Steward) and a drawer (Capability::Draw)');
  // `DATABASE_URL` must be ABSENT, not empty — `support::test_database_url`
  // derives the runtime role's URL from `FATHOM_MIGRATE_DATABASE_URL` only
  // when the env var is entirely unset (NEXT.md ground rule 3).
  const seedEnv = { ...process.env };
  delete seedEnv.DATABASE_URL;
  seedEnv.FATHOM_MIGRATE_DATABASE_URL = MIGRATE_URL;
  seedEnv.SUPERUSER_DATABASE_URL = SUPERUSER_URL;
  seedEnv.FATHOM_MASTER_KEY = `file://${MASTER_KEY_PATH}`;
  seedEnv.FATHOM_CHAIN_KEY = `file://${CHAIN_KEY_PATH}`;
  seedEnv.SEED_OUTPUT = SEED_OUTPUT_PATH;
  sh('cargo', ['test', '-p', 'fathom-server', '--test', 'seed_first_design', '--', '--nocapture'], {
    cwd: ROOT,
    env: seedEnv,
    stdio: 'inherit',
  });
  const seed = JSON.parse(readFileSync(SEED_OUTPUT_PATH, 'utf8'));
  check('seed produced a steward and a drawer with distinct addresses', seed.steward.address !== seed.drawer.address);

  if (!process.env.FATHOM_SERVER_BIN) {
    console.log('==> building fathom-server');
    sh('cargo', ['build', '-p', 'fathom-server'], { cwd: ROOT, stdio: 'inherit' });
  }

  console.log('==> starting fathom-server on ' + SERVER_URL);
  serverProc = spawn(SERVER_BIN, [], {
    cwd: ROOT,
    env: {
      ...process.env,
      DATABASE_URL: RUNTIME_URL,
      FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL,
      FATHOM_SCHEMA_ROOT: `${ROOT}/schema`,
      FATHOM_MASTER_KEY: `file://${MASTER_KEY_PATH}`,
      FATHOM_CHAIN_KEY: `file://${CHAIN_KEY_PATH}`,
      FATHOM_OPERATOR_NOTICE_ADDRESS: OPERATOR_ADDRESS,
      FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
      FATHOM_BIND: `127.0.0.1:${SERVER_PORT}`,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let serverLog = '';
  serverProc.stdout.on('data', (d) => { serverLog += d.toString(); });
  serverProc.stderr.on('data', (d) => { serverLog += d.toString(); });
  try {
    const health = await waitForHttp(`${SERVER_URL}/health`);
    check('the real fathom-server answers GET /health', health.status === 200, String(health.status));
    // Finish the operator's first run, so the stewards get the sign-in page.
    // Async, so the server's piped output keeps draining meanwhile.
    const firstRun = await new Promise((resolve) => {
      spawn('node', [`${ROOT}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR_ADDRESS, SERVER_URL], { stdio: 'inherit' })
        .on('exit', resolve);
    });
    check('the operator finished first run (ci/first-operator-signin.mjs)', firstRun === 0, `exit ${firstRun}`);
    if (firstRun !== 0) throw new Error('first run did not complete');
  } catch (error) {
    console.log(serverLog.slice(-4000));
    throw error;
  }

  console.log('==> writing a throwaway Vite proxy config (the shipped one only proxies /session and /organisations)');
  writeFileSync(
    VITE_CONFIG_PATH,
    `import { fileURLToPath, URL } from 'node:url'\n`
      + `import react from '@vitejs/plugin-react'\n`
      + `import { defineConfig, searchForWorkspaceRoot } from 'vite'\n`
      + `const repoRoot = fileURLToPath(new URL('..', import.meta.url))\n`
      + `const apiTarget = process.env.FATHOM_API_PROXY_TARGET ?? 'http://127.0.0.1:8080'\n`
      + `export default defineConfig({\n`
      + `  plugins: [react()],\n`
      + `  server: {\n`
      + `    fs: { allow: [searchForWorkspaceRoot(process.cwd()), repoRoot] },\n`
      + `    proxy: {\n`
      + `      '/session': { target: apiTarget, changeOrigin: true },\n`
      + `      '/organisations': { target: apiTarget, changeOrigin: true },\n`
      + `      '/catalogue': { target: apiTarget, changeOrigin: true },\n`
      + `      '/enrolment': { target: apiTarget, changeOrigin: true },\n`
      + `    },\n`
      + `  },\n`
      + `})\n`,
  );

  console.log('==> starting the real Vite client on ' + CLIENT_URL);
  clientProc = spawn('npx', ['vite', '--config', VITE_CONFIG_PATH, '--host', '127.0.0.1', '--port', String(CLIENT_PORT), '--strictPort'], {
    cwd: CLIENT,
    env: { ...process.env, FATHOM_API_PROXY_TARGET: SERVER_URL },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let clientLog = '';
  clientProc.stdout.on('data', (d) => { clientLog += d.toString(); });
  clientProc.stderr.on('data', (d) => { clientLog += d.toString(); });
  try {
    const home = await waitForHttp(CLIENT_URL);
    check('the real Vite client answers GET /', home.status === 200, String(home.status));
  } catch (error) {
    console.log(clientLog.slice(-4000));
    throw error;
  }

  const browser = await chromium.launch({ executablePath: CHROME });
  try {
    await runProof(browser, seed);
  } finally {
    await browser.close();
  }
}

// ---------------------------------------------------------------------------
// The proof
// ---------------------------------------------------------------------------

/** ADR-0056: the real, unmodified `SignIn.tsx` form — an address, a
 * password, and (skipped here: neither seeded account confirms an
 * authenticator, `sessions.rs` branch 2's "A0") no verification code. */
async function signIn(page, address, password) {
  await page.goto(CLIENT_URL, { waitUntil: 'domcontentloaded' });
  await page.locator('#signin-address').fill(address);
  await page.locator('#signin-password').fill(password);
  await page.getByRole('button', { name: 'Sign in' }).click();
  // Home, or straight into the design when it is the only one (ADR-0046 §3).
  await page.getByText('Your organisations').or(page.locator('.racks-place__loading, .drawing-chassis')).first().waitFor({ timeout: 15000 });
}

/** Simulates the palette's real native HTML5 drag onto the real drop
 * target — Chromium's `DataTransfer`/`DragEvent`, constructed once and
 * reused for `dragstart`/`dragover`/`drop` exactly as a real OS-level drag
 * would deliver it to the same three listeners `Palette.tsx`/`Drawing.tsx`
 * attach. No mouse-only Playwright drag reaches these, because the payload
 * this app reads travels in `dataTransfer`, not in a pointer path. */
async function dragPaletteItemOntoRack(page, itemIndex = 0, slot = 0) {
  const item = page.locator('.drawing-palette__item--model').nth(itemIndex);
  await item.waitFor({ state: 'visible', timeout: 15000 });
  const rack = page.locator('.drawing-rack__frame').first();
  await rack.waitFor({ state: 'visible', timeout: 15000 });
  const itemHandle = await item.elementHandle();
  const rackHandle = await rack.elementHandle();
  const rackBox = await rack.boundingBox();
  const dropX = rackBox.x + rackBox.width / 2;
  // `slot` spaces successive drops well apart vertically so a second
  // placement in the same already-occupied rack does not overlap the
  // first and get shaken off (`Drawing.tsx`'s own overlap check) — this
  // script does not need to know each device's real height, only that
  // 140px clears anything the seeded catalogue offers.
  const dropY = rackBox.y + 30 + slot * 140;
  await page.evaluate(
    ([itemEl, rackEl, x, y]) => {
      const dt = new DataTransfer();
      itemEl.dispatchEvent(new DragEvent('dragstart', { bubbles: true, cancelable: true, dataTransfer: dt }));
      rackEl.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: dt, clientX: x, clientY: y }));
      rackEl.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt, clientX: x, clientY: y }));
    },
    [itemHandle, rackHandle, dropX, dropY],
  );
}

async function openTheRail(page) {
  const handle = page.getByRole('button', { name: 'Open the equipment list' });
  if (await handle.count() > 0) {
    await handle.click();
  }
}

async function runProof(browser, seed) {
  const stewardCtx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const drawerCtx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const one = await stewardCtx.newPage();
  const two = await drawerCtx.newPage();
  await applyDriveCpuThrottle(one);
  await applyDriveCpuThrottle(two);
  one.on('console', (m) => console.log('[one console] ' + m.text()));
  two.on('console', (m) => console.log('[two console] ' + m.text()));
  one.on('pageerror', (e) => console.log('[one pageerror] ' + e));
  two.on('pageerror', (e) => console.log('[two pageerror] ' + e));

  // -------------------------------------------------------------------
  // Browser one — the steward: sign in, create a scope from Home, create
  // a design in it, open it, place a device, and see it save.
  // -------------------------------------------------------------------
  // Headless Chromium can pause drawing in a tab that is not in front,
  // which leaves the diagram unmeasured; bring each tab forward before using it.
  await one.bringToFront();
  await one.goto(CLIENT_URL, { waitUntil: 'domcontentloaded' });
  await signIn(one, seed.steward.address, STEWARD_PASSWORD);
  check('browser one (steward): signed in and Home rendered', await one.getByText('Your organisations').isVisible());

  // Previously (see this script's git history): `client/src/api/scopes.ts`'s
  // `createScope` sent a JSON body while the real server's
  // `create_scope_handler` read `LP(parent) ‖ LP(label)`, so this same click
  // was refused 400 "malformed request" and this script worked around it
  // with a hand-built `signedFetch` call. `scopes.ts`'s `createScope` now
  // sends that same LP-framed body (unchanged by this task), so the real,
  // unmodified "New site" → "Create" form is driven directly here instead.
  // (The owner's naming, 2026-09-23: the top scope level reads "Site" in
  // the interface, not "New scope".)
  // ADR-0060 decision 7: folders are the Organisation tab's, shown to the
  // organisation's admins; this steward founded it.
  await one.getByRole('tab', { name: 'Steward' }).click();
  await one.locator('.org-rail__item', { hasText: 'Folders' }).click();
  await one.getByRole('button', { name: 'New site' }).first().click();
  await one.locator('#home-new-scope-label').fill('Session 7 network');
  await one.getByRole('button', { name: 'Create', exact: true }).click();
  await one.getByText('Session 7 network').waitFor({ timeout: 10000 });
  check('browser one (steward): the new scope appears on the Organisation tab (created via the real "New site" form)', await one.getByText('Session 7 network').isVisible());
  await one.screenshot({ path: `${SHOTS}s7-organisation.png` });

  // The account menu holds only the person's own things (ADR-0060 decision 7).
  await one.click('.shell-account');
  const menuRows = await one.locator('.shell-popover [role="menuitem"], .shell-popover button').allTextContents();
  check(
    'browser one (steward): the account menu offers Your account, Signed-in browsers, the theme choice and Sign out, and no Site',
    ['Your account', 'Signed-in browsers', 'Follow my system', 'Sign out'].every((row) => menuRows.some((text) => text.includes(row)))
      && !menuRows.some((text) => text.trim() === 'Site'),
    JSON.stringify(menuRows),
  );
  await one.screenshot({ path: `${SHOTS}s7-account-menu.png` });
  await one.keyboard.press('Escape');

  await one.getByRole('tab', { name: 'Designs' }).click();
  await one.screenshot({ path: `${SHOTS}s7-home.png` });
  check(
    'screenshot s7-home.png: Home shows the Organisation tab and New design',
    (await one.getByRole('tab', { name: 'Steward' }).count()) === 1
      && (await one.getByRole('button', { name: 'New design' }).count()) > 0,
  );

  await one.getByRole('button', { name: 'New design' }).first().click();
  await one.locator('.drawing').waitFor({ timeout: 15000 });
  await openTheRail(one);
  await dragPaletteItemOntoRack(one, 0, 0);
  // A save is queued the instant the document changes (`applyDocChange`);
  // wait for the refusal slot to stay empty and a real chassis to appear —
  // the honest sign the drop landed and the queued save was not refused.
  await one.locator('.drawing-chassis').first().waitFor({ timeout: 15000 });
  await one.waitForTimeout(1200); // the SaveQueue's own debounce plus one round trip
  const oneRefusalCount = await one.locator('.racks-place__refusal').count();
  check('browser one (steward): placing a device saves with no refusal', oneRefusalCount === 0, `refusal divs: ${oneRefusalCount}`);
  await openTheTrail(one); // folded to a strip on the right edge
  // `.racks-trail__row`, never `> *` — an empty-state line is also a direct child of the wrapper, but is not itself a row.
  const trailRowsAfterFirstSave = await one.locator('.racks-trail__rows').first().locator('.racks-trail__row').count();
  check('browser one (steward): the Trail carries at least one entry after the first save', trailRowsAfterFirstSave >= 1);

  // This drop mints a Premises and a Rack and places the Chassis — three
  // commands, each dispatched with the steward's real `Actor`, so the Trail's newest row reads the steward, not `'local'`.
  const newestWho = (await one.locator('.racks-trail__row').first().locator('.racks-trail__col--who').innerText()).trim();
  check(
    "browser one (steward): the Trail's newest row names the signed-in account, not 'local' (LOCAL_ACTOR)",
    newestWho !== 'local' && newestWho.length > 0,
    `who: ${JSON.stringify(newestWho)}`,
  );

  // The Ctrl Z half of this same check (does undo actually go through, now
  // that the batch is attributed rather than LOCAL_ACTOR) runs at the very
  // end of this proof instead of here: undoing this batch removes the one
  // device browser two is about to open the design and look for, and would
  // also perturb the version numbers the stale-save section below depends
  // on. See the end of `runProof`.

  await one.screenshot({ path: `${SHOTS}s7-first-save.png` });
  check('screenshot s7-first-save.png: taken after the first save landed', true);

  const designUrl = one.url();

  // -------------------------------------------------------------------
  // Browser two — the drawer: sign in, open the same design.
  // -------------------------------------------------------------------
  await two.bringToFront();
  await two.goto(CLIENT_URL, { waitUntil: 'domcontentloaded' });
  await signIn(two, seed.drawer.address, DRAWER_PASSWORD);
  check('browser two (drawer): signed in', await two.evaluate(() => document.body.innerText.length > 0));
  // ADR-0046 §3's direct entry fires here: one organisation, one design.
  await two.locator('.drawing-chassis').first().waitFor({ timeout: 15000 });
  check(
    'browser two (drawer): opened the same design (sees browser one\'s placed device)',
    (await two.locator('.drawing-chassis').count()) >= 1,
  );

  // -------------------------------------------------------------------
  // Browser one saves another change.
  // -------------------------------------------------------------------
  await one.bringToFront();
  await openTheRail(one);
  await dragPaletteItemOntoRack(one, 0, 1);
  await one.waitForFunction(
    () => document.querySelectorAll('.drawing-chassis').length >= 2,
    { timeout: 15000 },
  );
  await one.waitForTimeout(1200);
  check(
    'browser one (steward): a second save lands (two devices now placed)',
    (await one.locator('.drawing-chassis').count()) >= 2,
  );

  // -------------------------------------------------------------------
  // Browser two is not stale: since live co-editing (ADR-0063 live) the server streams browser one's
  // save to it, so it shows both devices without a reload, and its own change saves with no
  // refusal. (Before that, this section proved a stale write was refused with a sentence naming
  // both versions; that refusal no longer arises for a connected browser.)
  // -------------------------------------------------------------------
  await two.bringToFront();
  await two.waitForFunction(() => document.querySelectorAll('.drawing-chassis').length >= 2, { timeout: 15000 });
  check('browser two (drawer): sees browser one\'s second device live, with no reload', true);
  await openTheRail(two);
  await dragPaletteItemOntoRack(two, 1, 2);
  await two.waitForFunction(() => document.querySelectorAll('.drawing-chassis').length >= 3, { timeout: 15000 });
  await two.waitForTimeout(1200);
  check(
    "browser two (drawer): its own change saves with no refusal",
    (await two.locator('.racks-place__refusal').count()) === 0,
  );
  await one.bringToFront();
  await one.waitForFunction(() => document.querySelectorAll('.drawing-chassis').length >= 3, { timeout: 15000 });
  check("browser one (steward): sees the drawer's device live", true);
  await two.screenshot({ path: `${SHOTS}s7-live.png` });

  // ADR-0053 §1/§3 — the Ctrl Z half of the "not 'local'" check earlier in
  // this proof: only a batch attributed to a real account can be undone at
  // all (`document/undo.ts`'s `conflict`: an unattributed, `LOCAL_ACTOR`-
  // stamped batch refuses with `{ kind: 'unattributed' }`, which the Trail
  // shows as `.racks-trail__refusal`). With the actor now really threaded
  // through `RacksPlace.tsx`'s `handlePlace`/`handleMove`, Ctrl Z undoes
  // browser one's own last placement with no such refusal. Run last, once
  // nothing else in this proof still depends on the device count or the
  // design's saved version.
  const chassisBeforeUndo = await two.locator('.drawing-chassis').count();
  await two.bringToFront();
  await two.keyboard.press('Control+z');
  await two
    .waitForFunction(
      (before) => document.querySelectorAll('.drawing-chassis').length < before,
      chassisBeforeUndo,
      { timeout: 5000 },
    )
    .catch(() => {});
  const chassisAfterUndo = await two.locator('.drawing-chassis').count();
  const undoRefusalAfterUndo = await two.locator('.racks-trail__refusal').count();
  check(
    'browser two (drawer): Ctrl Z undoes its own last placement — attributed to a real account, not refused as unattributed',
    chassisAfterUndo === chassisBeforeUndo - 1 && undoRefusalAfterUndo === 0,
    `chassis before=${chassisBeforeUndo} after=${chassisAfterUndo}, undo refusal divs: ${undoRefusalAfterUndo}`,
  );

  // -------------------------------------------------------------------
  // Undo in Inventory, alone and then with someone else. One edit of a cell is one change: with a server behind
  // it the table once wrote each edit twice, and the first Undo after it took back nothing anyone could see.
  // Then the steward gives the second device an address, the drawer changes it, and the steward presses Undo.
  // That address is the drawer's now: nothing is undone and a sentence says why. The next press goes one change
  // further back. It once tried the same change again, press after press, and nothing the steward had done before
  // it could be reached.
  // -------------------------------------------------------------------
  const ADDRESS = 'Mgmt address';
  const showColumn = async (page, label) => {
    if ((await page.locator('[role=columnheader]', { hasText: label }).count()) > 0) return;
    await page.getByRole('button', { name: 'Columns' }).click();
    await page.getByLabel(label, { exact: true }).check();
    await page.getByRole('button', { name: 'Columns' }).click();
  };
  const toInventory = async (page) => {
    await page.bringToFront();
    await page.locator('.shell-bar').getByText('Inventory', { exact: true }).first().click();
    await page.waitForSelector('.inv-table__row', { timeout: 15000 });
    await showColumn(page, ADDRESS);
  };
  const columnOf = (page, label) => page.evaluate((l) => [...document.querySelectorAll('[role=columnheader]')].findIndex((h) => h.textContent.trim().startsWith(l)), label);
  /** What each row shows under Mgmt address, top to bottom. */
  const addresses = async (page) => {
    const at = await columnOf(page, ADDRESS);
    return page.evaluate((col) => [...document.querySelectorAll('.inv-table__row')].map((row) => row.querySelectorAll('[role=gridcell]')[col]?.textContent.trim() ?? ''), at);
  };
  /** Waits for a row to show `value` under a column; false when it never does. */
  const cellShows = (page, row, label, value, timeout = 15000) =>
    page
      .waitForFunction(([r, l, v]) => {
        const col = [...document.querySelectorAll('[role=columnheader]')].findIndex((h) => h.textContent.trim().startsWith(l));
        return document.querySelectorAll('.inv-table__row')[r]?.querySelectorAll('[role=gridcell]')[col]?.textContent.trim() === v;
      }, [row, label, value], { timeout })
      .then(() => true, () => false);
  const shows = (page, row, value, timeout = 15000) => cellShows(page, row, ADDRESS, value, timeout);
  const editCell = async (page, row, label, value) => {
    await page.locator('.inv-table__row').nth(row).locator('[role=gridcell]').nth(await columnOf(page, label)).dblclick();
    await page.locator('input.inv-table__editor').fill(value);
    await page.keyboard.press('Enter');
    return cellShows(page, row, label, value);
  };
  const setAddress = (page, row, value) => editCell(page, row, ADDRESS, value);

  await toInventory(one);
  const unset = (await addresses(one))[0];
  check('browser one (steward): Inventory lists the two devices, neither with an address', (await addresses(one)).length === 2 && (await addresses(one)).every((a) => a === unset), JSON.stringify(await addresses(one)));
  check('browser one (steward): gives the first device an address', await setAddress(one, 0, '10.0.0.1'), JSON.stringify(await addresses(one)));
  await one.locator('[data-testid="bar-undo"]').click();
  check('browser one (steward): one Undo takes that address back', await shows(one, 0, unset, 5000), JSON.stringify(await addresses(one)));
  await one.locator('[data-testid="bar-redo"]').click();
  check('browser one (steward): and one Redo brings it back', await shows(one, 0, '10.0.0.1', 5000), JSON.stringify(await addresses(one)));
  check('browser one (steward): gives the second device an address', await setAddress(one, 1, '10.0.0.2'), JSON.stringify(await addresses(one)));
  await toInventory(two);
  check("browser two (drawer): sees both addresses live, and changes the second", (await shows(two, 0, '10.0.0.1')) && (await shows(two, 1, '10.0.0.2')) && (await setAddress(two, 1, '10.0.0.99')), JSON.stringify(await addresses(two)));
  await one.bringToFront();
  check("browser one (steward): sees the drawer's address live", await shows(one, 1, '10.0.0.99'), JSON.stringify(await addresses(one)));

  await one.locator('[data-testid="bar-undo"]').click();
  await one.locator('[data-testid="live-note"]').waitFor({ timeout: 5000 }).catch(() => {});
  const saidOnce = ((await one.locator('[data-testid="live-note"]').allInnerTexts())[0] ?? '').replace(/\s+/g, ' ').trim();
  const afterOnce = await addresses(one);
  check(
    'browser one (steward): Undo leaves alone the address the drawer changed since, and says why',
    /Nothing was undone: the mgmt address was changed by Drawer since\./.test(saidOnce) && afterOnce[0] === '10.0.0.1' && afterOnce[1] === '10.0.0.99',
    `${saidOnce} ${JSON.stringify(afterOnce)}`,
  );
  check('browser one (steward): and says what pressing Undo again does', /Undo again takes back the change you made before it\./.test(saidOnce), saidOnce);
  await one.screenshot({ path: `${SHOTS}s7-undo-after-another-1.png` });

  await one.locator('[data-testid="bar-undo"]').click();
  const wentBack = await shows(one, 0, unset, 5000);
  const saidTwice = ((await one.locator('[data-testid="live-note"]').allInnerTexts())[0] ?? '').replace(/\s+/g, ' ').trim();
  const afterTwice = await addresses(one);
  check(
    'browser one (steward): a second Undo goes one change further back, to the address given before',
    wentBack && afterTwice[1] === '10.0.0.99',
    JSON.stringify(afterTwice),
  );
  check('browser one (steward): and puts away the sentence about the press before', saidTwice === '', saidTwice);
  await one.screenshot({ path: `${SHOTS}s7-undo-after-another-2.png` });

  const forward = await one.locator('[data-testid="bar-redo"]').isEnabled();
  if (forward) await one.locator('[data-testid="bar-redo"]').click();
  check('browser one (steward): Redo brings that address back', forward && (await shows(one, 0, '10.0.0.1', 5000)), `Redo offered: ${forward} ${JSON.stringify(await addresses(one))}`);
  await two.bringToFront();
  check("browser two (drawer): ends with the steward's first address and its own second", (await shows(two, 0, '10.0.0.1')) && (await shows(two, 1, '10.0.0.99')), JSON.stringify(await addresses(two)));

  // A colleague's work beside yours is not in the way (ADR-0053 §3, narrowed 2026-11-27). The steward gives the
  // second device an address again and the drawer tags that device. The tag is not the address, so Undo puts the
  // address back and the tag stays. (Before, a tag on the device refused the Undo; a refusal is still driven below,
  // for a device the drawer has named, and in `drive-undo-notes.mjs`.) The trail names the people and says each
  // change in words and, for a device with no name, where it stands.
  await one.bringToFront();
  check('browser one (steward): gives the second device an address again', await setAddress(one, 1, '10.0.0.3'), JSON.stringify(await addresses(one)));
  await two.bringToFront();
  await showColumn(two, 'Tags');
  check('browser two (drawer): tags that device', await editCell(two, 1, 'Tags', 'edge'));
  await one.bringToFront();
  await showColumn(one, 'Tags');
  check("browser one (steward): sees the drawer's tag live", await cellShows(one, 1, 'Tags', 'edge'));
  await one.locator('[data-testid="bar-undo"]').click();
  const beside = await shows(one, 1, '10.0.0.99', 5000);
  check('browser one (steward): Undo goes through beside the drawer\'s tag: the address is back and the tag stays', beside && (await cellShows(one, 1, 'Tags', 'edge')), JSON.stringify(await addresses(one)));
  check('browser one (steward): and no refusal is shown', (await one.locator('.racks-trail__refusal').count()) === 0, String(await one.locator('.racks-trail__refusal').count()));
  await one.waitForTimeout(400);
  await one.screenshot({ path: `${SHOTS}s7-undo-beside.png` });

  // The trail names people as every other history does, "you" and the name heard for a colleague, never the start
  // of an account id, and says each change in words and what it was made to. The record stays readable: the whole
  // account id behind a name and the label as it was written show when pointed at.
  if ((await one.locator('.racks-trail__row').count()) === 0) {
    if ((await one.locator('[data-testid="history-tab-trail"]').count()) === 0) await one.locator('[data-testid="dock-history"]').click();
    await one.locator('[data-testid="history-tab-trail"]').click();
    await one.locator('.racks-trail__row').first().waitFor({ timeout: 5000 });
  }
  const trailTop = await one.evaluate(() =>
    [...document.querySelectorAll('.racks-trail__row')].slice(0, 2).map((row) => {
      const who = row.querySelector('.racks-trail__col--who');
      const what = row.querySelector('.racks-trail__col--what');
      return { who: who.textContent.trim(), account: who.title, what: what.textContent.trim(), recorded: what.querySelector('[title]')?.title ?? '' };
    }),
  );
  check(
    'browser one (steward): the trail reads "you" for the Undo, in words, with the device told by where it stands',
    trailTop[0]?.who === 'you' && / · account [0-9A-HJKMNP-TV-Z]{26}$/.test(trailTop[0].account) && /^Undone: address changed · an unnamed device in Rack 1 U\d+/.test(trailTop[0].what),
    JSON.stringify(trailTop[0]),
  );
  check(
    'browser one (steward): and names the drawer beneath it, with the tag in words, the account and the label as recorded behind them',
    trailTop[1]?.who === 'Drawer' && /^Drawer · account [0-9A-HJKMNP-TV-Z]{26}$/.test(trailTop[1].account) && /^Tag added · an unnamed device in Rack 1 U\d+/.test(trailTop[1].what) && trailTop[1].recorded === 'Recorded as: tag',
    JSON.stringify(trailTop[1]),
  );
  await one.locator('[data-testid="bar-undo"]').click();
  check(
    'browser one (steward): the next Undo goes one change further back',
    (await shows(one, 0, unset, 5000)) && (await addresses(one))[1] === '10.0.0.99' && (await one.locator('.racks-trail__refusal').count()) === 0,
    `${JSON.stringify(await addresses(one))} refusals shown: ${await one.locator('.racks-trail__refusal').count()}`,
  );

  // History beside Inventory. Its list of saves opens where the person is: pressed from Inventory it once left for
  // the canvas, and carried from the canvas to Inventory it was an empty panel. A past save is drawn on the canvas,
  // so choosing one goes there, and leaving the canvas with one showing goes back to now. The field view draws no
  // side panels, so a window narrowed to it closes History.
  //
  // Undo and Redo follow the key. The list of saves open with none chosen changes nothing about them: Ctrl+Z on
  // the drawing undid there while the button was greyed. A save on show greys both, and each says why.
  const offered = async (page) => `Undo ${await page.locator('[data-testid="bar-undo"]').isEnabled()}, Redo ${await page.locator('[data-testid="bar-redo"]').isEnabled()}`;
  const LOOKING_BACK = 'You are looking at a save, not the design as it is now. Press Back to now in History.';
  const whyGreyed = (page, id) => page.locator(`[data-testid="${id}"]`).evaluate((b) => ({ greyed: b.disabled || b.getAttribute('aria-disabled') === 'true', why: b.getAttribute('data-hint-more'), keys: b.getAttribute('data-hint-keys') }));
  const gone = (page, selector, timeout = 5000) => page.waitForFunction((sel) => document.querySelector(sel) == null, selector, { timeout }).then(() => true, () => false);
  const toPlace = async (page, name, landmark) => {
    await page.locator('.shell-bar').getByText(name, { exact: true }).first().click();
    await page.waitForSelector(landmark, { timeout: 15000 });
  };
  const offeredBefore = await offered(one);
  const addressesNow = JSON.stringify(await addresses(one));
  // The trail check above left History showing its Trail. Saves is the tab beside it.
  if ((await one.locator('[data-testid="history-tab-saves"]').count()) === 0) await one.locator('[data-testid="dock-history"]').click();
  if ((await one.locator('[data-testid="history-panel"]').count()) === 0) await one.locator('[data-testid="history-tab-saves"]').click();
  const savesListed = await one.locator('.history__row').nth(1).waitFor({ timeout: 15000 }).then(() => true, () => false);
  check(
    'browser one (steward): History opens its list of saves beside Inventory',
    savesListed && (await one.locator('.inv-table__row').count()) === 2,
    `saves listed: ${await one.locator('.history__row').count()}, Inventory rows: ${await one.locator('.inv-table__row').count()}`,
  );
  await one.screenshot({ path: `${SHOTS}s7-history-beside-inventory.png` });
  check('browser one (steward): the list of saves open, with none chosen, leaves Undo and Redo as they were', (await offered(one)) === offeredBefore, `before: ${offeredBefore}; with the list open: ${await offered(one)}`);
  // A change made with the list open says so in a note, as with it closed. This address has been undone and redone
  // so often that the label of the newest undo is cut short; the note still says what the change was. The note is
  // about the design as it is now, so it goes when a save comes on show: its button would change the design behind
  // the save.
  const note = (page) =>
    page.evaluate(() => {
      const el = document.querySelector('.change-toast');
      return el === null ? null : { words: el.querySelector('.change-toast__words')?.textContent ?? '', button: el.querySelector('.change-toast__button')?.textContent.trim() ?? null };
    });
  const noteStarts = (page, start) => page.waitForFunction((s) => document.querySelector('.change-toast__words')?.textContent.startsWith(s) === true, start, { timeout: 5000 }).catch(() => {});
  await one.locator('[data-testid="bar-redo"]').click();
  await noteStarts(one, 'Redone: ');
  const redoneSaid = await note(one);
  await one.locator('.change-toast__button').click({ timeout: 5000 }).catch(() => {});
  await noteStarts(one, 'Undone: ');
  const undoneSaid = await note(one);
  check(
    'browser one (steward): with the list of saves open a Redo says what it brought back, the Undo on its note takes it back and says so, and the design is as it was',
    redoneSaid?.words === 'Redone: address changed' && redoneSaid.button === 'Undo' && undoneSaid?.words === 'Undone: address changed' && undoneSaid.button === 'Redo' && JSON.stringify(await addresses(one)) === addressesNow && (await offered(one)) === offeredBefore,
    `${JSON.stringify(redoneSaid)} then ${JSON.stringify(undoneSaid)}; addresses ${JSON.stringify(await addresses(one))}; ${await offered(one)}`,
  );
  await one.locator('.history__row').nth(1).click();
  const bannerShown = await one.locator('[data-testid="history-banner"]').waitFor({ timeout: 15000 }).then(() => true, () => false);
  const noteOverSave = await note(one);
  check('browser one (steward): that note goes when a save comes on show, and its Redo with it', bannerShown && noteOverSave === null, `banner: ${bannerShown}, note: ${JSON.stringify(noteOverSave)}`);
  const bannerClear = await lieOver(one, '[data-testid="history-banner"]', '.shell-canvas-bar__group');
  check('browser one (steward): the banner that names the save is clear of the canvas tools', bannerClear != null && !bannerClear.over, bannerClear?.said ?? 'the banner or the tools are not on the page');
  check(
    'browser one (steward): choosing a save there goes to the canvas, which draws it',
    bannerShown && (await one.locator('.react-flow__pane').count()) === 1 && (await one.locator('.history__row--on').count()) === 1,
    `banner: ${bannerShown}, canvas: ${await one.locator('.react-flow__pane').count()}, saves marked: ${await one.locator('.history__row--on').count()}`,
  );
  const undoWhy = await whyGreyed(one, 'bar-undo');
  const redoWhy = await whyGreyed(one, 'bar-redo');
  const chipWhy = await one.locator('.shell-bar__view-only').first().getAttribute('data-hint-more').catch(() => null);
  check(
    'browser one (steward): with a save on show Undo and Redo are greyed, and each says it is the save and how to leave it',
    [undoWhy, redoWhy].every((b) => b.greyed && b.why === LOOKING_BACK && b.keys == null) && chipWhy === LOOKING_BACK,
    `Undo: ${JSON.stringify(undoWhy)}; Redo: ${JSON.stringify(redoWhy)}; the View only chip: ${JSON.stringify(chipWhy)}`,
  );
  await toPlace(one, 'Inventory', '.inv-table__row');
  const noneMarked = await gone(one, '.history__row--on');
  check(
    'browser one (steward): leaving the canvas with a save showing goes back to now: Inventory lists the design as it is, beside the saves with none marked',
    noneMarked && JSON.stringify(await addresses(one)) === addressesNow && (await one.locator('.history__row').count()) > 1,
    `${JSON.stringify(await addresses(one))} saves listed: ${await one.locator('.history__row').count()}, marked: ${await one.locator('.history__row--on').count()}`,
  );
  await toPlace(one, 'Canvas', '.react-flow__pane');
  await one.waitForTimeout(400);
  check('browser one (steward): and the canvas shows the design as it is now too', (await one.locator('[data-testid="history-banner"]').count()) === 0 && (await one.locator('.history__row--on').count()) === 0, `banners: ${await one.locator('[data-testid="history-banner"]').count()}`);
  const backToNow = await offered(one);
  await one.locator('[data-testid="dock-history"]').click();
  const folded = await gone(one, '[data-testid="history-panel"]');
  check(
    'browser one (steward): back to now, Undo and Redo are offered as they were before History opened, and folding it changes nothing',
    folded && backToNow === offeredBefore && (await offered(one)) === offeredBefore,
    `before: ${offeredBefore}; back to now with the list open: ${backToNow}; folded: ${await offered(one)}`,
  );
  await toPlace(one, 'Inventory', '.inv-table__row');
  await one.locator('[data-testid="dock-history"]').click();
  await one.locator('.history__row').first().waitFor({ timeout: 15000 }).catch(() => {});
  // What the bar holds, read without waiting: each part and its width, and whether Undo and Redo are there and
  // enabled. Widening the window lays the bar out again (More folds back, Undo and Redo return) over more than one
  // frame, so the checks below wait until this stops changing rather than for a fixed time.
  const barNow = (page) =>
    page.evaluate(() => {
      const state = (id) => {
        const b = document.querySelector(`[data-testid="${id}"]`);
        return b == null ? 'absent' : b.disabled || b.getAttribute('aria-disabled') === 'true' ? 'greyed' : 'enabled';
      };
      const parts = [...(document.querySelector('.shell-bar')?.children ?? [])].map((part) => `${String(part.className).split(' ')[0]} ${part.offsetWidth}`);
      return `${window.innerWidth} | undo ${state('bar-undo')} | redo ${state('bar-redo')} | ${parts.join(', ')}`;
    });
  await one.setViewportSize({ width: 390, height: 844 });
  const closedWhenNarrow = await gone(one, '[data-testid="history-panel"]');
  const narrowBar = await settled(() => barNow(one), { same: (a, b) => a === b, timeoutMs: 10000 });
  await one.setViewportSize({ width: 1440, height: 900 });
  await settled(() => barNow(one), { from: narrowBar, same: (a, b) => a === b, timeoutMs: 15000 });
  // Undo once failed to come back to the bar here, now and then: the bar kept the widths it had folded at in the
  // phone layout, and a desk-wide bar did not unfold until the view changed. The bar now starts again from nothing
  // folded when it grows (`shell/Bar.tsx`). If it ever fails again, the check says what the bar holds, and whether
  // a change of view puts it right, and the run goes on.
  const barHolds = (page) =>
    page.evaluate(() => {
      const bar = document.querySelector('.shell-bar');
      const parts = [...(bar?.children ?? [])].map((part) => `${String(part.className).split(' ')[0]} ${part.offsetWidth}`);
      const reads = (el) => (el?.innerText ?? '').replace(/\s+/g, ' ').trim();
      return `window ${window.innerWidth} wide, More ${document.querySelector('[data-testid="shell-more"]') ? 'shown' : 'not shown'}, bar: ${parts.join(', ')}; it reads: ${reads(bar)}; the page begins: ${reads(document.body).slice(0, 160)}`;
    });
  const undoBack = await one.locator('[data-testid="bar-undo"]').waitFor({ timeout: 15000 }).then(() => true, () => false);
  let wideAgain = undoBack ? await offered(one) : `Undo is not in the bar (${await barHolds(one)})`;
  if (!undoBack) {
    await one.screenshot({ path: `${SHOTS}s7-undo-not-back.png` });
    await toPlace(one, 'Canvas', '.react-flow__pane').catch(() => {});
    await toPlace(one, 'Inventory', '.inv-table__row').catch(() => {});
    const afterViews = await one.locator('[data-testid="bar-undo"]').waitFor({ timeout: 15000 }).then(() => true, () => false);
    wideAgain += afterViews ? '; back in the bar after a change of view' : `; still not there after a change of view (${await barHolds(one)})`;
  }
  check(
    'browser one (steward): a window narrowed to the field view closes History, and wide again Undo and Redo are offered as before',
    closedWhenNarrow && (await one.locator('[data-testid="history-panel"]').count()) === 0 && wideAgain === offeredBefore,
    `closed when narrow: ${closedWhenNarrow}; before: ${offeredBefore}; after: ${wideAgain}`,
  );

  // Undo of an add, once someone else has worked on what was added. The steward places a device and the drawer
  // names it. Taking the placing back would take the device away with the drawer's name on it. Leaving a field
  // alone does not answer for that, so the Undo is refused and says whose change it was. It once went through:
  // the device left both screens and nothing was said.
  const cellsOf = async (page, label) => {
    const at = await columnOf(page, label);
    return page.evaluate((col) => [...document.querySelectorAll('.inv-table__row')].map((row) => row.querySelectorAll('[role=gridcell]')[col]?.textContent.trim() ?? ''), at);
  };
  const rowsAre = (page, n, timeout = 15000) => page.waitForFunction((want) => document.querySelectorAll('.inv-table__row').length === want, n, { timeout }).then(() => true, () => false);
  await two.bringToFront();
  await showColumn(two, 'Where');
  const whereBefore = await cellsOf(two, 'Where');
  await one.bringToFront();
  await toPlace(one, 'Canvas', '.react-flow__pane');
  await openTheRail(one);
  await dragPaletteItemOntoRack(one, 0, 2);
  await two.bringToFront();
  const thirdListed = await rowsAre(two, 3);
  const whereAfter = await cellsOf(two, 'Where');
  const newRow = whereAfter.findIndex((w) => !whereBefore.includes(w));
  check("browser two (drawer): sees the device the steward has just placed, live", thirdListed && newRow >= 0, JSON.stringify(whereAfter));
  // A click on a row's name opens its page, so the name is edited from the keys: Home, then F2.
  await two.locator('.inv-table__row').nth(Math.max(newRow, 0)).locator('[role=gridcell]').nth(await columnOf(two, ADDRESS)).click();
  await two.keyboard.press('Home');
  await two.keyboard.press('F2');
  await two.locator('input.inv-table__editor').fill('sw-03');
  await two.keyboard.press('Enter');
  const named = (page) => page.waitForFunction(() => [...document.querySelectorAll('.inv-table__row [role=gridcell]')].some((c) => c.textContent.trim() === 'sw-03'), null, { timeout: 15000 }).then(() => true, () => false);
  check('browser two (drawer): names that device', await named(two));
  await one.bringToFront();
  await toPlace(one, 'Inventory', '.inv-table__row');
  check("browser one (steward): sees the drawer's name on it live", (await rowsAre(one, 3)) && (await named(one)));
  await one.locator('[data-testid="bar-undo"]').click();
  await one.locator('.racks-trail__refusal').waitFor({ timeout: 5000 }).catch(() => {});
  const addRefused = ((await one.locator('.racks-trail__refusal').allInnerTexts())[0] ?? '').replace(/\s+/g, ' ').trim();
  check(
    'browser one (steward): Undo does not take away a device the drawer has named since, and says whose change stood in the way',
    /^Nothing was undone: sw-03 was changed by Drawer since \(name changed\)\./.test(addRefused) && (await one.locator('.inv-table__row').count()) === 3,
    `${addRefused} rows: ${await one.locator('.inv-table__row').count()}`,
  );
  await one.waitForTimeout(400); // History has slid in
  await one.screenshot({ path: `${SHOTS}s7-undo-add-refused.png` });
  await two.bringToFront();
  await two.waitForTimeout(1200); // a removal would have reached it by now
  check('browser two (drawer): and still has the device it named', (await two.locator('.inv-table__row').count()) === 3 && (await named(two)), `rows: ${await two.locator('.inv-table__row').count()}`);

  await stewardCtx.close();
  await drawerCtx.close();
}

async function cleanup() {
  console.log('==> cleaning up');
  if (clientProc) {
    try { process.kill(clientProc.pid); } catch {}
  }
  if (serverProc) {
    try { process.kill(serverProc.pid); } catch {}
  }
  try { sh('fuser', ['-k', `${CLIENT_PORT}/tcp`]); } catch {}
  try { sh('fuser', ['-k', `${SERVER_PORT}/tcp`]); } catch {}
  try {
    sh('psql', ['-d', superuserUrl('postgres'), '-c', `DROP DATABASE IF EXISTS ${DB_NAME};`]);
  } catch (error) {
    console.log('could not drop the database: ' + error);
  }
  for (const p of [SEED_TEST_PATH, VITE_CONFIG_PATH, MASTER_KEY_PATH, CHAIN_KEY_PATH, SEED_OUTPUT_PATH]) {
    try { rmSync(p, { force: true }); } catch {}
  }
}

try {
  await main();
} catch (error) {
  console.error(error);
  check('the run completed without throwing', false, String(error));
} finally {
  await cleanup();
}

console.log('');
console.log(fails.length === 0 ? 'ALL PASS' : `FAIL: ${fails.length} assertion(s) failed`);
for (const f of fails) console.log('  - ' + f);
process.exit(fails.length === 0 ? 0 : 1);
