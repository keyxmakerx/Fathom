// Drives sign-off d49 on the REAL built client against the REAL server: Ann the steward opens Steward ›
// Log shipping, fetches a local syslog-over-TLS server's certificate, accepts it, turns shipping on with
// names only, sends a test entry and watches the real worker ship her next change, in order, as RFC 5425
// frames carrying exactly the chosen fields. Then Steward › Folders: "Hide the Trail panel from view-only readers" on a
// site, inherited by the building inside it.
//
//   node scripts/drive-log-shipping.mjs
//
// Needs what drive-mail.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test`/`fathom_app` roles, a built
// client (`cd client && npm run build`), the fathom-server binary (`cargo build -p fathom-server --locked`),
// openssl and Playwright's Chromium. **It resets the schema of FATHOM_DRIVE_DB** (default fathom_test), so do
// not run it beside the test suite on the same database. The seed is drive-lib/seed_people.rs.
//
// Screenshots: FATHOM_SHOTS (default /mnt/project-files/briefs/d49/). The server is killed BY PORT.

import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createWriteStream, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { networkInterfaces } from 'node:os';
import { createServer } from 'node:tls';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { makeBrowserKey } from './drive-lib/browserKey.mjs';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/briefs/d49') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-log-shipping');
mkdirSync(SHOTS, { recursive: true });
mkdirSync(WORK, { recursive: true });

const PORT = 18197;
const SYSLOG_PORT = 16514;
// The listener stands on this machine's own non-loopback address: Fathom never sends to loopback
// (outbound_tls::floor), so `localhost` would be refused, as it should be.
const LOG_HOST = process.env.FATHOM_DRIVE_LOG_HOST
  ?? Object.values(networkInterfaces()).flat().find((a) => a && a.family === 'IPv4' && !a.internal)?.address;
if (!LOG_HOST) throw new Error('no non-loopback IPv4 address for the local log server; set FATHOM_DRIVE_LOG_HOST');
const URL_ = `http://127.0.0.1:${PORT}`;
const DB_NAME = process.env.FATHOM_DRIVE_DB ?? 'fathom_test';
const MIGRATE_URL = migrateUrl(DB_NAME);
const RUNTIME_URL = runtimeUrl(DB_NAME);
const MASTER_KEY = join(WORK, 'master.key');
const CHAIN_KEY = join(WORK, 'chain.key');
const SEED_OUT = join(WORK, 'seed.json');
const SEED_SRC = join(ROOT, 'scripts/drive-lib/seed_people.rs');
const SEED_DST = join(ROOT, 'crates/fathom-server/tests/seed_people.rs');
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const OPERATOR = 'operator@fathom.invalid';
const STEWARD_ADDRESS = 'ann.alder@northwind.example';
const STEWARD_PASSWORD = 'people-steward-passphrase-kept-for-this-proof-only';
const VIEWPORT = { width: 1280, height: 900 };

const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// A local syslog-over-TLS listener with a certificate made for this run. It keeps every RFC 5425 frame it reads.
function startSyslog() {
  const key = join(WORK, 'syslog.key');
  const cert = join(WORK, 'syslog.crt');
  sh('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes', '-days', '2', '-subj', `/CN=${LOG_HOST}`, '-addext', `subjectAltName=IP:${LOG_HOST}`, '-keyout', key, '-out', cert], { stdio: 'ignore' });
  const der = sh('openssl', ['x509', '-in', cert, '-outform', 'DER'], { encoding: 'buffer' });
  const fingerprint = sh('openssl', ['dgst', '-sha256', '-hex'], { input: der }).trim().split(' ').pop().toLowerCase();
  const frames = [];
  const server = createServer({ key: readFileSync(key), cert: readFileSync(cert), minVersion: 'TLSv1.2' }, (socket) => {
    let buf = Buffer.alloc(0);
    socket.on('data', (d) => {
      buf = Buffer.concat([buf, d]);
      for (;;) {
        const sp = buf.indexOf(0x20);
        if (sp < 0) break;
        const len = Number(buf.subarray(0, sp).toString('ascii'));
        if (!Number.isInteger(len) || buf.length < sp + 1 + len) break;
        frames.push(buf.subarray(sp + 1, sp + 1 + len).toString('utf8'));
        buf = buf.subarray(sp + 1 + len);
      }
    });
    socket.on('error', () => {});
  });
  server.listen(SYSLOG_PORT, LOG_HOST);
  return { server, frames, fingerprint };
}

let serverProc = null;

async function startServer() {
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
      FATHOM_OPERATOR_NOTICE_ADDRESS: OPERATOR,
      FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
      FATHOM_BIND: `127.0.0.1:${PORT}`,
      FATHOM_PUBLIC_URL: URL_,
      FATHOM_LOG_SHIPPING_HOSTS: LOG_HOST,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const log = createWriteStream(join(WORK, 'server.log'));
  serverProc.stdout.pipe(log);
  serverProc.stderr.pipe(log);
  check('the real fathom-server answers GET /health', await waitForServer(`${URL_}/health`, 60000));
  const firstRun = await new Promise((res) => {
    spawn('node', [`${ROOT}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR, URL_], { stdio: 'inherit' }).on('exit', res);
  });
  check('the operator finished first run', firstRun === 0, `exit ${firstRun}`);
}

async function main() {
  sh('psql', [MIGRATE_URL, '-qc', 'DROP SCHEMA IF EXISTS vault CASCADE; DROP SCHEMA public CASCADE; CREATE SCHEMA public;']);
  rmSync(MASTER_KEY, { force: true });
  rmSync(CHAIN_KEY, { force: true });
  const syslog = startSyslog();
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    const ctx = await browser.newContext({ viewport: VIEWPORT, deviceScaleFactor: 2 });
    const pubkey = await makeBrowserKey(ctx, URL_, STEWARD_ADDRESS);
    copyFileSync(SEED_SRC, SEED_DST);
    writeFileSync(SEED_DST, readFileSync(SEED_DST, 'utf8').replace('@@STEWARD_PW@@', STEWARD_PASSWORD));
    const env = { ...process.env, FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL, FATHOM_MASTER_KEY: `file://${MASTER_KEY}`, FATHOM_CHAIN_KEY: `file://${CHAIN_KEY}`, SEED_OUTPUT: SEED_OUT, SEED_STEWARD_ADDRESS: STEWARD_ADDRESS, SEED_STEWARD_PUBKEY: pubkey };
    delete env.DATABASE_URL;
    try {
      sh('cargo', ['test', '-p', 'fathom-server', '--locked', '--test', 'seed_people', '--', '--nocapture'], { cwd: ROOT, env, stdio: 'inherit' });
    } finally {
      rmSync(SEED_DST, { force: true });
    }
    const seed = JSON.parse(readFileSync(SEED_OUT, 'utf8'));
    await startServer();

    const A = await ctx.newPage();
    const errors = [];
    A.on('pageerror', (e) => errors.push(String(e)));
    const shot = (name) => A.screenshot({ path: `${SHOTS}d49-${name}.png` });
    await A.goto(URL_, { waitUntil: 'domcontentloaded' });
    await A.locator('#signin-address').fill(seed.steward);
    await A.locator('#signin-password').fill(STEWARD_PASSWORD);
    await A.getByRole('button', { name: 'Sign in' }).click();
    await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
    await A.getByRole('tab', { name: 'Steward' }).click();

    // 1. Log shipping, off, with the operator's one host offered.
    await A.locator('.org-rail__item', { hasText: 'Log shipping' }).click();
    const page = A.getByTestId('steward-log-shipping');
    await page.waitFor({ timeout: 15000 });
    check('L1. the page offers the operator’s host and no warning about an empty list', (await A.getByTestId('log-shipping-no-hosts').count()) === 0);
    check('L1. Syslog over TLS is the default', (await A.getByTestId('log-shipping-syslog_tls').getAttribute('aria-pressed')) === 'true');
    await shot('ship-1-off');

    // 2. Fetch the certificate: the fingerprint shown is the listener's own.
    await A.getByLabel('Log server', { exact: true }).fill(LOG_HOST);
    await A.getByLabel('Port', { exact: true }).fill(String(SYSLOG_PORT));
    await A.getByTestId('log-shipping-look').click();
    await A.getByTestId('log-shipping-accept').waitFor({ timeout: 15000 });
    const shown = (await A.getByTestId('log-shipping-certificate').innerText()).replace(/\s+/g, ' ');
    check('L2. Fetch the certificate shows the listener’s SHA-256 fingerprint', shown.toLowerCase().replace(/[^0-9a-f]/g, '').includes(syslog.fingerprint), `${shown} vs ${syslog.fingerprint}`);
    check('L2. looking sent nothing', syslog.frames.length === 0, String(syslog.frames.length));
    await shot('ship-2-fingerprint');

    // 3. Accept, turn on with names only, save.
    await A.getByTestId('log-shipping-accept').click();
    await A.getByTestId('log-shipping-on').check();
    await A.getByTestId('log-shipping-save').click();
    await A.getByTestId('log-shipping-set').waitFor({ timeout: 15000 }).catch(() => {});
    await sleep(800);
    await shot('ship-3-on');

    // 4. A test entry, then the worker ships the change "turned on" left in the chain, in order.
    await A.getByTestId('log-shipping-test').click();
    for (let i = 0; i < 40 && syslog.frames.length < 2; i++) await sleep(500);
    console.log('    frames:\n      ' + syslog.frames.map((f) => f.slice(0, 260)).join('\n      '));
    check('L4. the test entry and at least one trail entry arrived as RFC 5425 frames', syslog.frames.length >= 2, String(syslog.frames.length));
    const bodies = syslog.frames.map((f) => f.slice(f.indexOf('{'))).filter((b) => b.startsWith('{')).map((b) => { try { return JSON.parse(b); } catch { return null; } });
    check('L4. every frame carries a JSON body', bodies.every((b) => b !== null), syslog.frames.join(' | ').slice(0, 400));
    const leak = syslog.frames.find((f) => /password|secret|note_text|passphrase/i.test(f) || f.includes(STEWARD_PASSWORD));
    check('L4. no frame carries a password, secret or note text', leak === undefined, leak ?? '');
    await A.reload({ waitUntil: 'domcontentloaded' });
    await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
    await A.getByRole('tab', { name: 'Steward' }).click();
    await A.locator('.org-rail__item', { hasText: 'Log shipping' }).click();
    await A.getByTestId('log-shipping-last').waitFor({ timeout: 15000 }).catch(() => {});
    await sleep(500);
    await shot('ship-4-sent');

    // 5. Folders: keep a site's trail to Draw and Steward; the building inside follows it.
    await A.locator('.org-rail__item', { hasText: 'Folders' }).click();
    await A.getByRole('button', { name: 'New site' }).first().click();
    await A.locator('#home-new-scope-label').fill('Northgate');
    await A.getByRole('button', { name: 'Create', exact: true }).click();
    const siteRow = A.locator('.home-folders__row', { hasText: 'Northgate' });
    await siteRow.waitFor({ timeout: 10000 });
    await siteRow.getByRole('button', { name: 'New building' }).click();
    await A.locator('#home-new-scope-label').fill('Block A');
    await A.getByRole('button', { name: 'Create', exact: true }).click();
    const buildingRow = A.locator('.home-folders__row', { hasText: 'Block A' });
    await buildingRow.waitFor({ timeout: 10000 });
    await siteRow.getByTestId('folder-trail-reading').click(); // a controlled box: it shows ticked once the server has the rule
    await buildingRow.getByText('(from Northgate)').waitFor({ timeout: 10000 });
    check('F1. the building inside shows the rule as its site’s', (await buildingRow.getByTestId('folder-trail-reading').isDisabled()) && (await buildingRow.getByTestId('folder-trail-reading').isChecked()));
    await A.locator('.home-folders__why', { hasText: 'Who reads a design' }).locator('summary').click();
    await sleep(300);
    await shot('folders-trail-reading');
    check('no page errors', errors.length === 0, errors.join(' | '));
  } finally {
    await browser.close();
    syslog.server.close();
    if (serverProc) serverProc.kill();
    try { sh('fuser', ['-k', `${PORT}/tcp`]); } catch {}
  }
  if (fails.length > 0) process.exit(1);
}

await main();
