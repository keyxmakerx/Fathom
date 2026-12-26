// (monitoring) Reads Prometheus: the REAL built client against the REAL server, with a stand-in READER on the socket the
// server is told to use. A Steward stores a user and password as a read-only login, lets Fathom use it, lists a Prometheus,
// Looks (no login sent), pins its certificate by typing the last 16 characters, lists its jobs (the login is sent, with the
// pin), counts one job, and opens a design, which reads status. Screenshots are taken from this run. Forked from
// drive-netbird-read.mjs for its setup.
// (original header) Drives the REAL built client against the REAL server through the password vault (ADR-0071, round
// 32 mockups): three people, each in their own browser with the signing key that browser made, set
// up their vaults; the admin makes the recovery sheet; logins are stored from a device's Logins tab,
// shared, revealed, locked and unlocked; a login only Bob holds is opened by the admin with the
// sheet; the admin lets Fathom use a login (the consent screen, waiting for a second admin while
// it is shared, stopping, then on at once once only they hold it); and the database is swept for
// every password and name typed, which must appear nowhere. Between, breach checks: an admin sets
// the policy at two levels, an unlock checks what is due against a stand-in breach list, and a
// critical login refuses a breached password.
//
//   node scripts/drive-vault.mjs
//
// Needs: PostgreSQL on 127.0.0.1 with the `fathom_test`/`fathom_app` roles (it resets the
// `fathom_test` database's `public` and `vault` schemas before and after), a built client
// (`bash scripts/build-wasm.sh && cd client && npm run build`), the fathom-server binary
// (`cargo build -p fathom-server --locked`) and Playwright's Chromium. The seed is
// drive-lib/seed_vault.rs, copied under crates/fathom-server/tests for the run and deleted.
//
// Accounts: Ann (admin), Bob and Cy (members). Screenshots: FATHOM_SHOTS (default
// /mnt/project-files/reviews/vault/). The server is killed BY PORT, never by name.

import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, createWriteStream, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createServer } from 'node:net';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails, waitForHttp, signIn as kitSignIn } from './drive-lib/kit.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/reviews/monitoring/drive') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-monitor');
mkdirSync(SHOTS, { recursive: true });
mkdirSync(WORK, { recursive: true });

const PORT = await freePort();
const URL_ = `http://127.0.0.1:${PORT}`;
const DB_NAME = 'fathom_test';
const MIGRATE_URL = migrateUrl(DB_NAME);
const RUNTIME_URL = runtimeUrl(DB_NAME);
const MASTER_KEY = join(WORK, 'master.key');
const CHAIN_KEY = join(WORK, 'chain.key');
const SEED_OUT = join(WORK, 'seed.json');
const SEED_SRC = join(ROOT, 'scripts/drive-lib/seed_vault.rs');
const SEED_DST = join(ROOT, 'crates/fathom-server/tests/seed_vault.rs');
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const OPERATOR = 'operator@fathom.invalid';
const VIEWPORT = { width: 1440, height: 900 };

const PEOPLE = {
  ann: { address: 'ann.alder@acme.example', password: 'vault-drive-ann-sign-in-passphrase', vault: 'ann keeps the copper lantern lit', tag: 'ANN' },
  bob: { address: 'bob.birch@acme.example', password: 'vault-drive-bob-sign-in-passphrase', vault: 'bob rides the slow river barge', tag: 'BOB' },
  cy: { address: 'cy.cedar@acme.example', password: 'vault-drive-cy-sign-in-passphrase', vault: 'cy counts the quiet winter stars', tag: 'CY' },
};
/** Typed into the vault; none of these may reach the database in the clear. */
const hibpAsked = [];
const TYPED = { bobOwn: 'Ups-Only-Bob-7731!', bobOwnName: 'ups-mgmt', note: 'console on port 9, ask facilities' };
const BREACHED_SHA1 = createHash('sha1').update(TYPED.bobOwn).digest('hex').toUpperCase();

const READER_SOCK = join(WORK, 'reader.sock');
const seenByReader = [];
const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function until(fn, timeoutMs = 10000) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    let v;
    try { v = await fn(); } catch { v = false; }
    if (v) return v;
    if (Date.now() > end) return false;
    await sleep(150);
  }
}

function resetSchema() {
  sh('psql', [MIGRATE_URL, '-qc', 'DROP SCHEMA IF EXISTS vault CASCADE; DROP SCHEMA public CASCADE; CREATE SCHEMA public;']);
}

let serverProc = null;

async function makeBrowserKey(ctx, address) {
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
}

/** Give this browser a key the server never saw, in place of its own: what a browser holds
 * after the server's data is set up again. Signing in still works, by password. */
async function swapForUnknownKey(page, address) {
  await page.evaluate(async (slot) => {
    const pair = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
    await new Promise((resolve, reject) => {
      const open = indexedDB.open('fathom-enrolled-keys', 2);
      open.onerror = () => reject(open.error);
      open.onsuccess = () => {
        const tx = open.result.transaction('keys', 'readwrite');
        tx.objectStore('keys').put(pair, slot);
        tx.oncomplete = () => { open.result.close(); resolve(); };
        tx.onerror = () => reject(tx.error);
      };
    });
  }, address);
}

async function startServer() {
  console.log('==> starting fathom-server on ' + URL_);
  try { sh('fuser', ['-k', `${PORT}/tcp`]); } catch {}
  serverProc = spawn(SERVER_BIN, [], {
    cwd: ROOT,
    env: {
      ...process.env,
      DATABASE_URL: RUNTIME_URL,
      FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL,
      FATHOM_SCHEMA_ROOT: `${ROOT}/schema`,
      FATHOM_CLIENT_ROOT: `${ROOT}/client/dist`,
      FATHOM_MASTER_KEY: `file://${MASTER_KEY}`,
      FATHOM_CHAIN_KEY: `file://${CHAIN_KEY}`,
      // Made on first start, as compose's db start would.
      FATHOM_VAULT_KEY: `file://${join(WORK, 'vault.key')}`,
      FATHOM_OPERATOR_NOTICE_ADDRESS: OPERATOR,
      FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
      FATHOM_BIND: `127.0.0.1:${PORT}`,
      FATHOM_DEVICE_READ: 'on',
      FATHOM_DEVICE_READER: READER_SOCK,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const logStream = createWriteStream(join(WORK, 'server.log'));
  serverProc.stdout.on('data', (d) => logStream.write(d));
  serverProc.stderr.on('data', (d) => logStream.write(d));
  const health = await waitForHttp(`${URL_}/health`);
  check('the real fathom-server answers GET /health', health.status === 200);
  const firstRun = await new Promise((res) => {
    spawn('node', [`${ROOT}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR, URL_], { stdio: 'inherit' }).on('exit', res);
  });
  check('the operator finished first run', firstRun === 0, `exit ${firstRun}`);
  if (firstRun !== 0) throw new Error('first run did not complete');
}

const signIn = (page, who) => kitSignIn(page, URL_, who.address, who.password);

/** A member who is not an admin keeps their own vault under Home › Passwords. */
async function openMyPasswords(page) {
  await page.getByRole('tab', { name: 'Passwords' }).click();
  await page.getByTestId('vault-passwords').waitFor({ timeout: 15000 });
}

async function openAdminPasswords(page) {
  await page.getByRole('tab', { name: 'Steward' }).click();
  await page.getByTestId('rail-passwords').click();
  await page.locator('[data-testid="vault-admin"], [data-testid="vault-passwords"]').first().waitFor({ timeout: 15000 });
}

/** The whole setup: kit first, then the passphrase. Answers the kit's code as shown. */
async function setUpVault(page, who, shot) {
  await page.getByTestId('vault-setup-open').first().click();
  await page.getByTestId('vault-setup').waitFor();
  if (shot) await page.screenshot({ path: `${SHOTS}${shot}-1-intro.png` });
  await page.getByTestId('vault-setup-next').click();
  await page.getByTestId('vault-kit-sheet').waitFor();
  const code = (await page.getByTestId('vault-code').innerText()).replace(/\s+/g, '-');
  if (shot) await page.screenshot({ path: `${SHOTS}${shot}-2-kit.png` });
  check(`${who.tag}: Continue waits for "I have saved my Emergency Kit"`, await page.getByTestId('vault-setup-next').isDisabled());
  await page.getByTestId('vault-kit-saved').check();
  await page.getByTestId('vault-setup-next').click();
  await page.getByTestId('vault-new-passphrase').fill(who.vault);
  await page.getByTestId('vault-new-passphrase-again').fill(who.vault);
  if (shot) await page.screenshot({ path: `${SHOTS}${shot}-3-passphrase.png` });
  await page.getByTestId('vault-setup-finish').click();
  if (who.unknownKey) {
    await page.getByTestId('vault-stale-key').waitFor({ timeout: 30000 });
    check(`${who.tag}: a key the server does not know is explained, not answered with "no signing key"`, !(await page.getByTestId('vault-setup').innerText()).includes('no signing key'));
    if (shot) await page.screenshot({ path: `${SHOTS}${shot}-4-unknown-key.png` });
    await page.getByTestId('vault-new-key-here').click();
  }
  await page.getByTestId('vault-setup-done').waitFor({ timeout: 30000 });
  await page.getByTestId('vault-setup-done').click();
  return code;
}

// ---- the stand-in reader: the server's framing (4 bytes big-endian length, then JSON) ----------------------------------
const CERT = 'AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99';
const PROM_PASS = 'Pr0m-reader-pass-4471';
function startReader() {
  try { rmSync(READER_SOCK, { force: true }); } catch {}
  const srv = createServer((sock) => {
    let buf = Buffer.alloc(0);
    sock.on('data', (d) => {
      buf = Buffer.concat([buf, d]);
      if (buf.length < 4) return;
      const n = buf.readUInt32BE(0);
      if (buf.length < 4 + n) return;
      const req = JSON.parse(buf.subarray(4, 4 + n).toString('utf8'));
      let ans;
      if (req.op === 'ping') ans = { ok: true, protocol: 1 };
      else if (req.op === 'monitor_read') {
        const j = req.job;
        const learning = Array.isArray(j.confirmed) && j.confirmed.length === 0;
        seenByReader.push({ learning, purpose: j.purpose, login: req.login ?? null, confirmed: j.confirmed ?? null, jobs: j.jobs ?? null, address: j.address });
        if (learning) ans = { ok: true, protocol: 1, outcome: 'learned', system: j.system, certificate: CERT, issuers: [] };
        else if (j.purpose === 'jobs') ans = { ok: true, protocol: 1, outcome: 'read', system: j.system, certificate: CERT, incomplete: false, drops: 0, notModelled: {}, durationMs: 30, reading: { jobs: [{ name: 'node', targets: 12, down: 1 }, { name: 'blackbox', targets: 5, down: 0 }, { name: 'prometheus', targets: 1, down: 0 }] } };
        else ans = { ok: true, protocol: 1, outcome: 'read', system: j.system, certificate: CERT, incomplete: false, drops: 0, notModelled: {}, durationMs: 30, reading: { targets: [{ job: 'blackbox', instance: 'sw-1:9115', host: '10.20.0.5', health: 'down', error: null, scrapedAt: null }] } };
      } else ans = { ok: false, protocol: 1, error: 'stand-in reader: ' + req.op };
      const body = Buffer.from(JSON.stringify(ans));
      const head = Buffer.alloc(4);
      head.writeUInt32BE(body.length, 0);
      sock.end(Buffer.concat([head, body]));
    });
  });
  return new Promise((res) => srv.listen(READER_SOCK, () => res(srv)));
}

async function main() {
  console.log('==> resetting the fathom_test schemas');
  resetSchema();
  rmSync(MASTER_KEY, { force: true });
  rmSync(CHAIN_KEY, { force: true });
  const reader = await startReader();
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    const ctx = {};
    const keys = {};
    for (const k of Object.keys(PEOPLE)) {
      ctx[k] = await browser.newContext({ viewport: VIEWPORT });
      keys[k] = await makeBrowserKey(ctx[k], PEOPLE[k].address);
    }
    console.log('==> seeding');
    copyFileSync(SEED_SRC, SEED_DST);
    writeFileSync(SEED_DST, readFileSync(SEED_DST, 'utf8').replace('@@STEWARD_PW@@', PEOPLE.ann.password).replace('@@BOB_PW@@', PEOPLE.bob.password).replace('@@CY_PW@@', PEOPLE.cy.password));
    const seedEnv = { ...process.env };
    delete seedEnv.DATABASE_URL;
    Object.assign(seedEnv, {
      FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL, FATHOM_MASTER_KEY: `file://${MASTER_KEY}`, FATHOM_CHAIN_KEY: `file://${CHAIN_KEY}`, SEED_OUTPUT: SEED_OUT,
      SEED_STEWARD_ADDRESS: PEOPLE.ann.address, SEED_STEWARD_PUBKEY: keys.ann, SEED_BOB_ADDRESS: PEOPLE.bob.address, SEED_BOB_PUBKEY: keys.bob, SEED_CY_ADDRESS: PEOPLE.cy.address, SEED_CY_PUBKEY: keys.cy,
    });
    try {
      sh('cargo', ['test', '-p', 'fathom-server', '--locked', '--test', 'seed_vault', '--', '--nocapture'], { cwd: ROOT, env: seedEnv, stdio: 'inherit' });
    } finally {
      rmSync(SEED_DST, { force: true });
    }
    await startServer();
    await runProof(ctx);
  } finally {
    await browser.close();
    reader.close();
    if (serverProc) serverProc.kill();
    try { sh('fuser', ['-k', `${PORT}/tcp`]); } catch {}
    resetSchema();
  }
}

async function runProof(ctx) {
  const A = await ctx.ann.newPage();
  A.on('pageerror', (e) => console.log(`[pageerror] ${e}`));
  A.on('console', (m) => { if (m.type() === 'error') console.log(`[console.error] ${m.text()}`); });
  A.on('response', async (r) => { if (r.status() >= 400) console.log(`[${r.status()}] ${r.request().method()} ${new URL(r.url()).pathname} ${(await r.text().catch(() => '')).slice(0, 200)}`); });
  // One screen in the three looks: light, dark, phone.
  const shots3 = async (name) => {
    await A.screenshot({ path: `${SHOTS}${name}-light.png` });
    await A.emulateMedia({ colorScheme: 'dark' });
    await A.waitForTimeout(300);
    await A.screenshot({ path: `${SHOTS}${name}-dark.png` });
    await A.emulateMedia({ colorScheme: 'light' });
    await A.setViewportSize({ width: 390, height: 844 });
    await A.waitForTimeout(400);
    await A.screenshot({ path: `${SHOTS}${name}-phone.png`, fullPage: true });
    await A.setViewportSize(VIEWPORT);
    await A.waitForTimeout(300);
  };
  const shot = (name) => A.screenshot({ path: `${SHOTS}${name}.png` });
  // ---- 1. Ann (Steward) sets up her vault and stores a user and password as a read-only login --------------------------
  await signIn(A, PEOPLE.ann);
  await openAdminPasswords(A);
  await setUpVault(A, PEOPLE.ann, null);
  await A.reload();
  await openMyPasswords(A);
  await A.getByTestId('vault-add').click();
  await A.getByTestId('vault-unlock').waitFor({ timeout: 10000 });
  await A.getByTestId('vault-passphrase').fill(PEOPLE.ann.vault);
  await A.getByTestId('vault-unlock-go').click();
  await A.getByTestId('vault-login-dialog').waitFor({ timeout: 15000 });
  await A.getByTestId('vault-name').fill('prometheus reader');
  await A.getByTestId('vault-username').fill('fathom');
  await A.getByTestId('vault-password').fill(PROM_PASS);
  await A.getByTestId('vault-read-only').check();
  if ((await A.getByTestId('vault-alone-ok').count()) > 0) await A.getByTestId('vault-alone-ok').check();
  await A.getByTestId('vault-save').click();
  await A.getByTestId('vault-row').first().waitFor({ timeout: 15000 });
  await openAdminPasswords(A);
  check('1. the login is stored as a read-only login', /prometheus reader/.test(await A.getByTestId('vault-admin').innerText()));

  // ---- 2. Let Fathom use it -------------------------------------------------------------------------------------------
  await A.getByTestId('vault-row').filter({ has: A.getByRole('button', { name: 'prometheus reader', exact: true }) }).click();
  await A.getByTestId('vault-detail').getByTestId('vault-fathom-on').click();
  await A.getByTestId('vault-fathom-consent').waitFor({ timeout: 10000 });
  await A.getByTestId('vault-fathom-read').check();
  await A.getByTestId('vault-fathom-on-go').click();
  check('2. Fathom can use the login', !!(await until(async () => /Fathom can use prometheus reader now/.test(await A.getByTestId('vault-admin').innerText()), 20000)));

  // ---- 3. Steward > Device reading: reading on with a range, then list a Prometheus -------------------------------------
  await A.getByTestId('rail-device-reading').click();
  await A.getByTestId('steward-device-reading').waitFor({ timeout: 15000 });
  await A.getByTestId('device-reading-on').check();
  await A.getByRole('button', { name: 'Add a range' }).click();
  await A.locator('[data-testid="device-reading-ranges"] input').first().fill('10.20.0.0/16');
  await A.getByTestId('device-reading-save').click();
  await A.getByTestId('device-reading-monitoring').waitFor({ timeout: 15000 });
  await A.getByTestId('add-monitor').click();
  const form = A.getByTestId('monitor-form');
  await form.getByPlaceholder('Prometheus in the lab').fill('Prometheus in the lab');
  await form.getByPlaceholder('10.20.0.9').fill('10.20.0.9');
  await form.locator('select').nth(1).selectOption('basic');
  await form.locator('select').nth(2).selectOption({ label: 'prometheus reader' });
  await form.scrollIntoViewIfNeeded();
  await shots3('monitor-add-form');
  await form.getByRole('button', { name: 'Add', exact: true }).click();
  await A.getByTestId('monitor-source').waitFor({ timeout: 15000 });
  check('3. a source with no certificate pinned says no login is sent yet', (await A.getByTestId('no-cert-pinned').count()) === 1);

  // ---- 4. Look sends nothing; the certificate is pinned by typing its end ------------------------------------------------
  await A.getByTestId('look').click();
  await A.getByTestId('certificate-confirmation').waitFor({ timeout: 15000 });
  check('4. first contact carried no login', seenByReader.length === 1 && seenByReader[0].learning && seenByReader[0].login === null, JSON.stringify(seenByReader));
  const typedBox = A.getByLabel('Certificate, last 16 characters');
  await typedBox.fill('0000000000000000');
  check('4. a value that is not the end of the shown certificate cannot be pinned', await A.getByTestId('pin-certificate').isDisabled());
  await typedBox.fill('22:33:44:55:66:77:88:99');
  await A.getByTestId('certificate-confirmation').scrollIntoViewIfNeeded();
  await shots3('monitor-pin');
  await A.getByTestId('pin-certificate').click();
  check('4. the certificate is pinned', !!(await until(async () => /Certificate pinned/.test(await A.getByTestId('monitor-source').innerText()), 15000)));

  // ---- 5. List the jobs (the login goes, with the pin), count one ------------------------------------------------------
  const before = seenByReader.length;
  await A.getByTestId('find-jobs').click();
  await A.getByTestId('counted-jobs').getByText('12 targets, 1 down now').waitFor({ timeout: 20000 });
  const sent = seenByReader.slice(before);
  check('5. the jobs read carried the basic login and the pinned certificate', sent.length === 1 && sent[0].purpose === 'jobs' && sent[0].login?.user === 'fathom' && sent[0].login?.password === PROM_PASS && sent[0].confirmed?.length === 1, JSON.stringify(sent).replace(PROM_PASS, '<password>'));
  await A.getByTestId('counted-jobs').getByRole('checkbox').nth(1).check();
  await A.getByTestId('counted-jobs').scrollIntoViewIfNeeded();
  await shots3('monitor-jobs');
  await A.getByTestId('save-jobs').click();
  check('5. the counted job is saved', !!(await until(async () => (await A.getByTestId('save-jobs').isDisabled()) && /this job/i.test(await A.getByTestId('save-jobs').innerText()), 15000)));

  // ---- 5b. A source row put in by hand cannot be trusted: shown apart, to be removed (#586's look card) --------------
  if (process.env.FATHOM_UNTRUSTED_SHOTS) {
    const su = 'postgres://postgres:postgres@127.0.0.1:5432/' + DB_NAME;
    const q = (sql) => sh('psql', [su, '-qAtc', sql]).trim();
    const acct = q(`select id from accounts where email = '${PEOPLE.ann.address}'`);
    const org = q(`select organisation_id from memberships where account_id = '${acct}' limit 1`);
    q(`insert into device_read_sources (organisation_id, id, system, name, address, port, path, login, added_by) values ('${org}', '01JZZZZZZZZZZZZZZZZZZZZZZZ', 'zabbix', 'Zabbix in the lab', '10.20.1.6', 443, '/z', '01JZZZZZZZZZZZZZZZZZZZZZZY', '${acct}')`);
    await A.reload();
    if (!(await A.getByTestId('steward-device-reading').isVisible({ timeout: 4000 }).catch(() => false))) {
      await A.getByRole('tab', { name: 'Steward' }).click();
      await A.getByTestId('rail-device-reading').click();
    }
    await A.getByTestId('source-untrusted').waitFor({ timeout: 15000 }).catch(async (e) => { console.log('DBG', (await A.getByTestId('steward-device-reading').innerText().catch(() => 'no page')).slice(0, 1500), q("select id, name, removed_at, length(login), row_seal is null from device_read_sources")); throw e; });
    check('5b. a row put in by hand is shown as one that cannot be trusted, with a way to remove it', (await A.getByTestId('source-row').getByRole('button', { name: 'Remove' }).count()) >= 1);
    await A.getByTestId('device-reading-sources').scrollIntoViewIfNeeded();
    const dir = process.env.FATHOM_UNTRUSTED_SHOTS + '/';
    mkdirSync(dir, { recursive: true });
    for (const [scheme, vp] of [['light', VIEWPORT], ['dark', VIEWPORT], ['phone', { width: 390, height: 844 }]]) {
      await A.emulateMedia({ colorScheme: scheme === 'dark' ? 'dark' : 'light' });
      await A.setViewportSize(vp);
      await A.waitForTimeout(400);
      await A.getByTestId('device-reading-sources').scrollIntoViewIfNeeded();
      await A.screenshot({ path: `${dir}sources-untrusted-${scheme}.png`, fullPage: scheme === 'phone' });
    }
    await A.emulateMedia({ colorScheme: 'light' });
    await A.setViewportSize(VIEWPORT);
    q(`delete from device_read_sources where id = '01JZZZZZZZZZZZZZZZZZZZZZZZ'`);
    await A.reload();
  }

  // ---- 6. A design opens: the status is read with the login and the pin ---------------------------------------------------
  const b2 = seenByReader.length;
  await A.getByRole('tab', { name: 'Designs' }).click();
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.locator('.drawing').waitFor({ timeout: 20000 });
  check('6. opening a design reads the status with the login', !!(await until(() => seenByReader.slice(b2).some((r) => r.purpose === 'status' && r.login?.password === PROM_PASS && r.jobs?.join() === 'blackbox'), 20000)), JSON.stringify(seenByReader.slice(b2)).replace(PROM_PASS, '<password>'));
  // ---- 7. The database: no password in the clear; the pin and jobs are on the row ---------------------------------------
  const dump = sh('psql', ['postgres://postgres:postgres@127.0.0.1:5432/' + DB_NAME, '-qAtc', "select string_agg(t::text, ' ') from (select * from monitor_sources) t"]);
  check('7. the row was read (RLS bypassed as the owner)', dump.includes('prometheus'));
  check('7. the stored source row holds no password', !dump.includes(PROM_PASS));
  check('7. the row holds the pin and the counted job', dump.includes(CERT) && dump.includes('blackbox'));

}

main().catch((e) => { console.error(e); process.exit(1); });
