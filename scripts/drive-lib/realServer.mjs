// The real stack for a drive: this checkout's fathom-server against its own PostgreSQL database, a steward whose key
// the browser made, and the real sign-in. Not a mock: the same steps `drive-ip-plan.mjs` and `drive-people.mjs` take,
// in one place for the drives written after them. Needs a built client (`cd client && npm run build`), the server binary
// (`cargo build -p fathom-server --locked`), the test roles and Playwright's Chromium.
//
// `database` must be a database of this drive's own: its schema is dropped at the start and again at the end. When it does
// not exist (a fresh CI runner) it is made, owned by the test role, through the superuser login (`db.mjs`), and dropped at
// the end; one that already existed is kept.

import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createWriteStream, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl, superuserUrl } from './db.mjs';
import { check } from './kit.mjs';

const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export const STEWARD_ADDRESS = 'ann.alder@northwind.example';
export const STEWARD_PASSWORD = 'people-steward-passphrase-kept-for-this-proof-only';
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const OPERATOR = 'operator@fathom.invalid';

export function realStack({ port, database, name }) {
  const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
  const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
  const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
  const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', `fathom-drive-${name}`);
  mkdirSync(WORK, { recursive: true });
  const URL_ = `http://127.0.0.1:${port}`;
  const MIGRATE_URL = migrateUrl(database);
  const RUNTIME_URL = runtimeUrl(database);
  const MASTER_KEY = join(WORK, 'master.key');
  const CHAIN_KEY = join(WORK, 'chain.key');
  const SEED_OUT = join(WORK, 'seed.json');
  const SEED_SRC = join(ROOT, 'scripts/drive-lib/seed_people.rs');
  const SEED_DST = join(ROOT, 'crates/fathom-server/tests/seed_people.rs');
  let proc = null;
  const stack = { URL_, ROOT, WORK, log: '' };

  const resetSchema = () => sh('psql', [MIGRATE_URL, '-qc', 'DROP SCHEMA IF EXISTS vault CASCADE; DROP SCHEMA public CASCADE; CREATE SCHEMA public;']);
  const asSuperuser = (sql) => sh('psql', ['-d', superuserUrl('postgres'), '-qAtc', sql]);
  if (!/^[a-z0-9_]+$/.test(database)) throw new Error(`database must be a plain lowercase name, got ${JSON.stringify(database)}`);
  let madeDatabase = false;
  const ensureDatabase = () => {
    if (asSuperuser(`SELECT 1 FROM pg_database WHERE datname = '${database}'`).trim() === '1') return;
    console.log(`==> making the ${database} database`);
    asSuperuser(`CREATE DATABASE ${database} OWNER fathom_test`);
    madeDatabase = true;
  };

  /** A non-extractable P-256 key in the client's own key store under `address`; its public half as hex. The page is a
   * blank stand-in on the server's own origin, so the key lands in the storage the real page will read. */
  stack.makeBrowserKey = async (ctx, address) => {
    await ctx.route('**/*', (route) => route.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><title>blank</title>' }));
    const page = await ctx.newPage();
    await page.goto(URL_);
    const hex = await page.evaluate(async (slot) => {
      const pair = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
      await new Promise((resolve, reject) => {
        const open = indexedDB.open('fathom-enrolled-keys', 2);
        open.onupgradeneeded = () => {
          for (const store of ['keys', 'pending']) if (!open.result.objectStoreNames.contains(store)) open.result.createObjectStore(store);
        };
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const tx = open.result.transaction('keys', 'readwrite');
          tx.objectStore('keys').put(pair, slot);
          tx.oncomplete = () => { open.result.close(); resolve(); };
          tx.onerror = () => reject(tx.error);
        };
      });
      const raw = new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey));
      return Array.from(raw, (b) => b.toString(16).padStart(2, '0')).join('');
    }, address);
    await page.close();
    await ctx.unroute('**/*');
    return hex;
  };

  /** Resets the schema, then seeds an organisation with the steward Ann (`seed_people.rs`, copied under the server's
   * tests for the run) whose key is `pubkey`. */
  stack.seedSteward = (pubkey) => {
    ensureDatabase();
    console.log(`==> resetting the ${database} schema`);
    resetSchema();
    rmSync(MASTER_KEY, { force: true });
    rmSync(CHAIN_KEY, { force: true });
    console.log('==> seeding: steward Ann, with the key her browser made');
    copyFileSync(SEED_SRC, SEED_DST);
    writeFileSync(SEED_DST, readFileSync(SEED_DST, 'utf8').replace('@@STEWARD_PW@@', STEWARD_PASSWORD));
    const env = { ...process.env };
    delete env.DATABASE_URL;
    env.FATHOM_MIGRATE_DATABASE_URL = MIGRATE_URL;
    env.FATHOM_MASTER_KEY = `file://${MASTER_KEY}`;
    env.FATHOM_CHAIN_KEY = `file://${CHAIN_KEY}`;
    env.SEED_OUTPUT = SEED_OUT;
    env.SEED_STEWARD_ADDRESS = STEWARD_ADDRESS;
    env.SEED_STEWARD_PUBKEY = pubkey;
    sh('cargo', ['test', '-p', 'fathom-server', '--locked', '--test', 'seed_people', '--', '--nocapture'], { cwd: ROOT, env, stdio: 'inherit' });
    return JSON.parse(readFileSync(SEED_OUT, 'utf8'));
  };

  stack.startServer = async () => {
    console.log('==> starting fathom-server on ' + URL_);
    try { sh('fuser', ['-k', `${port}/tcp`]); } catch { /* nothing was listening */ }
    proc = spawn(SERVER_BIN, [], {
      cwd: ROOT,
      env: {
        ...process.env,
        DATABASE_URL: RUNTIME_URL,
        FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL,
        FATHOM_SCHEMA_ROOT: `${ROOT}/schema`,
        FATHOM_CLIENT_ROOT: `${ROOT}/client/dist`,
        FATHOM_MASTER_KEY: `file://${MASTER_KEY}`,
        FATHOM_CHAIN_KEY: `file://${CHAIN_KEY}`,
        FATHOM_OPERATOR_NOTICE_ADDRESS: OPERATOR,
        FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
        FATHOM_BIND: `127.0.0.1:${port}`,
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    const logStream = createWriteStream(join(WORK, 'server.log'));
    proc.stdout.on('data', (d) => { stack.log += d; logStream.write(d); });
    proc.stderr.on('data', (d) => { stack.log += d; logStream.write(d); });
    const end = Date.now() + 60000;
    for (;;) {
      try {
        const health = await fetch(`${URL_}/health`);
        check('the real fathom-server answers GET /health', health.status === 200);
        break;
      } catch (e) {
        if (Date.now() > end) throw e;
        await sleep(300);
      }
    }
    const firstRun = await new Promise((res) => {
      spawn('node', [`${ROOT}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR, URL_], { stdio: 'inherit' }).on('exit', res);
    });
    check('the operator finished first run', firstRun === 0, `exit ${firstRun}`);
    if (firstRun !== 0) throw new Error('first run did not complete');
  };

  stack.signIn = async (page, address = STEWARD_ADDRESS, password = STEWARD_PASSWORD) => {
    await page.goto(URL_, { waitUntil: 'domcontentloaded' });
    await page.locator('#signin-address').fill(address);
    await page.locator('#signin-password').fill(password);
    await page.getByRole('button', { name: 'Sign in' }).click();
    await page.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  };

  stack.cleanup = async () => {
    console.log('==> cleaning up');
    if (proc) { try { proc.kill('SIGTERM'); } catch { /* already gone */ } }
    try { sh('fuser', ['-k', `${port}/tcp`]); } catch { /* nothing was listening */ }
    rmSync(SEED_DST, { force: true });
    try { resetSchema(); } catch (e) { console.log('could not reset the schema: ' + e); }
    if (madeDatabase) {
      try { asSuperuser(`DROP DATABASE IF EXISTS ${database} WITH (FORCE)`); } catch (e) { console.log('could not drop the database: ' + e); }
    }
  };
  return stack;
}
