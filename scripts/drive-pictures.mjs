// Drives Steward › Stored pictures (the count of pictures saved before the server cleaned them) on the REAL built
// client against the REAL server: Ann the steward opens it, counts a fresh organisation (no pictures, so the
// server answers zero), then sees the page with numbers in it. The numbers come from the count route stubbed, in two
// parts (the first says it stopped short and where to go on), so the page's own loop, its progress line and the
// result are shown, light and dark and at phone width. The real route's answers on real stored pictures are tested
// in tests/design_api.rs (`the_count_*`).
//
//   node scripts/drive-pictures.mjs
//
// Needs what drive-mail.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test`/`fathom_app` roles, a built client
// (`cd client && npm run build`), the fathom-server binary (`cargo build -p fathom-server --locked`) and Playwright's
// Chromium. **It resets the fathom_test schema**, so do not run it beside the test suite. Screenshots:
// FATHOM_SHOTS (default /mnt/project-files/briefs/photo-cleanup/). The server is killed BY PORT, never by name.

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
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/briefs/photo-cleanup') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-pictures');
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

async function openPictures(page) {
  await page.locator('.org-rail__item', { hasText: 'Stored pictures' }).click();
  await page.getByTestId('steward-pictures').waitFor({ timeout: 15000 });
}

const FOUND = {
  designs_checked: 21, designs_not_readable: 0, pictures: 120, with_metadata: 17, designs_with_metadata: 5,
  cannot_clean: 2, svg_text: 1, no_draw: 0, unreadable: 0, stopped_short: false, next_after: null,
};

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

    const A = await ctx.newPage();
    A.on('pageerror', (e) => console.log(`[pageerror] ${e}`));
    await A.goto(URL_, { waitUntil: 'domcontentloaded' });
    await A.locator('#signin-address').fill(seed.steward);
    await A.locator('#signin-password').fill(STEWARD_PASSWORD);
    await A.getByRole('button', { name: 'Sign in' }).click();
    await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
    await A.getByRole('tab', { name: 'Steward' }).click();

    // 1. The page, before anything is counted. The app scrolls inside its own pane: make the window tall.
    await A.setViewportSize({ width: 1280, height: 900 });
    await openPictures(A);
    check('P1. Stored pictures is in the Steward list, with no Not finished mark', (await A.locator('.org-rail__item', { hasText: 'Stored pictures' }).innerText()).trim() === 'Stored pictures');
    check('P1. it says it only looks', /nothing is changed or deleted/.test(await A.getByTestId('steward-pictures').innerText()));
    check('P1. nothing is counted until the button is pressed', (await A.getByTestId('steward-pictures-result').count()) === 0);
    await A.screenshot({ path: `${SHOTS}count-idle.png` });

    // 2. The real route, on an organisation with no stored pictures: a real answer of zero.
    await A.getByTestId('steward-pictures-count').click();
    await A.getByTestId('steward-pictures-result').waitFor({ timeout: 20000 });
    check('P2. the real server counts an organisation with no pictures and says so', /no stored pictures to look at/.test(await A.getByTestId('steward-pictures-headline').innerText()));
    await A.screenshot({ path: `${SHOTS}count-none.png` });

    // 3. Numbers (the route stubbed, in two parts): the first stops short and names where to go on.
    const asked = [];
    await A.route('**/organisations/*/pictures/count**', async (route) => {
      const path = new URL(route.request().url()).pathname;
      asked.push(path);
      if (!path.endsWith('/count')) {
        await sleep(1200);
        return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(FOUND) });
      }
      return route.fulfill({
        status: 200, contentType: 'application/json',
        body: JSON.stringify({ ...FOUND, designs_checked: 9, pictures: 51, with_metadata: 6, designs_with_metadata: 2, cannot_clean: 1, svg_text: 0, stopped_short: true, next_after: '01DESIGN9' }),
      });
    });
    await A.getByTestId('steward-pictures-count').click();
    await A.getByTestId('steward-pictures-progress').filter({ hasText: '9 designs looked at so far' }).waitFor({ timeout: 10000 });
    check('P3. while it counts, the page says how many designs it has looked at and the button is off', /9 designs looked at so far/.test(await A.getByTestId('steward-pictures-progress').innerText()) && (await A.getByTestId('steward-pictures-count').isDisabled()));
    await A.screenshot({ path: `${SHOTS}count-progress.png` });
    await A.getByTestId('steward-pictures-result').waitFor({ timeout: 20000 });
    check('P3. it asked again from the design the first answer named', asked.length === 2 && asked[1].endsWith('/count/01DESIGN9'), asked.join(' '));
    const said = await A.getByTestId('steward-pictures-headline').innerText();
    check('P3. the two answers are added up', /23 stored pictures in 7 designs still carry metadata/.test(said), said);
    check('P3. the pictures it cannot clean and the old SVG file are named', /3 pictures/.test(await A.getByTestId('steward-pictures-cannot').innerText()) && /1 file/.test(await A.getByTestId('steward-pictures-svg').innerText()));
    await A.screenshot({ path: `${SHOTS}count-found.png` });
    await A.emulateMedia({ colorScheme: 'dark' });
    await A.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
    await sleep(300);
    await A.screenshot({ path: `${SHOTS}count-found-dark.png` });
    await A.evaluate(() => document.documentElement.removeAttribute('data-theme'));
    await A.emulateMedia({ colorScheme: 'light' });
    await A.setViewportSize({ width: 390, height: 1500 });
    await sleep(400);
    await A.screenshot({ path: `${SHOTS}count-found-phone.png` });
  } finally {
    await browser.close();
    if (serverProc) serverProc.kill();
    try { sh('fuser', ['-k', `${PORT}/tcp`]); } catch {}
  }
  if (fails.length > 0) process.exit(1);
}

await main();
