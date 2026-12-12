// Drives notices by mail (ADR-0106) on the REAL built client against the REAL server: Ann opens a
// mail's `#account-mail` link, signs in and lands on Your account › Mail, chooses Daily for one
// kind (and the digest hour wakes), asks for another address and sees it waiting for its link,
// then turns titles out of notices on Steward › Mail. Screenshots light, dark and phone width.
//
//   node scripts/drive-mail-notices.mjs
//
// Needs what drive-people.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test`/`fathom_app`
// roles, a built client (`cd client && npm run build`), the fathom-server binary (`cargo build -p
// fathom-server --locked`) and Playwright's Chromium. **It resets the fathom_test schema** (or FATHOM_DRIVE_DB's), so do
// not run it beside the test suite. The seed is drive-lib/seed_people.rs (Ann, with a key made in
// her own browser), copied under crates/fathom-server/tests for the run and deleted.
//
// Screenshots: FATHOM_SHOTS (default /mnt/project-files/briefs/r141/). The server is killed BY
// PORT, never by name.

import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createWriteStream, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails, waitForHttp } from './drive-lib/kit.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/briefs/mail-notices') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-mail-notices');
mkdirSync(SHOTS, { recursive: true });
mkdirSync(WORK, { recursive: true });

const PORT = await freePort();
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
const VIEWPORT = { width: 1280, height: 800 };

const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const log = createWriteStream(join(WORK, 'server.log'));
  serverProc.stdout.pipe(log);
  serverProc.stderr.pipe(log);
  const health = await waitForHttp(`${URL_}/health`);
  check('the real fathom-server answers GET /health', health.status === 200);
  const firstRun = await new Promise((res) => {
    spawn('node', [`${ROOT}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR, URL_], { stdio: 'inherit' }).on('exit', res);
  });
  check('the operator finished first run', firstRun === 0, `exit ${firstRun}`);
}

async function tall(page, height = 1250) {
  await page.setViewportSize({ width: 1280, height });
  await sleep(300);
}

async function main() {
  sh('psql', [MIGRATE_URL, '-qc', 'DROP SCHEMA IF EXISTS vault CASCADE; DROP SCHEMA public CASCADE; CREATE SCHEMA public;']);
  rmSync(MASTER_KEY, { force: true });
  rmSync(CHAIN_KEY, { force: true });
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    const ctx = await browser.newContext({ viewport: VIEWPORT, deviceScaleFactor: 2 });
    const pubkey = await makeBrowserKey(ctx, STEWARD_ADDRESS);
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

    // 1. A mail's "change what you get" link, opened before signing in.
    const A = await ctx.newPage();
    A.on('pageerror', (e) => console.log(`[pageerror] ${e}`));
    await A.goto(`${URL_}/#account-mail`, { waitUntil: 'domcontentloaded' });
    await A.locator('#signin-address').fill(seed.steward);
    await A.locator('#signin-password').fill(STEWARD_PASSWORD);
    await A.getByRole('button', { name: 'Sign in' }).click();
    await A.getByTestId('account-mail-choices').waitFor({ timeout: 20000 });
    check('N1. the #account-mail link opens Your account at Mail after sign-in', true);
    check('N1. the link is gone from the address bar', !(await A.evaluate(() => window.location.hash)).includes('account'));
    const where = (await A.getByTestId('account-mail-address').innerText()).replace(/\s+/g, ' ');
    check('N1. notices go to the sign-in, said so', where.includes(STEWARD_ADDRESS) && where.includes('your sign-in'), where);
    await tall(A);
    await A.getByTestId('account-mail').scrollIntoViewIfNeeded();
    await A.screenshot({ path: `${SHOTS}notices-account-mail.png` });

    // 2. "Work assigned to you" comes at once by default; Daily instead, and the digest an hour later.
    const assigned = A.getByRole('radiogroup', { name: 'Work assigned to you' });
    check('N2. assigned comes at once by default, done in the daily digest', (await assigned.locator('input[value="now"]').isChecked()) && (await A.getByRole('radiogroup', { name: 'Your work is done' }).locator('input[value="digest"]').isChecked()));
    await assigned.locator('input[value="digest"]').check();
    await A.getByText('Saved.').waitFor({ timeout: 10000 });
    const hour = A.locator('#account-mail-hour');
    await hour.selectOption('8');
    await A.getByText('Saved.').waitFor({ timeout: 10000 });
    check('N2. choosing Daily and an hour each save', (await hour.inputValue()) === '8');
    await A.reload({ waitUntil: 'domcontentloaded' });

    // 3. Another address: a link goes there first.
    await A.goto(`${URL_}/#account-mail`, { waitUntil: 'domcontentloaded' });
    await A.getByTestId('account-mail-choices').waitFor({ timeout: 20000 });
    const kept = await A.getByRole('radiogroup', { name: 'Work assigned to you' }).locator('input[value="digest"]').isChecked();
    check('N3. the choice and the hour are kept by the server', kept && (await A.locator('#account-mail-hour').inputValue()) === '8');
    await A.locator('#account-mail-new').fill('ann.ops@northwind.example');
    await A.getByRole('button', { name: 'Mail a link' }).click();
    await A.getByTestId('account-mail-pending').waitFor({ timeout: 10000 });
    const pending = (await A.getByTestId('account-mail-pending').innerText()).replace(/\s+/g, ' ');
    check('N3. the new address waits for its link; notices still go to the sign-in', pending.includes('ann.ops@northwind.example') && (await A.getByTestId('account-mail-address').innerText()).includes(STEWARD_ADDRESS), pending);
    await A.getByTestId('account-mail').scrollIntoViewIfNeeded();
    await A.screenshot({ path: `${SHOTS}notices-account-mail-pending.png` });
    await A.locator('#account-mail-new').fill('ann.ops2@northwind.example');
    await A.getByRole('button', { name: 'Mail a link' }).click();
    const again = A.locator('[data-testid="account-mail"] .signin__refusal');
    await again.waitFor({ timeout: 10000 });
    check('N3. a second link within the minute is refused, in words', (await again.innerText()).length > 10, await again.innerText());

    // 4. Dark and phone width.
    await A.emulateMedia({ colorScheme: 'dark' });
    await A.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
    await sleep(300);
    await A.getByTestId('account-mail').scrollIntoViewIfNeeded();
    await A.screenshot({ path: `${SHOTS}notices-account-mail-dark.png` });
    await A.evaluate(() => document.documentElement.removeAttribute('data-theme'));
    await A.emulateMedia({ colorScheme: 'light' });
    await A.setViewportSize({ width: 390, height: 1800 });
    await sleep(400);
    await A.getByTestId('account-mail').scrollIntoViewIfNeeded();
    await A.screenshot({ path: `${SHOTS}notices-account-mail-phone.png` });
    await A.setViewportSize(VIEWPORT);

    // 5. Steward › Mail: the notices listed, and titles switched off.
    await A.goto(`${URL_}/#work`, { waitUntil: 'domcontentloaded' });
    await A.reload({ waitUntil: 'domcontentloaded' });
    const workTab = A.getByRole('tab', { name: 'Work', exact: true }).first();
    await workTab.waitFor({ timeout: 20000 });
    await sleep(800);
    check('N4. a notice\'s #work link opens Home on the Work tab', (await workTab.getAttribute('aria-selected')) === 'true');
    await A.getByRole('tab', { name: 'Steward' }).click();
    await A.locator('.org-rail__item', { hasText: 'Mail' }).click();
    await A.getByTestId('steward-mail').waitFor({ timeout: 15000 });
    const titles = A.getByTestId('steward-mail-titles');
    check('N5. titles are in notices until a Steward turns them off', await titles.isChecked());
    await titles.uncheck();
    await A.getByText('the title is only in Fathom').waitFor({ timeout: 10000 });
    await A.goto(`${URL_}/#steward/mail`, { waitUntil: 'domcontentloaded' });
    await A.getByTestId('steward-mail').waitFor({ timeout: 20000 });
    check('N5. the switch is kept by the server', !(await A.getByTestId('steward-mail-titles').isChecked()));
    await tall(A, 1150);
    await A.screenshot({ path: `${SHOTS}notices-steward-mail.png` });
  } finally {
    await browser.close();
    if (serverProc) serverProc.kill();
    try { sh('fuser', ['-k', `${PORT}/tcp`]); } catch {}
  }
  if (fails.length > 0) process.exit(1);
}

await main();
