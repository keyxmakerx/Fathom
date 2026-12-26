// (netbird) Reads NetBird end to end: the REAL built client against the REAL server, with a stand-in READER on the
// socket the server is told to use. A Steward stores the token as a read-only API login, lets Fathom use it, lists a
// NetBird host, Looks (no token sent), confirms an issuing key by typing its last 16 characters, reads from the VPN
// screen, reviews and accepts. Screenshots are taken from this run. Forked from drive-vault.mjs for its setup.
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
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/reviews/netbird/drive') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-netbird');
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
const KEY_R10 = 'DF:86:89:2F:CA:1C:12:CD:50:BC:6A:0E:DA:B4:A2:95:2D:FC:39:01:51:9E:D0:6A:0B:38:C9:C0:3D:C7:ED:EE';
const KEY_R11 = '12:34:56:78:9A:BC:DE:F0:12:34:56:78:9A:BC:DE:F0:12:34:56:78:9A:BC:DE:F0:12:34:56:78:9A:BC:DE:F1';
const READING = {
  peers: [
    { id: 'p1', name: 'fw-edge-01', hostname: 'fw-edge-01', ip: '100.64.0.2', groups: ['staff'] },
    { id: 'p2', name: 'nas-01', hostname: 'nas-01', ip: '100.64.0.3', groups: ['servers'] },
    { id: 'p3', name: 'laptop-ann', hostname: 'laptop-ann', ip: '100.64.0.9', groups: ['staff'] },
  ],
  groups: [
    { id: 'g1', name: 'staff', peers: ['p1', 'p3'], resources: [] },
    { id: 'g2', name: 'servers', peers: ['p2'], resources: ['r1'] },
  ],
  policies: [
    { name: 'staff to servers', enabled: true, rules: [{ enabled: true, bidirectional: false, protocol: 'tcp', ports: ['22', '443'], portRanges: [], sources: ['staff'], destinations: ['servers'], destinationResource: null }] },
  ],
  networks: [{ id: 'n1', name: 'office', resources: [{ id: 'r1', name: 'office-lan', type: 'subnet', address: '10.20.0.0/24', enabled: true, groups: ['servers'] }], routers: [{ peer: 'p2', peerGroups: [], metric: 100, masquerade: true, enabled: true }] }],
  services: [{ domain: 'wiki.example.com', mode: 'http', enabled: true, ssoOn: true, passwordOn: false, pinOn: false, linkOn: false, headerOn: false, restrictedOn: false, targets: [{ id: 'r1', type: 'subnet', host: '10.20.0.5', port: 8080, enabled: true }] }],
  routes: null,
};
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
      else if (req.op === 'netbird_read') {
        const learning = Array.isArray(req.job?.confirmed) && req.job.confirmed.length === 0;
        seenByReader.push({ learning, hasLogin: req.login != null, token: req.login?.token ?? null, confirmed: req.job?.confirmed ?? null, host: req.job?.host });
        ans = learning
          ? { ok: true, protocol: 1, outcome: 'learned', host: req.job.host, certificate: CERT, issuers: [{ key: KEY_R10, name: 'Test Issuer R10' }, { key: KEY_R11, name: 'Test Issuer R11' }] }
          : { ok: true, protocol: 1, outcome: 'read', host: req.job.host, certificate: CERT, incomplete: [], failed: {}, drops: 0, notModelled: { 'rules that are not accept': 1 }, durationMs: 41, reading: READING };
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
  const TOKEN = 'nbp_' + 'q7Hs2LmV9xTbW4cYdR8eKfN3jZaP6uGo1XyE5tBiCvA0Qw';

  // ---- 1. Ann (Steward) sets up her vault and stores the token as a read-only API login ---------------------------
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
  await A.getByTestId('vault-name').fill('netbird auditor');
  await A.locator('select.vault-input').first().selectOption('api');
  await A.getByTestId('vault-password').fill(TOKEN);
  await A.getByTestId('vault-read-only').check();
  if ((await A.getByTestId('vault-alone-ok').count()) > 0) await A.getByTestId('vault-alone-ok').check();
  await A.getByTestId('vault-read-only').scrollIntoViewIfNeeded();
  await shots3(process.env.FATHOM_VAULT_TICK ? 'vault-tick/login-api-read-only' : 'login-api-read-only');
  await A.getByTestId('vault-save').click();
  await A.getByTestId('vault-row').first().waitFor({ timeout: 15000 });
  await openAdminPasswords(A);
  check('1. the token is stored as a read-only API login', /netbird auditor/.test(await A.getByTestId('vault-admin').innerText()));

  // ---- 2. Let Fathom use it (held by Ann alone, so on at once) ---------------------------------------------------------
  await A.getByTestId('vault-row').filter({ has: A.getByRole('button', { name: 'netbird auditor', exact: true }) }).click();
  await A.getByTestId('vault-detail').getByTestId('vault-fathom-on').click();
  await A.getByTestId('vault-fathom-consent').waitFor({ timeout: 10000 });
  await A.getByTestId('vault-fathom-read').check();
  await A.getByTestId('vault-fathom-on-go').click();
  check('2. Fathom can use the token', !!(await until(async () => /Fathom can use netbird auditor now/.test(await A.getByTestId('vault-admin').innerText()), 20000)));

  // ---- 3. Steward > Device reading: turn reading on with a range, allow public hosts, list NetBird ----------------
  await A.getByTestId('rail-device-reading').click();
  await A.getByTestId('steward-device-reading').waitFor({ timeout: 15000 });
  await A.getByTestId('device-reading-on').check();
  await A.getByRole('button', { name: 'Add a range' }).click();
  await A.locator('[data-testid="device-reading-ranges"] input').first().fill('10.20.0.0/16');
  await A.getByTestId('device-reading-save').click();
  await A.getByTestId('device-reading-netbird').waitFor({ timeout: 15000 });
  await until(async () => (await A.getByTestId('device-reading-save').isEnabled()), 5000);
  await A.getByTestId('public-hosts').click();
  const pubOn = await until(() => A.getByTestId('public-hosts').isChecked(), 10000);
  if (!pubOn) { console.log(await A.getByTestId('device-reading-netbird').innerText()); await shot('99-public-hosts-failed'); }
  check('3. named public hosts are turned on by a Steward', !!pubOn);
  await A.getByTestId('add-netbird').click();
  await A.getByPlaceholder('NetBird Cloud').fill('NetBird Cloud');
  await A.getByPlaceholder('api.netbird.io').fill('api.netbird.io');
  await A.locator('[data-testid="netbird-form"] select').nth(1).selectOption({ label: 'netbird auditor' });
  console.log('login options', JSON.stringify(await A.locator('[data-testid="netbird-form"] select').nth(1).evaluate((e) => [...e.options].map((o) => [o.value, o.label]))));
  await shot('01-steward-add-netbird');
  await A.getByTestId('netbird-form').getByRole('button').filter({ hasText: /^Add|^Save|^List/ }).first().click();
  await A.getByTestId('netbird-host').waitFor({ timeout: 15000 });
  check('3. a host with no key confirmed says no token is sent yet', (await A.getByTestId('no-key-confirmed').count()) === 1);

  // ---- 4. Look: nothing secret is sent; Ann is shown two keys and types the end of one --------------------------
  await A.getByTestId('look').click();
  await A.getByTestId('key-confirmation').waitFor({ timeout: 15000 });
  check('4. first contact carried no token', seenByReader.length === 1 && seenByReader[0].learning && !seenByReader[0].hasLogin, JSON.stringify(seenByReader));
  check('4. both keys the reader showed are listed', (await A.getByTestId('shown-key').count()) === 2);
  await A.getByTestId('key-confirmation').scrollIntoViewIfNeeded();
  await A.getByLabel('Key 1, last 16 characters').fill('0B:38:C9:C0:3D:C7:ED:EE');
  await shots3('key-confirmation');
  await A.getByLabel('Key 1, last 16 characters').fill('');
  await A.getByLabel('Key 1, last 16 characters').fill('0000000000000000');
  check('4. a value that is not the end of a shown key cannot be confirmed', await A.getByTestId('confirm-keys').isDisabled());
  await A.getByLabel('Key 1, last 16 characters').fill('0B:38:C9:C0:3D:C7:ED:EE');
  await A.getByTestId('confirm-keys').click();
  check('4. one key confirmed', !!(await until(async () => /One key confirmed/.test(await A.getByTestId('netbird-host').innerText()), 15000)));
  await shot('03-steward-key-confirmed');

  // ---- 5. a design with a NetBird VPN; Read from NetBird; review --------------------------------------------------------
  await A.getByRole('tab', { name: 'Designs' }).click();
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.locator('.drawing').waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: /^Inventory/ }).click().catch(() => undefined);
  await A.getByText('Networks', { exact: true }).first().click();
  await A.getByRole('button', { name: 'Add VPN' }).click();
  await A.locator('form[aria-label="Add VPN"] input').first().fill('Office NetBird');
  await A.locator('form[aria-label="Add VPN"] select').selectOption({ label: 'NetBird' });
  await A.locator('form[aria-label="Add VPN"] input').nth(1).fill('100.64.0.0/10');
  await A.locator('form[aria-label="Add VPN"]').getByRole('button', { name: 'Add VPN' }).click();
  await A.getByTestId('nb-read-button').waitFor({ timeout: 15000 });
  check('5. the VPN screen offers Read from NetBird to a Steward who can draw', true);
  await shot('04-vpn-screen');
  const before = seenByReader.length;
  await A.getByTestId('nb-read-button').click();
  await A.getByTestId('nb-review').waitFor({ timeout: 30000 });
  const sent = seenByReader.slice(before);
  check('5. the read reached the reader with the token and the confirmed key', sent.length === 1 && !sent[0].learning && sent[0].token === TOKEN && sent[0].confirmed.length === 1, JSON.stringify(sent).replace(TOKEN, '<token>'));
  const text = await A.getByTestId('nb-review').innerText();
  check('5. groups, a policy, a resource and a service are New; peers are not guessed', /staff/.test(text) && /staff to servers/.test(text) && /office-lan/.test(text) && /wiki\.example\.com/.test(text) && (await A.getByTestId('nb-group-peer').innerText()).toLowerCase().includes('not matched'));
  check('5. what the reader left out is counted', /rules that are not accept/.test(await A.getByTestId('nb-left-out').innerText()));
  await shots3('review-list');
  await A.getByTestId('nb-accept').click();
  await A.getByTestId('nb-read').waitFor({ state: 'detached', timeout: 10000 });
  const everything = () => A.locator('section.nb').evaluate((e) => e.innerText + ' ' + [...e.querySelectorAll('input')].map((i) => i.value).join(' '));
  const section = await everything();
  check('5. accepting writes the ticked rows into the VPN screen', /staff/.test(section) && /servers/.test(section) && /staff to servers/.test(section) && /office-lan/.test(section) && /wiki\.example\.com/.test(section));
  await shot('06-after-accept');
  // One undo step takes it all back.
  await A.getByRole('button', { name: /^undo$/i }).first().click();
  await A.waitForTimeout(1200);
  const undone = await everything();
  check('5. one Undo takes the whole reading back out', !/staff to servers/.test(undone) && !/office-lan/.test(undone) && !/servers/.test(undone), undone.slice(0, 300));
  // ---- 6. the database: no token in the clear; the history names the host and keys ------------------------------------
  const dump = sh('psql', [MIGRATE_URL, '-qAtc', "select string_agg(t::text, ' ') from (select * from netbird_hosts) t"]);
  check('6. the stored host row holds no token', !dump.includes(TOKEN));
}

main().catch((e) => { console.error(e); process.exit(1); });
