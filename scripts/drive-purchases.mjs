// Drives the Purchases screens (ADR-0111) against the REAL server: the real fathom-server binary
// on local PostgreSQL, the real built client, a real headless Chromium.
//
//   node scripts/drive-purchases.mjs
//
// Ann, the Steward, finds three made-up purchases with slips and one started from a slip (the
// seed records them; recording a slip has no screen yet). In the browser she then: gives Rob
// Receive and a team Receive, each signed; makes a purchase with a new supplier, two priced lines,
// an order file and a slip photo; pastes a configuration line into a note, which the gate cleans;
// meets a PO number already used and a change made in a second window, losing nothing typed; joins
// the slip-started purchase to a supplier; closes, reopens and voids. Rob, who had no Purchases tab
// before the grant, then reads the same purchases: every answer the server sends his browser is
// kept and searched for a price, a total, a currency, a file kind and the order file's name. Tia
// has the tab through her team. Ann takes Rob's access away and his tab goes.
//
// Needs what drive-people.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and
// `fathom_app` roles (and the `postgres` superuser), a built client (`cd client && npm run
// build`), the fathom-server binary (`cargo build -p fathom-server --locked`) and Playwright's
// Chromium. The seed is drive-lib/seed_purchases.rs, copied under crates/fathom-server/tests for
// the run and deleted. FATHOM_DRIVE_DB names the database, which is emptied (default fathom_test).
//
// Screenshots: FATHOM_SHOTS (default docs/80-review/evidence/), at device scale 2.
// Only the server this run started is stopped, by its process.

import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createWriteStream, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails, waitForHttp, signIn as kitSignIn } from './drive-lib/kit.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? resolve(ROOT, 'docs/80-review/evidence')) + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-purchases');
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
const SEED_SRC = join(ROOT, 'scripts/drive-lib/seed_purchases.rs');
const SEED_DST = join(ROOT, 'crates/fathom-server/tests/seed_purchases.rs');
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const OPERATOR = 'operator@fathom.invalid';
const STEWARD = 'ann.alder@northwind.example';
const RECEIVER = 'rob.reece@northwind.example';
const TEAM_MEMBER = 'tia.tran@northwind.example';
const PASSWORD = 'people-steward-passphrase-kept-for-this-proof-only';

const DESK = { width: 1440, height: 1000 };
const PHONE = { width: 390, height: 844 };

const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });

let serverProc = null;
/** Every uncaught error any page raised. */
const errors = [];

async function main() {
  console.log(`==> resetting the ${DB_NAME} schema`);
  sh('psql', [MIGRATE_URL, '-qc', 'DROP SCHEMA IF EXISTS vault CASCADE; DROP SCHEMA public CASCADE; CREATE SCHEMA public;']);
  rmSync(MASTER_KEY, { force: true });
  rmSync(CHAIN_KEY, { force: true });

  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    const ctxA = await browser.newContext({ viewport: DESK, deviceScaleFactor: 2 });
    const pubkey = await makeBrowserKey(ctxA, STEWARD);

    console.log('==> seeding: Ann with the key her browser made, two members and four purchases');
    copyFileSync(SEED_SRC, SEED_DST);
    writeFileSync(SEED_DST, readFileSync(SEED_DST, 'utf8').replaceAll('@@STEWARD_PW@@', PASSWORD));
    const env = { ...process.env };
    delete env.DATABASE_URL;
    Object.assign(env, {
      FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL,
      FATHOM_MASTER_KEY: `file://${MASTER_KEY}`,
      FATHOM_CHAIN_KEY: `file://${CHAIN_KEY}`,
      SEED_OUTPUT: SEED_OUT,
      SEED_STEWARD_ADDRESS: STEWARD,
      SEED_STEWARD_PUBKEY: pubkey,
      SEED_RECEIVER_ADDRESS: RECEIVER,
      SEED_TEAM_ADDRESS: TEAM_MEMBER,
    });
    try {
      sh('cargo', ['test', '-p', 'fathom-server', '--locked', '--test', 'seed_purchases', '--', '--nocapture'], { cwd: ROOT, env, stdio: 'inherit' });
    } finally {
      rmSync(SEED_DST, { force: true });
    }
    await startServer();
    await runProof(browser, ctxA);
  } catch (error) {
    // What was on each screen when it stopped, for whoever reads the failure.
    const pages = browser.contexts().flatMap((c) => c.pages());
    for (const [i, page] of pages.entries()) await page.screenshot({ path: join(WORK, `stopped-${i}.png`), fullPage: true }).catch(() => {});
    console.log(`screens at the stop are in ${WORK}`);
    for (const e of errors) console.log('page error: ' + e.slice(0, 1500));
    throw error;
  } finally {
    await browser.close();
  }
}

/** A non-extractable P-256 key in the client's own key store, under `address`. */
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
  console.log('==> starting fathom-server on ' + URL_);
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
  if (firstRun !== 0) throw new Error('first run did not complete');
}

// ---- small helpers over the page --------------------------------------------------------------

const field = (scope, label) => scope.locator('.org-field', { has: scope.page().locator('.org-field__label', { hasText: label }) }).first();
const input = (scope, label) => field(scope, label).locator('input, select, textarea').first();
const text = async (locator) => (await locator.innerText()).replace(/\s+/g, ' ');

async function paste(locator, value) {
  await locator.focus();
  await locator.evaluate((el, v) => {
    const data = new DataTransfer();
    data.setData('text/plain', v);
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  }, value);
}

async function openPurchases(page) {
  await page.getByRole('tab', { name: 'Purchases' }).click();
  await page.getByTestId('purchase-list').locator('[data-testid=purchase-row], .empty-state').first().waitFor({ timeout: 15000 });
}

async function openPurchase(page, name) {
  await page.getByTestId('purchase-row').filter({ hasText: name }).locator('button').first().click();
  await page.getByTestId('purchase-page').locator('.purchase__facts').waitFor({ timeout: 15000 });
}

const back = (page) => page.getByRole('button', { name: 'Back' }).first().click();

/** The centre column, tall enough to hold the whole page, then as it was. */
async function shot(page, name, viewport = DESK) {
  await page.waitForTimeout(500);
  const height = await page.evaluate(() => {
    const centre = document.querySelector('.home__centre');
    const home = document.querySelector('.home');
    const over = (el) => (el ? el.scrollHeight - el.clientHeight : 0);
    return Math.max(over(centre), over(home), 0);
  });
  await page.setViewportSize({ width: viewport.width, height: viewport.height + height });
  await page.waitForTimeout(250);
  await page.screenshot({ path: `${SHOTS}2c-${name}.png` });
  await page.setViewportSize(viewport);
}

/** Light and dark at the desk, and the same at phone width. */
async function shots(page, name) {
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    await shot(page, `${name}-${scheme}`);
    await page.setViewportSize(PHONE);
    await shot(page, `${name}-phone-${scheme}`, PHONE);
    const wide = await page.evaluate(() => {
      const centre = document.querySelector('.home__centre');
      return Math.max(document.documentElement.scrollWidth - window.innerWidth, centre ? centre.scrollWidth - centre.clientWidth : 0);
    });
    check(`${name} at phone width does not scroll sideways (${scheme})`, wide <= 1, `${wide}px`);
    await page.setViewportSize(DESK);
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

const PDF = Buffer.from(
  '%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n',
);
/** A one-pixel PNG. */
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==', 'base64');

async function addFile(page, { name, mimeType, buffer, what, priced }) {
  const files = page.getByTestId('purchase-files');
  await files.getByRole('button', { name: /Add a file|Add a slip photo/ }).click();
  const form = page.getByTestId('file-add');
  const add = form.getByRole('button', { name: 'Add the file' });
  await form.locator('input[type=file]').setInputFiles({ name, mimeType, buffer });
  if (what) await form.getByLabel(what).check();
  if (priced !== undefined) {
    check(`${name}: nothing is chosen for "Does it show prices?", and the file cannot be added yet`,
      (await add.isDisabled()) && (await form.locator('input[name=purchase-file-priced]:checked').count()) === 0);
    await form.getByLabel(priced ? 'Yes' : 'No', { exact: true }).check();
  }
  await add.click();
  await form.waitFor({ state: 'detached', timeout: 15000 });
}

async function addLine(page, values) {
  await page.getByRole('button', { name: 'Add a line' }).click();
  const form = page.getByTestId('line-form');
  for (const [label, value] of values) {
    const control = input(form, label);
    if ((await control.evaluate((el) => el.tagName)) === 'SELECT') await control.selectOption(value);
    else await control.fill(value);
  }
  return form;
}

// ---- the proof --------------------------------------------------------------------------------

async function runProof(browser, ctxA) {
  const seed = JSON.parse(readFileSync(SEED_OUT, 'utf8'));
  const watch = (page) => {
    page.on('pageerror', (e) => errors.push(String(e.stack ?? e)));
    return page;
  };
  const signIn = (page, address) => kitSignIn(page, URL_, address, PASSWORD);

  // ---- Rob before any grant: no tab, and no word of Purchases --------------------------------
  const ctxR = await browser.newContext({ viewport: DESK, deviceScaleFactor: 2 });
  let R = watch(await ctxR.newPage());
  await signIn(R, seed.receiver);
  await R.locator('.home-tabs').waitFor();
  await R.waitForTimeout(1500);
  check('before any grant Rob has no Purchases tab and the page never says the word',
    (await R.getByRole('tab', { name: 'Purchases' }).count()) === 0 && !/purchase/i.test(await R.locator('body').innerText()));
  await R.close();

  // ---- Ann's list ----------------------------------------------------------------------------
  const A = watch(await ctxA.newPage());
  await signIn(A, seed.steward);
  await A.getByRole('tab', { name: 'Purchases' }).waitFor({ timeout: 15000 });
  const tabs = (await A.locator('.home-tabs').getByRole('tab').allInnerTexts()).map((t) => t.trim().toUpperCase());
  check('Purchases sits after Work and before Passwords', tabs.indexOf('PURCHASES') === tabs.indexOf('WORK') + 1 && tabs.indexOf('PURCHASES') < tabs.indexOf('PASSWORDS'), tabs.join(', '));
  await openPurchases(A);
  const list = await text(A.getByTestId('purchase-list'));
  check('the list says what is owed, on its way, all here and arrived', /4 owed/.test(list) && /On its way/.test(list) && /All here/.test(list) && /Arrived/.test(list), list.slice(0, 300));
  check('a slip with no PO is No PO yet, and a PO due shows when', /No PO yet/.test(list) && /Due 29 Dec/.test(list));
  check('totals carry their currency and are exact', /8,420\.00 GBP/.test(list) && /1,150\.00 GBP/.test(list) && /640\.00 GBP/.test(list));

  // ---- a team, made and signed in Steward, then the grants -----------------------------------
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'Teams' }).click();
  await A.getByRole('button', { name: 'New team' }).click();
  await input(A.getByTestId('team-new'), /^Name$/).fill('Stores');
  await A.getByRole('button', { name: 'Sign and make the team' }).click();
  await A.getByTestId('team-page').waitFor({ timeout: 15000 });
  await A.getByTestId('team-add-member').locator('select').selectOption({ label: 'Tia Tran' });
  await A.getByTestId('team-add-member').getByRole('button', { name: 'Sign and add' }).click();
  await A.getByTestId('team-members').getByText('Tia Tran').waitFor({ timeout: 15000 });

  await openPurchases(A);
  await A.getByRole('button', { name: 'Who can see purchases' }).click();
  const access = A.getByTestId('purchase-access');
  const give = async (kind, who, level) => {
    await access.getByRole('button', { name: 'Give access' }).click();
    const form = A.getByTestId('grant-form');
    if (kind === 'team') await form.getByLabel('A team').check();
    await input(form, kind === 'team' ? /^Team$/ : /^Person$/).selectOption({ label: who });
    for (const l of level) await form.getByLabel(l, { exact: true }).check();
    if (kind === 'person') await shot(A, 'grant-form-light');
    await form.getByRole('button', { name: 'Sign and give access' }).click();
    await form.waitFor({ state: 'detached' });
    await A.getByTestId('grant-row').filter({ hasText: who }).waitFor({ timeout: 15000 });
  };
  await give('person', 'Rob Reece', ['Receive']);
  await give('team', 'Stores', []);
  const granted = await text(access);
  check('the server took both signatures, and both count', /Rob Reece/.test(granted) && /Stores/.test(granted) && !/does not count|Not covered/.test(granted), granted.slice(0, 400));
  await shots(A, 'access');
  await back(A);

  // ---- a new purchase ------------------------------------------------------------------------
  await A.getByRole('button', { name: '+ New purchase' }).click();
  const form = A.getByTestId('purchase-form');
  await input(form, /^Supplier$/).selectOption('new');
  await input(form, 'Supplier’s name').fill('Demo Optics');
  await input(form, /^PO number$/).fill('PO-2050');
  await input(form, /^Ordered$/).fill('2026-12-20');
  await input(form, /^Deliver to$/).fill('Head office store');
  await shot(A, 'purchase-form-light');
  await form.getByRole('button', { name: 'Add the purchase' }).click();
  await A.getByTestId('purchase-page').locator('.purchase__facts').waitFor({ timeout: 15000 });
  check('the new purchase opens on its own page', /PO-2050 · Demo Optics/.test(await text(A.getByTestId('purchase-page'))));

  let line = await addLine(A, [['Line number', '10'], ['Part number', 'QFX-DEMO-32'], ['Description', 'Core switch'], ['Ordered', '2'], ['Condition', 'new'], ['For use at', 'Branch A'], ['Price each', '9871.23'], ['Currency', 'gbp']]);
  // A pasted configuration line goes through the redaction gate before the box holds it.
  await paste(input(line, /^Note$/), 'enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0');
  await A.waitForFunction(() => (document.querySelector('[data-testid=line-form] textarea')?.value ?? '') !== '', null, { timeout: 20000 });
  const gated = await input(line, /^Note$/).inputValue();
  check('a secret pasted into a note does not reach the box', !gated.includes('hx5rVt7rPNoS4wqbXKX7m0'), gated);
  await input(line, /^Note$/).fill('Agreed £900 each');
  check('words receivers read that look like a price are pointed out', /This looks like a price/.test(await text(line)));
  await input(line, /^Note$/).fill('');
  await line.getByRole('button', { name: 'Add the line' }).click();
  await line.waitFor({ state: 'detached', timeout: 15000 });
  line = await addLine(A, [['Line number', '20'], ['Model', 'SFP-DEMO-LR'], ['Ordered', '4'], ['Price each', '4,567.89']]);
  check('a new line starts in the currency the others use', (await input(line, /^Currency$/).inputValue()) === 'GBP');
  await line.getByRole('button', { name: 'Add the line' }).click();
  await line.waitFor({ state: 'detached', timeout: 15000 });
  const priced = await text(A.getByTestId('purchase-page'));
  check('the lines show each price and the total for the line', /9,871\.23 GBP/.test(priced) && /19,742\.46 GBP/.test(priced) && /4,567\.89 GBP/.test(priced) && /18,271\.56 GBP/.test(priced), priced.slice(0, 500));

  await addFile(A, { name: 'PO-2050-order.pdf', mimeType: 'application/pdf', buffer: PDF, what: 'An order file' });
  await addFile(A, { name: 'slip-photo.png', mimeType: 'image/png', buffer: PNG, what: 'A packing slip', priced: false });
  await addFile(A, { name: 'slip-with-prices.png', mimeType: 'image/png', buffer: PNG, what: 'A packing slip', priced: true });
  const files = A.getByTestId('purchase-files');
  check('the files are listed, the PDF as Not checked', /PO-2050-order\.pdf · Not checked/.test(await text(files)) && /slip-photo\.png/.test(await text(files)));
  const [download] = await Promise.all([A.waitForEvent('download'), files.getByRole('button', { name: /PO-2050-order\.pdf/ }).click()]);
  check('the order file downloads as it was added', readFileSync(await download.path()).equals(PDF), download.suggestedFilename());

  await files.getByRole('button', { name: 'Change files' }).click();
  await files.locator('.purchase__file-row', { hasText: 'slip-with-prices' }).locator('select').selectOption('slip');
  const ask = A.getByTestId('purchase-confirm');
  check('showing a file to receivers asks first', /Show this file to receivers/.test(await text(ask)));
  await A.waitForTimeout(600);
  await A.screenshot({ path: `${SHOTS}2c-confirm-light.png`, animations: 'disabled' });
  await ask.getByRole('button', { name: 'Cancel' }).click();
  await files.locator('.purchase__file-row', { hasText: 'slip-with-prices' }).getByRole('button', { name: 'Delete for good' }).click();
  check('deleting for good asks first and says backups still hold it', /Backups made before still hold it/.test(await text(A.getByTestId('purchase-confirm'))));
  await A.getByTestId('purchase-confirm').getByRole('button', { name: 'Delete for good' }).click();
  await files.locator('.purchase__file-row', { hasText: /slip-with-prices.*deleted/ }).waitFor({ timeout: 15000 });
  await files.getByRole('button', { name: 'Done' }).click();

  // ---- a PO number already used --------------------------------------------------------------
  await back(A);
  await A.getByRole('button', { name: '+ New purchase' }).click();
  await input(form, /^Supplier$/).selectOption({ label: 'Demo Optics' });
  await input(form, /^PO number$/).fill('po 2050');
  await input(form, /^Reference$/).fill('typed before the clash');
  await form.getByRole('button', { name: 'Add the purchase' }).click();
  await form.getByRole('button', { name: 'Open it' }).waitFor({ timeout: 15000 });
  check('a PO number already used is named', /already on a purchase from Demo Optics/.test(await text(form)));
  await form.getByRole('button', { name: 'Open it' }).click();
  await A.getByTestId('purchase-page').locator('.purchase__facts').waitFor();
  await back(A);
  await A.getByRole('button', { name: '+ New purchase' }).click();
  check('after opening the other purchase, what was typed is still there', (await input(form, /^Reference$/).inputValue()) === 'typed before the clash');
  await form.getByRole('button', { name: 'Cancel' }).click();

  // ---- two windows ---------------------------------------------------------------------------
  await openPurchase(A, 'PO-2050');
  await A.getByRole('button', { name: 'Edit', exact: true }).click();
  await input(form, /^Reference$/).fill('typed in the first window');
  const B = watch(await ctxA.newPage());
  await signIn(B, seed.steward);
  await openPurchases(B);
  await openPurchase(B, 'PO-2050');
  await B.getByRole('button', { name: 'Edit', exact: true }).click();
  await input(B.getByTestId('purchase-form'), /^Supplier’s order number$/).fill('SO-DEMO-1');
  await B.getByTestId('purchase-form').getByRole('button', { name: 'Save', exact: true }).click();
  await B.getByTestId('purchase-page').locator('.purchase__facts').waitFor();
  await B.close();
  await form.getByRole('button', { name: 'Save', exact: true }).click();
  await form.getByRole('button', { name: 'Load it again' }).click();
  await form.getByText('Loaded again.').waitFor({ timeout: 15000 });
  check('a change made meanwhile is loaded and what was typed is kept',
    (await input(form, /^Reference$/).inputValue()) === 'typed in the first window' && (await input(form, /^Supplier’s order number$/).inputValue()) === 'SO-DEMO-1');
  await form.getByRole('button', { name: 'Save', exact: true }).click();
  await A.getByTestId('purchase-page').locator('.purchase__facts').waitFor();
  const both = await text(A.getByTestId('purchase-page'));
  check('both changes are on the purchase', /typed in the first window/.test(both) && /SO-DEMO-1/.test(both));

  // ---- close, reopen, void -------------------------------------------------------------------
  await A.getByRole('button', { name: 'Close this purchase' }).click();
  await A.getByTestId('purchase-confirm').getByRole('button', { name: 'Close it' }).click();
  await A.getByRole('button', { name: 'Open it again' }).waitFor({ timeout: 15000 });
  check('a closed purchase takes no new lines', (await A.getByRole('button', { name: 'Add a line' }).count()) === 0);
  await A.getByRole('button', { name: 'Open it again' }).click();
  await A.getByRole('button', { name: 'Add a line' }).waitFor({ timeout: 15000 });
  await back(A);

  // A second purchase to void, so the first stays for Rob.
  await A.getByRole('button', { name: '+ New purchase' }).click();
  await input(form, /^Supplier$/).selectOption({ label: 'Demo Optics' });
  await input(form, /^PO number$/).fill('PO-2051');
  await form.getByRole('button', { name: 'Add the purchase' }).click();
  await A.getByRole('button', { name: 'Void this purchase' }).click();
  await A.getByTestId('purchase-confirm').getByRole('button', { name: 'Void it' }).click();
  await A.getByTestId('purchase-page').locator('.purchase__standing', { hasText: 'Void' }).waitFor({ timeout: 15000 });
  await back(A);
  await A.getByRole('button', { name: /^Drafts/ }).click();
  check('a void purchase is under All only', (await A.getByTestId('purchase-row').filter({ hasText: 'PO-2051' }).count()) === 0);
  await A.getByRole('button', { name: /^All \d/ }).click();
  await A.getByTestId('purchase-row').filter({ hasText: 'PO-2051' }).waitFor();

  // ---- the slip-started purchase, joined to its supplier -------------------------------------
  await openPurchase(A, 'No PO yet');
  await A.getByRole('button', { name: 'Edit', exact: true }).click();
  await form.getByRole('button', { name: 'Add it as a supplier' }).click();
  await form.getByRole('button', { name: 'Save', exact: true }).click();
  await form.getByRole('button', { name: 'Use that supplier' }).click();
  await form.getByRole('button', { name: 'Save', exact: true }).click();
  await A.getByTestId('purchase-page').locator('.purchase__facts').waitFor();
  await A.getByRole('button', { name: /^Change line/ }).click();
  await input(A.getByTestId('line-form'), /^Ordered$/).fill('3');
  await A.getByTestId('line-form').getByRole('button', { name: 'Save the line' }).click();
  await A.getByTestId('line-form').waitFor({ state: 'detached' });
  check('joined to its supplier and given a quantity, it says 2 owed', /2 owed/.test(await text(A.getByTestId('purchase-page'))));
  await back(A);

  await shots(A, 'list');
  await openPurchase(A, 'PO-2041');
  await shots(A, 'purchase-edit');
  await A.getByRole('button', { name: /^Change line 20/ }).click();
  await shot(A, 'line-form-light');
  await A.getByTestId('line-form').getByRole('button', { name: 'Cancel' }).click();

  // ---- Rob, who can only receive -------------------------------------------------------------
  R = watch(await ctxR.newPage());
  const wire = [];
  R.on('response', async (response) => {
    if (!response.url().includes('/organisations/') || !response.url().includes('purchase')) return;
    const body = await response.body().catch(() => Buffer.alloc(0));
    wire.push({ url: response.url(), status: response.status(), body: body.toString('latin1') });
  });
  await signIn(R, seed.receiver);
  await openPurchases(R);
  const theirs = await text(R.getByTestId('purchase-list'));
  check('Rob’s list has no Total, no price, no way to add and no access button', !/total|GBP|New purchase|Who can see/i.test(theirs), theirs.slice(0, 300));
  await shots(R, 'list-receiver');
  const seen = [theirs];
  for (const name of ['PO-2050', 'PO-2041', 'PO-2029']) {
    await openPurchase(R, name);
    seen.push(await text(R.getByTestId('purchase-page')));
    if (name === 'PO-2050') {
      check('Rob sees the slip photo and not the order file or the priced one', seen.at(-1).includes('slip-photo.png') && !/\.pdf|with-prices|deleted/.test(seen.at(-1)), seen.at(-1).slice(-200));
      await addFile(R, { name: 'mine.png', mimeType: 'image/png', buffer: PNG, priced: true });
      await R.getByText('only people with Purchases access can open it').waitFor({ timeout: 15000 });
      await shot(R, 'file-receiver-light');
      await addFile(R, { name: 'mine-too.png', mimeType: 'image/png', buffer: PNG, priced: false });
      await R.getByTestId('purchase-files').getByRole('button', { name: /Slip photo/ }).waitFor({ timeout: 15000 });
      check('the server names Rob’s picture, and the one with prices is not listed to him', !/mine/.test(await text(R.getByTestId('purchase-files'))));
    }
    if (name === 'PO-2041') await shots(R, 'purchase-receiver');
    await back(R);
  }
  check('each purchase says Rob can receive on it', seen.slice(1).every((s) => s.includes('You can receive on this purchase. Prices are shown to people with Purchases access.')));
  check('nothing on Rob’s screens holds a price, a total or a currency', seen.every((s) => !/GBP|TOTAL|Total|EACH|Each|9,871|4,567|980\.00/.test(s)));
  const answers = wire.filter((w) => w.status === 200 && !/\/files\/[0-9A-Z]+$/.test(w.url));
  const leaks = [];
  for (const w of answers) {
    const found = w.body.match(/"(price|priceVersion|pricedBy|pricedAt|total|amount|currency|kind|revision)"|GBP|9871\.23|4567\.89|"980"|\.pdf|with-prices|slip_priced/g);
    if (found) leaks.push(`${w.url.split('/organisations/')[1]}: ${[...new Set(found)].join(' ')}`);
  }
  check('no answer on the wire to Rob holds a price, a total, a file kind or the order file', answers.length >= 6 && leaks.length === 0, `${answers.length} answers; ${leaks.join('; ')}`);
  check('Rob’s browser never asked for the grants', wire.every((w) => !w.url.includes('purchase-grants')));

  // ---- Tia, through her team -----------------------------------------------------------------
  const ctxT = await browser.newContext({ viewport: DESK, deviceScaleFactor: 2 });
  const T = watch(await ctxT.newPage());
  await signIn(T, seed.teamMember);
  await openPurchases(T);
  check('Tia has Purchases through her team, with no prices', !/GBP|Total/i.test(await text(T.getByTestId('purchase-list'))));
  await T.close();

  // ---- Rob's access taken away ---------------------------------------------------------------
  await back(A);
  await A.getByRole('button', { name: 'Who can see purchases' }).click();
  await A.getByTestId('grant-row').filter({ hasText: 'Rob Reece' }).getByRole('button', { name: 'Take away' }).click();
  await A.getByTestId('purchase-confirm').getByRole('button', { name: 'Sign and take away' }).click();
  await A.getByTestId('grant-row').filter({ hasText: /Rob Reece.*No access/ }).waitFor({ timeout: 15000 });
  await R.close();
  R = watch(await ctxR.newPage());
  await signIn(R, seed.receiver);
  await R.locator('.home-tabs').waitFor();
  await R.waitForTimeout(1500);
  check('with access taken away, Rob has no Purchases tab', (await R.getByRole('tab', { name: 'Purchases' }).count()) === 0);

  check('no page error', errors.length === 0, errors.join(' | '));
}

try {
  await main();
} catch (error) {
  console.error(error);
  fails.push('the drive stopped: ' + error.message);
} finally {
  rmSync(SEED_DST, { force: true });
  serverProc?.kill('SIGTERM');
}
console.log(fails.length === 0 ? '\nall checks passed' : `\n${fails.length} failed:\n  ${fails.join('\n  ')}`);
process.exit(fails.length === 0 ? 0 : 1);
