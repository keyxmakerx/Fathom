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
// has the tab through her team.
//
// Rob then receives, with Receive alone: part of an order, with a serial count that does not match,
// the question of which model is in the box, a photo, and a send whose answer is dropped on its way
// back and is sent again; a slip number already recorded; "Is it one of these?"; a purchase started
// from a slip; "Not on the box"; a form changed after a lost answer; a correction and a void of his
// own slips; a refusal and a change made meanwhile; and, at phone width, a line read with the
// camera (Chromium's fake one, shown a Code 128 barcode). Every page and answer is searched for a
// price. Ann corrects one of his slips onto a number already there. Rob pastes a supplier's rows,
// with prices, a licence key and a configuration line in them, looks at what it comes to and fills
// in the slip; on a phone too. He then corrects the counts and serials of that slip: Ann changes it
// while he types, a unit on it is claimed (written into the database, as no screen places one
// yet), and the ids of the units that stay are compared. Then Ann takes Rob's access away and his
// tab goes.
//
// Printing (step 3): Ann prints an order, on A4 and on Letter, at the desk and from a phone, and a draft and a
// void one. Rob, who has no order to print, prints a slip, and then one of 400 serials that runs to several
// pages. What prints is read from the print layout and from the PDF Chromium makes of it.
//
// Needs what drive-people.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and
// `fathom_app` roles (and the `postgres` superuser), a built client (`cd client && npm run
// build`), the fathom-server binary (`cargo build -p fathom-server --locked`) and Playwright's
// Chromium. The seed is drive-lib/seed_purchases.rs, copied under crates/fathom-server/tests for
// the run and deleted. FATHOM_DRIVE_DB names the database, which is emptied (default fathom_test).
//
// Screenshots: FATHOM_SHOTS (default docs/80-review/evidence/), at device scale 2.
// Only the server this run started is stopped, by its process.

import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { crc32, deflateSync } from 'node:zlib';
import { migrateUrl, runtimeUrl, superuserUrl } from './drive-lib/db.mjs';
import { check, fails, waitForHttp, signIn as kitSignIn } from './drive-lib/kit.mjs';
import { freePort } from './drive-lib/run.mjs';
import { A4_POINTS, LETTER_POINTS, printedPages } from './drive-lib/printed.mjs';
import { DESK, emptyDatabase, input, openPurchase, openPurchases, PHONE, runSeed, sh, startServer, tallShot, text } from './drive-lib/purchasesApp.mjs';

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
const SEED_DST = join(ROOT, 'crates/fathom-server/tests/seed_purchases.rs');
const STEWARD = 'ann.alder@northwind.example';
const RECEIVER = 'rob.reece@northwind.example';
const TEAM_MEMBER = 'tia.tran@northwind.example';
const PASSWORD = 'people-steward-passphrase-kept-for-this-proof-only';

let serverProc = null;
/** Every uncaught error any page raised. */
const errors = [];

async function main() {
  console.log(`==> resetting the ${DB_NAME} schema`);
  emptyDatabase(MIGRATE_URL, [MASTER_KEY, CHAIN_KEY]);

  const camera = join(WORK, 'camera.y4m');
  writeFileSync(camera, barcodeVideo());
  const browser = await chromium.launch({
    executablePath: CHROME,
    args: ['--no-sandbox', '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', `--use-file-for-fake-video-capture=${camera}`],
  });
  try {
    const ctxA = await browser.newContext({ viewport: DESK, deviceScaleFactor: 2 });
    const pubkey = await makeBrowserKey(ctxA, STEWARD);

    console.log('==> seeding: Ann with the key her browser made, two members and four purchases');
    runSeed({
      root: ROOT,
      name: 'seed_purchases',
      replace: { STEWARD_PW: PASSWORD },
      env: { SEED_STEWARD_ADDRESS: STEWARD, SEED_STEWARD_PUBKEY: pubkey, SEED_RECEIVER_ADDRESS: RECEIVER, SEED_TEAM_ADDRESS: TEAM_MEMBER },
      migrateUrl: MIGRATE_URL,
      masterKey: MASTER_KEY,
      chainKey: CHAIN_KEY,
      output: SEED_OUT,
    });
    await startServer({
      root: ROOT, serverBin: SERVER_BIN, port: PORT, runtimeUrl: RUNTIME_URL, migrateUrl: MIGRATE_URL,
      masterKey: MASTER_KEY, chainKey: CHAIN_KEY, log: join(WORK, 'server.log'), started: (proc) => (serverProc = proc),
    });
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

// Code 128 "SN-4300-0001", its modules as zxing-cpp 3.2.2's encoder writes them
// (client/src/engine/barcode.engine.test.ts).
const CODE128 =
  '110100100001101110100010111000110100110111001011101111010110001110110110011001011110111010011011100101110111101101100110011001101100111001101001100011101011';

/** A one-frame video of that barcode, for Chromium's fake camera. */
function barcodeVideo() {
  const [width, height, px] = [640, 480, 3];
  const left = Math.floor((width - CODE128.length * px) / 2);
  const luma = Buffer.alloc(width * height, 235);
  for (let y = 180; y < 300; y += 1) {
    for (let i = 0; i < CODE128.length * px; i += 1) if (CODE128[Math.floor(i / px)] === '1') luma[y * width + left + i] = 16;
  }
  const chroma = Buffer.alloc((width / 2) * (height / 2) * 2, 128);
  return Buffer.concat([Buffer.from(`YUV4MPEG2 W${width} H${height} F10:1 Ip A1:1 C420jpeg\nFRAME\n`), luma, chroma]);
}

/** A picture that looks like a packing slip: a page with grey lines on it. */
function slipPicture() {
  const [width, height] = [420, 320];
  const rows = Buffer.alloc((width + 1) * height, 250);
  const bar = (x, y, w) => {
    for (let j = y; j < y + 8; j += 1) rows.fill(150, j * (width + 1) + 1 + x, j * (width + 1) + 1 + x + w);
  };
  for (let y = 0; y < height; y += 1) rows[y * (width + 1)] = 0;
  for (const [x, y, w] of [[40, 40, 130], [280, 40, 100], [40, 66, 90], [40, 130, 340], [40, 160, 340], [40, 190, 290], [40, 220, 340], [40, 250, 200]]) bar(x, y, w);
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), body.length + 4);
    return out;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8; // eight bits a sample, grey
  return Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), chunk('IHDR', header), chunk('IDAT', deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}

// ---- small helpers over the page --------------------------------------------------------------

async function paste(locator, value) {
  await locator.focus();
  await locator.evaluate((el, v) => {
    const data = new DataTransfer();
    data.setData('text/plain', v);
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  }, value);
}

const back = (page) => page.getByRole('button', { name: 'Back' }).first().click();

const shot = (page, name, viewport = DESK) => tallShot(page, `${SHOTS}2c-${name}.png`, viewport);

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
  await printOrders(A);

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
  const onPurchases = seen.slice(1);
  await receiving(R, A, seen);
  await pasteTheLines(R, seen);
  await countsAndSerials(R, A, seen);
  await printSlips(R, seen);
  check('each purchase says Rob can receive on it', onPurchases.every((s) => s.includes('You can receive on this purchase. Prices are shown to people with Purchases access.')));
  check('nothing on Rob’s screens holds a price, a total or a currency', seen.every((s) => !/GBP|TOTAL|Total|EACH|Each|9,871|4,567|980\.00/.test(s)));
  const answers = wire.filter((w) => w.status === 200 && !/\/files\/[0-9A-Z]+$/.test(w.url));
  const leaks = [];
  for (const w of answers) {
    // An id is 26 random letters and digits, which can spell a currency.
    const found = w.body.replace(/\b[0-9A-HJKMNP-TV-Z]{26}\b/g, '').match(/"(price|priceVersion|pricedBy|pricedAt|total|amount|currency|kind|revision)"|GBP|9871\.23|4567\.89|"980"|\.pdf|with-prices|slip_priced/g);
    if (found) leaks.push(`${w.url.split('/organisations/')[1]}: ${[...new Set(found)].join(' ')}`);
  }
  check('no answer on the wire to Rob holds a price, a total, a file kind or the order file', answers.length >= 6 && leaks.length === 0, `${answers.length} answers; ${leaks.join('; ')}`);
  check('Rob’s browser never asked for the grants', wire.every((w) => !w.url.includes('purchase-grants')));
  await printPressedAgain(A);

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

/** What Rob does with Receive alone. `seen` collects every screen, to be searched for a price. */
async function receiving(R, A, seen) {
  // Every slip Rob's browser sends, and a switch that drops the next answer on its way back.
  const sent = [];
  let lose = 0;
  await R.route(/\/(purchases\/[0-9A-Z]+\/slips|purchase-slips)$/, async (route) => {
    sent.push(JSON.parse(route.request().postData()));
    if (lose === 0) return route.continue();
    lose -= 1;
    await route.fetch();
    return route.abort('failed');
  });

  const page = R.getByTestId('receive-page');
  const purchase = R.getByTestId('purchase-page');
  const send = R.locator('.receive__send');
  const problems = R.locator('.receive__problems');
  const look = async () => seen.push(await text(R.locator('.home__centre')));
  const onPage = async () => {
    await purchase.locator('.purchase__facts').waitFor({ timeout: 20000 });
  };
  const recorded = async () => {
    await R.locator('.receive-said').waitFor({ timeout: 20000 });
    await onPage();
    await look();
    return text(purchase);
  };
  const startReceive = async (name) => {
    await openPurchase(R, name);
    await R.getByRole('button', { name: 'Receive a slip' }).click();
    await page.locator('.receive__columns').waitFor({ timeout: 15000 });
  };
  const slipNumber = input(page, /^Slip number$/);
  const count = (of) => page.getByLabel(`This slip, ${of}`, { exact: true });
  const serials = (of) => page.getByLabel(`Serials on ${of}`, { exact: true });
  const photo = async (scope) => {
    await scope.getByTestId('slip-photo').locator('input[type=file]').setInputFiles({ name: 'slip-77311.png', mimeType: 'image/png', buffer: slipPicture() });
    await scope.getByTestId('slip-photo').getByText('Does it show prices?').waitFor();
  };

  // ---- part of an order ------------------------------------------------------------------------
  await startReceive('PO-2041');
  await slipNumber.fill('77311');
  await input(page, /^Shipped$/).fill('2026-12-20');
  await input(page, /^Received$/).fill('2026-12-22');
  await paste(input(page, /^Carrier$/), 'enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0');
  await R.waitForFunction(() => [...document.querySelectorAll('.receive__fields input')].some((i) => i.value.includes('<')), null, { timeout: 20000 });
  check('a secret pasted into the carrier does not reach the box', !(await input(page, /^Carrier$/).inputValue()).includes('hx5rVt7rPNoS4wqbXKX7m0'));
  await input(page, /^Carrier$/).fill('Example Freight');
  await count('line 10').fill('2');
  await paste(serials('line 10'), 'DEMO-SW-0201\nDEMO-SW-0202');
  await R.waitForFunction(() => (document.querySelector('textarea[aria-label="Serials on line 10"]')?.value ?? '').includes('0202'), null, { timeout: 20000 });
  await count('line 20').fill('2');
  await serials('line 20').fill('DEMO-SW-0301');
  check('a serial count short of the number received is warned about', /1 of 2/.test(await text(page)) && /1 more to add, or say it is not on the box/.test(await text(page)));
  const ask = page.locator('.receive-ask');
  check('a part number and a description naming two models asks which is in the box, with neither chosen',
    /Which one is in the box\?/.test(await text(ask)) && (await ask.locator('input:checked').count()) === 0);
  await send.click();
  check('it is not sent until the box is answered', /Say which model is in the box for line 20/.test(await text(problems)) && sent.length === 0);
  await ask.getByRole('radio', { name: /EX2300-24P, from the part number and the order/ }).check();
  await photo(page);
  check('nothing is chosen for "Does it show prices?" on the slip photo', (await page.locator('input[name=receive-priced]:checked').count()) === 0);
  await send.click();
  check('the photo’s question has to be answered', /Does it show prices/.test(await text(problems)) && sent.length === 0);
  await page.locator('input[name=receive-priced]').nth(1).check();
  check('what happens says what waits and what stays owed, and nothing about putting it anywhere',
    /4 items wait on PO-2041\. 0 stay owed|4 items wait on PO-2041\./.test(await text(R.getByTestId('what-happens'))) && (await page.getByText('Put them in').count()) === 0);
  await look();
  await shots(R, 'receive');

  // ---- the answer is lost, and it is sent again ------------------------------------------------
  lose = 1;
  await send.click();
  await page.getByText('No answer arrived').waitFor({ timeout: 20000 });
  check('a lost answer says so and offers to try again', (await send.innerText()).trim().toUpperCase() === 'TRY AGAIN');
  await shot(R, 'receive-lost-light');
  await R.getByRole('tab', { name: 'Designs' }).click();
  await R.getByRole('tab', { name: 'Purchases' }).click();
  await page.locator('.receive__columns').waitFor({ timeout: 15000 });
  check('after another tab the slip is still as typed', (await slipNumber.inputValue()) === '77311' && (await serials('line 20').count()) <= 1 && /Try again/i.test(await send.innerText()));
  await send.click();
  let after = await recorded();
  check('the second try sends the same receive id', sent.length === 2 && sent[0].receiveId === sent[1].receiveId, sent.map((x) => x.receiveId).join(' '));
  const times = (words, needle) => words.split(needle).length - 1;
  check('and the slip is there once', (await R.getByTestId('purchase-slip').filter({ hasText: 'Slip 77311' }).count()) === 1, after.slice(-300));
  check('the recorded slip is shown with its items', /DEMO-SW-0201, DEMO-SW-0202/.test(await text(R.getByTestId('slip-items'))));
  check('the photo went with it, under a name the server gave', /Slip photo/.test(await text(R.getByTestId('purchase-files'))) && times(after, 'slip-77311') === 0);
  await shot(R, 'receive-recorded-light');

  // ---- a slip number already recorded ----------------------------------------------------------
  await R.getByRole('button', { name: 'Receive a slip' }).click();
  await page.locator('.receive__columns').waitFor();
  await slipNumber.fill('77310');
  await page.getByRole('button', { name: 'An item not on the order' }).click();
  const item = page.getByTestId('receive-item');
  await input(item, /^Part number$/).fill('PSU-600-AC');
  await input(item, /^Description$/).fill('Power supply');
  await count('item 1').fill('1');
  await serials('item 1').fill('DEMO-PSU-0007');
  await send.click();
  const clash = page.getByTestId('slip-clash');
  await clash.waitFor({ timeout: 20000 });
  check('a slip number already recorded names the slip and who recorded it', /Slip 77310 from Example Supply is already recorded, by Ann Alder/.test(await text(clash)), await text(clash));
  check('without Edit there is no Record anyway', (await page.getByRole('button', { name: 'Record anyway' }).count()) === 0);
  await look();
  await shot(R, 'receive-clash-light');
  await clash.getByRole('button', { name: 'Open it' }).click();
  await onPage();
  await R.getByTestId('slip-items').getByText('DEMO-PO-2041-10-00').waitFor({ timeout: 15000 });
  await look();
  const theirSlip = R.getByTestId('purchase-slip').filter({ hasText: 'Slip 77310' });
  check('someone else’s slip can be looked at, not corrected or voided', (await theirSlip.getByRole('button', { name: /Number and dates|Void/ }).count()) === 0);
  await R.getByTestId('slip-resume').getByRole('button', { name: 'Go back to it' }).click();
  await page.locator('.receive__columns').waitFor();
  check('after looking, what was typed is still there', (await slipNumber.inputValue()) === '77310' && (await serials('item 1').inputValue()) === 'DEMO-PSU-0007');
  await slipNumber.fill('77312');
  await send.click();
  after = await recorded();
  check('after a refusal the changed slip is recorded, under the same receive id', sent.at(-1).receiveId === sent.at(-2).receiveId && /Slip 77312/.test(after));
  check('the item not on the order is a line of its own', /PSU-600-AC/.test(after));
  await back(R);

  // ---- "Is it one of these?", on a purchase started from a slip --------------------------------
  await R.getByRole('button', { name: 'Start from a slip' }).click();
  await page.locator('.receive__columns').waitFor();
  await input(page, /^Supplier, as on the slip$/).fill('Other Supply');
  await slipNumber.fill('77310');
  await input(item, /^Description$/).fill('Patch panel');
  await count('item 1').fill('1');
  await shots(R, 'receive-start');
  await send.click();
  const question = page.getByTestId('slip-question');
  await question.waitFor({ timeout: 20000 });
  check('the same number under another supplier is asked about', /Is it one of these\?/.test(await text(question)) && /Slip 77310 from Example Supply/.test(await text(question)), await text(question));
  await look();
  await shot(R, 'receive-question-light');
  await question.getByRole('button', { name: 'Open it' }).click();
  await onPage();
  await R.getByTestId('slip-resume').getByRole('button', { name: 'Go back to it' }).click();
  await question.getByRole('button', { name: 'No, record this one' }).click();
  after = await recorded();
  check('saying it is none of them starts the purchase', /No PO yet · Other Supply/.test(after), after.slice(0, 200));
  check('a receiver is asked for no price on any of it', (await R.locator('input[aria-label*="rice"], input[aria-label*="urrency"]').count()) === 0);
  await back(R);

  // ---- "Not on the box", and a form changed after a lost answer --------------------------------
  await R.getByRole('button', { name: 'Start from a slip' }).click();
  await page.locator('.receive__columns').waitFor();
  await input(page, /^Supplier, as on the slip$/).fill('Example Supply');
  await send.click();
  check('a slip with no number has to be said to have none', /tick "Not on the box"/.test(await text(problems)));
  await page.getByLabel('Not on the box', { exact: true }).check();
  await input(item, /^Part number$/).fill('SFP-10G-SR');
  await count('item 1').fill('2');
  await item.getByLabel('No serial on the other boxes').check();
  check('boxes said to have no serial are not warned about', (await item.getByLabel('No serial on the other boxes').isChecked()) && !/more to add/.test(await text(item)), await text(item));
  await send.click();
  await question.waitFor({ timeout: 20000 });
  lose = 1;
  await question.getByRole('button', { name: 'No, record this one' }).click();
  await page.getByText('No answer arrived').waitFor({ timeout: 20000 });
  await count('item 1').fill('3');
  await send.click();
  const earlier = page.getByTestId('slip-earlier');
  await earlier.waitFor({ timeout: 20000 });
  check('a form changed after a lost answer finds the first try recorded and sends no more', /Your first try was recorded/.test(await text(earlier)) && (await send.count()) === 0);
  const mine = sent.slice(-3);
  check('all three sends had one receive id', new Set(mine.map((x) => x.receiveId)).size === 1 && mine.map((x) => x.units.length).join() === '2,3,2', mine.map((x) => x.units.length).join());
  await look();
  await shot(R, 'receive-earlier-light');
  await earlier.getByRole('button', { name: 'Open the recorded slip' }).click();
  after = await recorded();
  check('the slip recorded is the first try’s, once, with no number', /Slip with no number/.test(after) && /2 items/.test(after) && (await R.getByTestId('purchase-slip').count()) === 1);

  // ---- correcting and voiding his own slip -----------------------------------------------------
  const own = R.getByTestId('purchase-slip');
  await own.getByRole('button', { name: /^Number and dates/ }).click();
  const fix = R.getByTestId('slip-correct');
  await fix.getByLabel('Not on the box').uncheck();
  await input(fix, /^Slip number$/).fill('PS-104');
  await input(fix, /^Carrier$/).fill('Example Freight');
  await shots(R, 'receive-correct');
  await fix.getByRole('button', { name: 'Save the slip' }).click();
  await fix.waitFor({ state: 'detached', timeout: 15000 });
  check('a slip’s number and carrier are corrected', /Slip PS-104/.test(await text(own)) && /Example Freight/.test(await text(own)));
  await own.getByRole('button', { name: /^Void/ }).click();
  const confirm = R.getByTestId('purchase-confirm');
  check('voiding a slip asks first', /Its items are owed again/.test(await text(confirm)));
  seen.push(await text(confirm));
  await confirm.getByRole('button', { name: 'Void the slip' }).click();
  await own.getByText('void', { exact: true }).waitFor({ timeout: 15000 });
  check('a voided slip offers nothing more', (await own.getByRole('button', { name: /Number and dates|Void/ }).count()) === 0);
  await look();
  await back(R);

  // ---- a refusal, and a change made meanwhile --------------------------------------------------
  await startReceive('PO-2050');
  await slipNumber.fill('88001');
  await count('line 10').fill('1');
  await back(A);
  await openPurchase(A, 'PO-2050');
  await A.getByRole('button', { name: 'Close this purchase' }).click();
  await A.getByTestId('purchase-confirm').getByRole('button', { name: 'Close it' }).click();
  await A.getByRole('button', { name: 'Open it again' }).waitFor({ timeout: 15000 });
  await send.click();
  await page.getByText('This purchase is closed.').waitFor({ timeout: 20000 });
  check('the server’s refusal is shown in its words, with the slip kept', (await count('line 10').inputValue()) === '1');
  await A.getByRole('button', { name: 'Open it again' }).click();
  await A.getByRole('button', { name: 'Add a line' }).waitFor({ timeout: 15000 });
  await send.click();
  await page.getByText('Someone else changed this purchase, so nothing was recorded.').waitFor({ timeout: 20000 });
  await R.waitForTimeout(1000);
  await send.click();
  after = await recorded();
  check('after loading it again the same slip is recorded', /Slip 88001/.test(after) && new Set(sent.slice(-3).map((x) => x.receiveId)).size === 1);
  await back(R);

  // ---- the phone -------------------------------------------------------------------------------
  await R.setViewportSize(PHONE);
  await startReceive('PO-2038');
  await slipNumber.fill('77400');
  await count('line 10').fill('2');
  const line = page.getByTestId('receive-line');
  await line.getByRole('button', { name: 'Scan', exact: true }).click();
  const sheet = R.locator('.phone-scan');
  const scan = R.getByTestId('receive-scan');
  await scan.getByText('SN-4300-0001').waitFor({ timeout: 30000 });
  check('the camera reads a serial into the line', /1 of 2 serials read/.test(await text(R.getByTestId('scan-progress'))), await text(R.getByTestId('scan-progress')));
  const sheetShot = async (name) => {
    const extra = await sheet.evaluate((el) => Math.max(0, el.scrollHeight - el.clientHeight));
    await R.setViewportSize({ width: PHONE.width, height: PHONE.height + extra });
    await R.waitForTimeout(600);
    for (const scheme of ['light', 'dark']) {
      await R.emulateMedia({ colorScheme: scheme });
      await R.screenshot({ path: `${SHOTS}2c-${name}-phone-${scheme}.png`, animations: 'disabled' });
    }
    await R.emulateMedia({ colorScheme: 'light' });
    await R.setViewportSize(PHONE);
  };
  await sheetShot('receive-scan');
  seen.push(await text(sheet));
  await scan.getByRole('button', { name: 'No serial on this box' }).click();
  check('a box with no serial is counted', /1 with no serial/.test(await text(R.getByTestId('scan-progress'))));
  await scan.getByRole('button', { name: /Take back/ }).click();
  await sheet.getByLabel('Or type the label or serial').fill('DEMO-SW-0401');
  await sheet.getByRole('button', { name: 'Go', exact: true }).click();
  await scan.getByText('DEMO-SW-0401').waitFor();
  check('a typed serial is read too, and the camera’s held code is not read twice', /2 of 2 serials read/.test(await text(R.getByTestId('scan-progress'))));
  await photo(sheet);
  check('the phone’s photo question has nothing chosen', (await sheet.locator('input[name=receive-scan-priced]:checked').count()) === 0);
  await sheet.locator('input[name=receive-scan-priced]').nth(1).check();
  await scan.getByRole('button', { name: 'Done with this line' }).click();
  await sheet.waitFor({ state: 'detached' });
  check('back on the page the line shows both', /2 of 2/.test(await text(line)));
  await look();
  await shots(R, 'receive-page');
  await R.setViewportSize(PHONE);
  const reach = await R.evaluate(() => {
    // Only Home's own scroller, as a finger would: the wrapper around it does not scroll.
    const home = document.querySelector('.home');
    document.querySelector('.shell__drawing').scrollTop = 0;
    home.scrollTop = home.scrollHeight;
    return { bottom: document.querySelector('.receive__send').getBoundingClientRect().bottom, window: innerHeight };
  });
  check('on a phone the Receive button can be scrolled to', reach.bottom <= reach.window, JSON.stringify(reach));
  await send.click();
  after = await recorded();
  check('the phone’s slip is recorded with both serials', /Slip 77400/.test(after) && /SN-4300-0001, DEMO-SW-0401/.test(await text(R.getByTestId('slip-items'))));
  await shot(R, 'receive-recorded-phone-light', PHONE);
  await R.setViewportSize(DESK);
  await back(R);
  await R.unroute(/\/(purchases\/[0-9A-Z]+\/slips|purchase-slips)$/);

  // ---- Ann, with Edit, records a number that is already there ----------------------------------
  await back(A);
  await openPurchase(A, 'PO-2041');
  const rob = A.getByTestId('purchase-slip').filter({ hasText: 'Slip 77312' });
  await rob.getByRole('button', { name: /^Number and dates/ }).click();
  const annFix = A.getByTestId('slip-correct');
  await input(annFix, /^Slip number$/).fill('77 310');
  await annFix.getByRole('button', { name: 'Save the slip' }).click();
  const there = annFix.getByTestId('slip-clash');
  await there.waitFor({ timeout: 15000 });
  check('correcting onto a number already there is refused and names it', /Slip 77310 from Example Supply is already recorded/.test(await text(there)));
  await input(annFix, /^Why record it anyway$/).fill('The supplier used the number twice');
  await shot(A, 'receive-anyway-light');
  await annFix.getByRole('button', { name: 'Record anyway' }).click();
  await annFix.waitFor({ state: 'detached', timeout: 15000 });
  check('with Edit and a reason it is recorded anyway', (await A.getByTestId('purchase-slip').filter({ hasText: 'Slip 77 310' }).count()) === 1);
}

/** A dialog as the window shows it, light and dark, at the desk and at phone width. */
async function sheets(page, name) {
  const box = page.getByTestId('paste-lines');
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    for (const [viewport, suffix] of [[DESK, scheme], [PHONE, `phone-${scheme}`]]) {
      await page.setViewportSize(viewport);
      await page.waitForTimeout(300);
      // Tall enough that the box does not scroll, so the whole of it is in the picture.
      const extra = await box.evaluate((el) => Math.max(0, el.scrollHeight - el.clientHeight));
      await page.setViewportSize({ width: viewport.width, height: viewport.height + Math.ceil(extra * 1.1) });
      await page.waitForTimeout(400);
      await page.screenshot({ path: `${SHOTS}2c-${name}-${suffix}.png`, animations: 'disabled' });
      const wide = await box.evaluate((el) => Math.max(el.scrollWidth - el.clientWidth, el.getBoundingClientRect().right - window.innerWidth));
      check(`${name} fits its width (${suffix})`, wide <= 1, `${wide}px`);
    }
  }
  await page.emulateMedia({ colorScheme: 'light' });
  await page.setViewportSize(DESK);
}

const HASH = '$1$mERr$hx5rVt7rPNoS4wqbXKX7m0';
const PASTED = [
  'Packing slip for A. Person, 1 Example Street',
  'Line\tPart number\tDescription\tCondition\tQty shipped\tBack order\tSerial numbers\tUnit price\tLicence key',
  '10\tQFX-DEMO-32\tCore switch\tNew\t1\t\tDEMO-QFX-0002\t9871.23\tABCDE-DEMO-12345',
  '20\tSFP-DEMO-LR\tOptic\tNew\t3\t1\tDEMO-OPT-0001 DEMO-OPT-0002 DEMO-OPT-0003\t4567.89\t',
  '30\tPSU-600-AC\tPower supply\tRefurb\t1\t\tDEMO-PSU-0009\t210.00\t',
  `\tFAN-DEMO-1\tenable secret 5 ${HASH}\t\t1\t\t\t\t`,
].join('\n');

/** Rob pastes a supplier's rows into a slip. */
async function pasteTheLines(R, seen) {
  const page = R.getByTestId('receive-page');
  const count = (of) => page.getByLabel(`This slip, ${of}`, { exact: true });
  const serials = (of) => page.getByLabel(`Serials on ${of}`, { exact: true });
  const sent = [];
  const watchSlips = (request) => request.method() === 'POST' && /\/slips$/.test(request.url()) && sent.push(request.postData());
  R.on('request', watchSlips);

  await openPurchase(R, 'PO-2050');
  await R.getByRole('button', { name: 'Receive a slip' }).click();
  await page.locator('.receive__columns').waitFor({ timeout: 15000 });
  await count('line 10').fill('2');
  await page.getByRole('button', { name: 'Paste the lines' }).click();
  const box = R.getByTestId('paste-lines');
  const rows = box.getByLabel('Pasted rows');
  const read = box.getByRole('button', { name: 'Read the lines' });

  await rows.fill('10\tQFX-DEMO-32\t1');
  await read.click();
  check('rows without headings are not guessed at', /No row of column headings was found/.test(await text(box)));
  await rows.fill(PASTED);
  await read.click();
  await box.getByTestId('paste-left').waitFor({ timeout: 20000 });
  const preview = await text(box);
  check('the preview matches rows to lines 10 and 20, the second by its model',
    (await box.getByTestId('paste-change').count()) === 3 && /Line 10 QFX-DEMO-32/.test(preview) && /Line 20 SFP-DEMO-LR/.test(preview) && /Not on the order PSU-600-AC/.test(preview), preview.slice(0, 500));
  const split = box.getByRole('checkbox');
  check('the row with a configuration line in it is held back, unticked, and said',
    (await split.count()) === 1 && !(await split.isChecked()) && /Row 5: something that may be a password/.test(preview) && /Row 5: not ticked, so it was not brought in/.test(preview), preview.slice(-500));
  check('it says the count already typed will be replaced', /Replaces the count you typed, 2\./.test(preview));
  check('it says what is not brought in: the address, the money and the licence key',
    /The line above the headings was not read/.test(preview) && /“Unit price” was not read: it holds money/.test(preview) && /A licence key is not a serial/.test(preview), preview.slice(-500));
  check('no price, licence key, address or secret is in the preview', !/9871|4567\.89|210\.00|ABCDE|Example Street|hx5rVt7r/.test(preview));
  check('nothing on the slip changes while it is being looked at', (await count('line 10').inputValue()) === '2' && (await page.getByTestId('receive-item').count()) === 0);
  seen.push(preview);
  await sheets(R, 'paste-preview');

  await box.getByRole('button', { name: 'Cancel' }).click();
  check('cancelling leaves the slip as it was', (await count('line 10').inputValue()) === '2' && (await page.getByTestId('receive-item').count()) === 0);
  await page.getByRole('button', { name: 'Paste the lines' }).click();
  await rows.fill(PASTED);
  await sheets(R, 'paste-text');
  await read.click();
  await box.getByRole('button', { name: 'Fill in the slip' }).click();
  await box.waitFor({ state: 'detached' });
  check('the counts are filled in and the serials with them',
    (await count('line 10').inputValue()) === '1' && (await count('line 20').inputValue()) === '3' && /3 of 3/.test(await text(page)) && /1 of 1/.test(await text(page)));
  const items = page.getByTestId('receive-item');
  const values = await items.evaluateAll((all) => all.map((el) => [...el.querySelectorAll('input, textarea, select')].map((x) => x.value)));
  check('the row on no line is an item not on the order, and the held-back row is not',
    values.length === 1 && values[0].includes('PSU-600-AC') && values[0].includes('refurbished') && values[0].includes('DEMO-PSU-0009'), JSON.stringify(values));
  check('no price, licence key or secret is in the slip', !/9871|4567\.89|210\.00|ABCDE|hx5rVt7r/.test(JSON.stringify(values) + (await page.innerHTML())));
  await input(page, /^Slip number$/).fill('77500');
  seen.push(await text(page));
  await shot(R, 'paste-filled-light');
  await R.locator('.receive__send').click();
  await R.locator('.receive-said').waitFor({ timeout: 20000 });
  check('the pasted slip is recorded', /Slip 77500/.test(await text(R.getByTestId('purchase-page'))) && sent.length === 1);
  check('nothing pasted that should not be kept was sent', !/9871|4567\.89|210\.00|ABCDE|hx5rVt7r|Example Street/.test(sent.join()), sent.join().slice(0, 300));
  R.off('request', watchSlips);
  await back(R);

  // ---- and on a phone, starting a purchase ----------------------------------------------------
  await R.setViewportSize(PHONE);
  await R.getByRole('button', { name: 'Start from a slip' }).click();
  await page.locator('.receive__columns').waitFor();
  await page.getByRole('button', { name: 'Paste the lines' }).click();
  await rows.fill('Part,Qty,Serials\nEX4100-48P,2,"DEMO-SW-0601, DEMO-SW-0602"');
  await read.click();
  await box.getByRole('button', { name: 'Fill in the slip' }).click();
  await box.waitFor({ state: 'detached' });
  check('on a phone, pasting fills the first item of a purchase a slip starts',
    (await items.count()) === 1 && (await serials('item 1').inputValue()) === 'DEMO-SW-0601\nDEMO-SW-0602');
  await shot(R, 'paste-start-phone-light', PHONE);
  await page.getByRole('button', { name: 'Discard' }).click();
  await R.setViewportSize(DESK);
}

/** Rob corrects what was on the slip he pasted. */
async function countsAndSerials(R, A, seen) {
  const sql = (statement) => sh('psql', [superuserUrl(DB_NAME), '-v', 'ON_ERROR_STOP=1', '-Atqc', statement]).trim();
  // Every slip read, and every correction sent, to compare unit ids.
  const reads = [];
  const sends = [];
  const onRead = async (response) => {
    if (response.request().method() === 'GET' && /\/slips\/[0-9A-Z]+$/.test(response.url()) && response.status() === 200) reads.push((await response.json()).slip);
  };
  const onSend = (request) => /\/slips\/[0-9A-Z]+\/units$/.test(request.url()) && sends.push(JSON.parse(request.postData()));
  R.on('response', onRead);
  R.on('request', onSend);

  const purchase = R.getByTestId('purchase-page');
  const form = R.getByTestId('slip-units');
  const open = async (who, number) => who.getByRole('button', { name: `Counts and serials on Slip ${number}`, exact: true }).click();
  const count = (of) => form.getByLabel(`On this slip, ${of}`, { exact: true });
  const serials = (of) => form.getByLabel(`Serials on ${of}`, { exact: true });
  const save = form.getByRole('button', { name: 'Save what was on it' });

  await openPurchase(R, 'PO-2050');
  await open(R, '77500');
  await serials('line 20').waitFor({ timeout: 15000 });
  const before = reads.at(-1).units;
  check('the form starts with what the slip holds', (await count('line 10').inputValue()) === '1' && (await count('line 20').inputValue()) === '3' && (await serials('line 10').inputValue()) === 'DEMO-QFX-0002');
  await serials('line 20').fill('DEMO-OPT-0001\nDEMO-OPT-0002B');
  check('a serial short of the count warns', /1 more to add, or say it is not on the box/.test(await text(form)));
  await paste(serials('line 10'), `\nenable secret 5 ${HASH}`);
  await R.waitForTimeout(1500);
  check('a secret pasted among the serials does not reach the box', !(await serials('line 10').inputValue()).includes('hx5rVt7r'));
  await serials('line 10').fill('DEMO-QFX-0002');
  await shots(R, 'units-form');

  // ---- Ann changes the same slip while Rob types ----------------------------------------------
  await back(A);
  await openPurchase(A, 'PO-2050');
  await open(A, '77500');
  const hers = A.getByTestId('slip-units');
  await hers.getByLabel('Serials on line 20', { exact: true }).fill('DEMO-OPT-0001\nDEMO-OPT-0002\nDEMO-OPT-0003A');
  await hers.getByRole('button', { name: 'Save what was on it' }).click();
  await hers.waitFor({ state: 'detached', timeout: 15000 });
  await save.click();
  await form.getByText('Someone else changed this purchase, so nothing was saved.').waitFor({ timeout: 20000 });
  await form.getByTestId('units-both').waitFor({ timeout: 15000 });
  check('a stale save is refused in plain words and what Rob typed is kept', (await serials('line 20').inputValue()) === 'DEMO-OPT-0001\nDEMO-OPT-0002B');
  check('and the line changed on both sides says what it holds now', /Someone else changed line 20 on this slip too\. It now holds 3: DEMO-OPT-0001, DEMO-OPT-0002, DEMO-OPT-0003A, with 1 to come\./.test(await text(form)), await text(form));
  await shot(R, 'units-moved-light');

  // ---- a unit is claimed while the form is open -----------------------------------------------
  const unit = before.find((u) => u.serial === 'DEMO-QFX-0002').id;
  const node = 'stock-item:01ARZ3NDEKTSV4RRFFQ69G5FAV';
  const design = '01ARZ3NDEKTSV4RRFFQ69G5FAX';
  sql(`INSERT INTO designs (id, organisation_id, scope_id, created_by)
       SELECT '${design}', s.organisation_id, s.id, u.created_by FROM purchase_units u
         JOIN scopes s ON s.organisation_id = u.organisation_id WHERE u.id = '${unit}' LIMIT 1`);
  sql(`INSERT INTO purchase_node_ids (organisation_id, node_id, design_id, unit_id, claimed_by)
       SELECT organisation_id, '${node}', '${design}', id, created_by FROM purchase_units WHERE id = '${unit}'`);
  sql(`UPDATE purchase_units SET claim_node = '${node}', claim_by = created_by, claim_until = now() + interval '10 minutes' WHERE id = '${unit}'`);
  await save.click();
  await form.getByText('A unit on this slip is placed, offered or claimed.').waitFor({ timeout: 20000 });
  await form.getByText('someone is putting something on this slip into a design now').waitFor({ timeout: 15000 });
  check('the server’s refusal is shown, why not is said, and nothing typed is lost', (await save.isDisabled()) && (await serials('line 20').inputValue()) === 'DEMO-OPT-0001\nDEMO-OPT-0002B');
  seen.push(await text(form));
  await shots(R, 'units-held');
  await form.getByRole('button', { name: 'Cancel' }).click();
  const whyNot = R.getByTestId('slip-items-why');
  await whyNot.waitFor({ timeout: 15000 });
  check('the slip’s items say why they cannot be changed', /into a design now/.test(await text(whyNot)));
  // The claim lapses.
  sql(`UPDATE purchase_units SET claim_until = now() - interval '1 second' WHERE id = '${unit}'`);

  // ---- and saved ------------------------------------------------------------------------------
  await open(R, '77500');
  await serials('line 20').waitFor({ timeout: 15000 });
  await count('line 20').fill('2');
  await serials('line 20').fill('DEMO-OPT-0001\nDEMO-OPT-0003B');
  const held = reads.at(-1).units;
  check('the summary says what saving does', /would hold 4 items; it holds 5 now\. 1 taken off\. 1 with another serial or line\./.test(await text(form)), await text(form));
  await save.click();
  await form.waitFor({ state: 'detached', timeout: 20000 });
  const idOf = (units, serial) => units.find((u) => u.serial === serial)?.id;
  const body = sends.at(-1);
  check('the units that stay keep their ids, a corrected serial included',
    body.units.length === 4 && body.units.every((u) => held.some((h) => h.id === u.id)) && idOf(body.units, 'DEMO-OPT-0001') === idOf(before, 'DEMO-OPT-0001')
      && idOf(body.units, 'DEMO-QFX-0002') === unit && idOf(body.units, 'DEMO-PSU-0009') === idOf(before, 'DEMO-PSU-0009'), JSON.stringify(body));
  check('the slip’s own back-order count is sent with them', body.backorders.length === 1 && body.backorders[0].count === 1);
  await R.getByTestId('slip-items').getByText('DEMO-OPT-0003B').waitFor({ timeout: 15000 });
  const listed = await text(R.getByTestId('slip-items'));
  check('the slip shows what was saved', /2 × SFP-DEMO-LR 2 Waiting DEMO-OPT-0001, DEMO-OPT-0003B/.test(listed), listed);
  check('the database kept those ids and marked the other removed',
    sql(`SELECT count(*) FILTER (WHERE removed_at IS NULL) || ',' || count(*) FROM purchase_units WHERE slip_id = (SELECT slip_id FROM purchase_units WHERE id = '${unit}')`) === '4,5');

  // ---- someone else's slip --------------------------------------------------------------------
  await back(R);
  await openPurchase(R, 'PO-2041');
  const theirs = R.getByTestId('purchase-slip').filter({ hasText: 'Slip 77310' });
  check('another person’s slip offers no change', (await theirs.getByRole('button', { name: /Counts and serials/ }).count()) === 0);
  await theirs.getByRole('button', { name: /^Show items/ }).click();
  await theirs.getByTestId('slip-items-why').waitFor({ timeout: 15000 });
  check('and says why', /the person who recorded this slip, or someone with Edit/.test(await text(theirs)));
  seen.push(await text(purchase));
  await shot(R, 'units-not-yours-light');
  await back(R);

  // ---- on a phone -----------------------------------------------------------------------------
  await R.setViewportSize(PHONE);
  await openPurchase(R, 'PO-2050');
  await open(R, '77500');
  await serials('line 20').waitFor({ timeout: 15000 });
  const narrow = await R.evaluate(() => [...document.querySelectorAll('[data-testid=slip-units] :is(input, textarea, button, select)')].filter((el) => el.type !== 'checkbox' && el.getBoundingClientRect().height < 40).map((el) => el.outerHTML.slice(0, 80)));
  check('on a phone its boxes and buttons are a thumb high', narrow.length === 0, narrow.join(' '));
  await form.getByRole('button', { name: 'Cancel' }).click();
  await back(R);
  await R.setViewportSize(DESK);
  R.off('response', onRead);
  R.off('request', onSend);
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

function shut(page) {
  return page.getByTestId('print-preview-close').click();
}

async function shotOfScreen(page, name) {
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${SHOTS}3-print-${name}.png`, animations: 'disabled' });
}

/** The preview and the page's buttons, light and dark, at the desk and at phone width. */
async function printShots(page, name) {
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    await shotOfScreen(page, `${name}-${scheme}`);
    await page.setViewportSize(PHONE);
    await shotOfScreen(page, `${name}-phone-${scheme}`);
    const wide = await page.evaluate(() => {
      const over = (el) => (el ? el.scrollWidth - el.clientWidth : 0);
      return Math.max(over(document.querySelector('.print-preview')), over(document.querySelector('.home__centre')), document.documentElement.scrollWidth - window.innerWidth);
    });
    check(`${name} at phone width does not scroll sideways (${scheme})`, wide <= 1, `${wide}px`);
    await page.setViewportSize(DESK);
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

function today() {
  const d = new Date();
  return `${d.getDate()} ${['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][d.getMonth()]} ${d.getFullYear()}`;
}

function nothingCut(out) {
  return out.pages.every((p) => p.cut === 0 && p.wide <= 1);
}

/** Ann, with PO-2041 open. Leaves it open. */
async function printOrders(A) {
  const button = A.getByRole('button', { name: 'Print the order' });
  await shots3(A, 'order-button');
  await button.click();
  const preview = A.getByTestId('print-preview');
  await preview.getByTestId('print-page').first().waitFor();
  check('the preview takes the focus and the page behind it takes none', await A.evaluate(() => document.getElementById('root').inert && !!document.activeElement.closest('.print-preview')));
  await printShots(A, 'order');
  let out = await printedPages(A, WORK, 'order');
  check('the order is one A4 sheet, with nothing cut off', out.sheets === 1 && out.pages.length === 1 && out.paper === A4_POINTS && nothingCut(out), JSON.stringify([out.sheets, out.paper, out.pages]));
  check('it holds the number, the organisation, the supplier, the lines and an exact total',
    ['Purchase order PO-2041', 'Northwind', 'Example Supply', '8,420.00 GBP', `Printed from Fathom, ${today()}`, 'Page 1 of 1'].every((w) => out.text.includes(w)), out.text);
  check('nothing of the app around it is printed', !/Purchases|Sign out|Save as PDF|Print the|Paper/.test(out.text), out.text);
  await preview.locator('select').selectOption('Letter');
  await preview.getByText(/1 page · Letter/).waitFor();
  out = await printedPages(A, WORK, 'order-letter');
  check('on Letter it is one Letter sheet', out.sheets === 1 && out.paper === LETTER_POINTS && nothingCut(out), `${out.sheets} ${out.paper}`);
  await A.evaluate(() => { window.print = () => (window.printAsked = (window.printAsked ?? 0) + 1); });
  await preview.getByTestId('print-preview-print').click();
  await A.keyboard.press('Control+p');
  check('Print and Ctrl+P ask the browser to print', (await A.evaluate(() => window.printAsked)) === 2);
  await A.keyboard.press('Escape');
  await preview.waitFor({ state: 'detached' });
  check('Escape closes the preview and the page is usable again, the button in focus',
    await A.evaluate(() => !document.getElementById('root').inert && !document.body.classList.contains('doc-printing') && document.activeElement?.textContent === 'Print the order'));
  await A.setViewportSize(PHONE);
  await button.click();
  out = await printedPages(A, WORK, 'order-from-phone');
  check('from a 390px phone it is still one A4 sheet at full size', out.sheets === 1 && out.paper === A4_POINTS && nothingCut(out), `${out.sheets} ${out.paper}`);
  await shut(A);
  await A.setViewportSize(DESK);
  await back(A);

  for (const [row, mark, words] of [['PO-2051', /VOID/, 'a void order prints Void'], ['No PO yet', /DRAFT/, 'an order with no PO number prints Draft']]) {
    await A.getByRole('button', { name: /^All \d/ }).click();
    await openPurchase(A, row);
    await A.getByRole('button', { name: 'Print the order' }).click();
    out = await printedPages(A, WORK, `order-${row === 'PO-2051' ? 'void' : 'draft'}`);
    check(words, mark.test(out.text), out.text);
    await shut(A);
    await back(A);
  }
  await openPurchase(A, 'PO-2041');
}

/** Light and dark, desk and phone, of the page with its print button. */
async function shots3(page, name) {
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    await tallShot(page, `${SHOTS}3-print-${name}-${scheme}.png`, DESK);
    await page.setViewportSize(PHONE);
    await tallShot(page, `${SHOTS}3-print-${name}-phone-${scheme}.png`, PHONE);
    await page.setViewportSize(DESK);
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

/** Rob, who can only receive. */
/** Print pressed again while a slip is still being read: one preview, the last one pressed, and none after
 * leaving the page. The answers are held here until the next press has been made. */
async function printPressedAgain(A) {
  const slips = /\/purchases\/[0-9A-Z]+\/slips\/[0-9A-Z]+$/;
  const held = [];
  await A.route(slips, async (route) => {
    const response = await route.fetch();
    await new Promise((answer) => held.push(answer));
    await route.fulfill({ response });
  });
  const answerAll = async () => {
    const answered = A.waitForResponse((r) => slips.test(r.url()) && r.status() === 200);
    held.splice(0).forEach((answer) => answer());
    await answered;
    await A.waitForTimeout(500);
  };
  const asked = () => A.waitForFunction(() => document.querySelector('[aria-busy="true"]') !== null).then(() => A.waitForTimeout(500));
  const previews = A.getByTestId('print-preview');
  const slip = A.getByRole('button', { name: 'Print the slip: Slip 77500' });

  await back(A);
  await openPurchase(A, 'PO-2050');
  await slip.click();
  await slip.click();
  await asked();
  const reads = held.length;
  await answerAll();
  check('pressed twice, the slip is read once and opens once', reads === 1 && (await previews.count()) === 1, `${reads} reads, ${await previews.count()} previews`);
  await shut(A);

  await slip.click();
  await asked();
  await A.getByRole('button', { name: 'Print the order' }).click();
  await previews.first().waitFor();
  await answerAll();
  const shown = await A.locator('.print-preview__pages').allInnerTexts();
  check('the order pressed after the slip is the only preview', shown.length === 1 && /Purchase order PO-2050/.test(shown[0]), JSON.stringify(shown.map((t) => t.slice(0, 60))));
  while ((await previews.count()) > 0) await shut(A);

  await slip.click();
  await asked();
  await back(A);
  await answerAll();
  check('nothing opens once the page has been left', (await previews.count()) === 0);

  await A.unroute(slips);
  await openPurchase(A, 'PO-2050');
}

async function printSlips(R, seen) {
  await openPurchase(R, 'PO-2050');
  check('Rob has no order to print', (await R.getByRole('button', { name: 'Print the order' }).count()) === 0);
  await shots3(R, 'slip-button');
  await R.getByRole('button', { name: 'Print the slip: Slip 77500' }).click();
  await printShots(R, 'slip');
  let out = await printedPages(R, WORK, 'slip');
  seen.push(out.text);
  check('his slip prints on one sheet with its number, supplier, serials and who received it',
    out.sheets === 1 && nothingCut(out) && ['Packing slip 77500', 'Northwind', 'Demo Optics', 'PO-2050', 'DEMO-QFX-0002', RECEIVER].every((w) => out.text.includes(w)), out.text);
  check('what Rob prints holds no price', !/GBP|EUR|USD|TOTAL|Total|EACH|Each|Price|9,871|4,567|980\.00|8,420/.test(out.text), out.text);
  await R.keyboard.press('Escape');
  await R.getByTestId('print-preview').waitFor({ state: 'detached' });
  check('closed, the focus is back on the slip’s button', (await R.evaluate(() => document.activeElement?.getAttribute('aria-label'))) === 'Print the slip: Slip 77500');
  await back(R);

  // ---- a long slip --------------------------------------------------------------------------
  await R.getByRole('button', { name: 'Start from a slip' }).click();
  const page = R.getByTestId('receive-page');
  await page.locator('.receive__columns').waitFor();
  await input(page, /^Supplier, as on the slip$/).fill('Long Supply');
  await input(page, /^Slip number$/).fill('90001');
  const serials = [];
  for (let n = 1; n <= 4; n += 1) {
    if (n > 1) await page.getByRole('button', { name: /^(An item not on the order|Another item)$/ }).click();
    const item = page.getByTestId('receive-item').nth(n - 1);
    await input(item, /^Part number$/).fill(`LONG-PART-${n}`);
    const mine = Array.from({ length: 100 }, (_, i) => `DEMO-LONG-${n}-${String(i + 1).padStart(3, '0')}`);
    serials.push(...mine);
    await page.getByLabel(`This slip, item ${n}`, { exact: true }).fill('100');
    await page.getByLabel(`Serials on item ${n}`, { exact: true }).fill(mine.join('\n'));
  }
  await R.locator('.receive__send').click();
  await R.locator('.receive-said').waitFor({ timeout: 60000 });
  await R.getByRole('button', { name: 'Print the slip: Slip 90001' }).click();
  out = await printedPages(R, WORK, 'slip-long');
  seen.push(out.text);
  check('a long slip runs to several pages, the PDF with as many as the preview',
    out.pages.length > 2 && out.sheets === out.pages.length && nothingCut(out), JSON.stringify([out.sheets, out.pages.map((p) => [p.rows, p.cut, p.wide])]));
  check('the table head is on every page, and each says which it is',
    out.pages.every((p, i) => p.tableHeads === 1 && p.rows > 0 && /STILL TO COME/i.test(p.text) && p.text.includes(`Page ${i + 1} of ${out.pages.length}`) && p.text.includes('Packing slip 90001')));
  const missing = serials.filter((s) => !out.text.includes(s));
  check('every one of its 400 serials is on a page', missing.length === 0, `${missing.length} missing, ${missing.slice(0, 3)}`);
  await shut(R);
  await back(R);
}
