// Drives placing received items (ADR-0111 decision 7) against the REAL server: the real
// fathom-server binary on local PostgreSQL, the real built client, a real headless Chromium.
//
//   node scripts/drive-purchases-placing.mjs
//
// The seed has one purchase with a slip of three switches and eight optics, all made up. In the
// browser Ann makes a design and draws an optic on order in it. Uma, who can open no design, is
// told the items wait on the purchase. Rob, who only reads the design, sends two optics to its
// Unsorted. Ann and Tia go for one of them at once, and one is told someone else is placing it.
// Tia, who draws there and holds nothing in Purchases, sorts both, and everything the server sends
// her browser is kept and searched for the supplier, the PO, the slip and the prices. Ann sees
// where a spare came from; Tia sees no sign of it. Ann places a switch as a device and the optic
// that was on order: reload, one Undo, Redo, Undo, "Put back to waiting", and Redo refused. A
// device placed shows where it came from; after its placing is undone it is put back from the
// slip with a reason. An item in Unsorted is taken back.
//
// Needs what drive-purchases.mjs needs, and empties the database FATHOM_DRIVE_DB names (default
// fathom_test). Screenshots: FATHOM_SHOTS (default docs/80-review/evidence/), as 2c-place-*.png.
// Only the server this run started is stopped, by its process.

import { mkdirSync, readFileSync, rmSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails, signIn as kitSignIn } from './drive-lib/kit.mjs';
import { DESK, emptyDatabase, openPurchase, openPurchases, PHONE, runSeed, startServer, tallShot, text } from './drive-lib/purchasesApp.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? resolve(ROOT, 'docs/80-review/evidence')) + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-placing');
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
const SEED_DST = join(ROOT, 'crates/fathom-server/tests/seed_purchases_placing.rs');
const PASSWORD = 'people-steward-passphrase-kept-for-this-proof-only';
const ANN = 'ann.alder@northwind.example';
const ROB = 'rob.reece@northwind.example';
const TIA = 'tia.tran@northwind.example';
const UMA = 'uma.ulm@northwind.example';

let serverProc = null;
const errors = [];

async function main() {
  console.log(`==> resetting the ${DB_NAME} schema`);
  emptyDatabase(MIGRATE_URL, [MASTER_KEY, CHAIN_KEY]);
  runSeed({ root: ROOT, name: 'seed_purchases_placing', replace: { PW: PASSWORD }, env: {}, migrateUrl: MIGRATE_URL, masterKey: MASTER_KEY, chainKey: CHAIN_KEY, output: SEED_OUT });
  await startServer({
    root: ROOT, serverBin: SERVER_BIN, port: PORT, runtimeUrl: RUNTIME_URL, migrateUrl: MIGRATE_URL,
    masterKey: MASTER_KEY, chainKey: CHAIN_KEY, log: join(WORK, 'server.log'), started: (proc) => (serverProc = proc),
  });
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    await runProof(browser);
  } catch (error) {
    const pages = browser.contexts().flatMap((c) => c.pages());
    for (const [i, page] of pages.entries()) await page.screenshot({ path: join(WORK, `stopped-${i}.png`), fullPage: true }).catch(() => {});
    console.log(`screens at the stop are in ${WORK}`);
    for (const e of errors) console.log('page error: ' + e.slice(0, 1500));
    throw error;
  } finally {
    await browser.close();
  }
}

// ---- helpers over the page ----------------------------------------------------------------------

const rail = (page, name) => page.locator('.inventory-place__rail button', { hasText: new RegExp(`^${name}`) }).first().click();
const body = async (page) => text(page.locator('body'));

async function toInventory(page) {
  const rail = page.locator('.inventory-place__rail');
  // A design still arriving can take the press with it.
  for (let go = 0; go < 4 && !(await rail.isVisible()); go += 1) {
    await page.locator('.shell-bar__tab', { hasText: 'Inventory' }).click({ timeout: 30000 });
    await rail.waitFor({ timeout: 5000 }).catch(() => {});
  }
  await rail.waitFor({ timeout: 5000 });
}

async function unsorted(page) {
  await rail(page, 'Unsorted');
  await page.getByTestId('unsorted-head').waitFor({ timeout: 15000 });
}

async function onHand(page) {
  await rail(page, 'Parts');
  await page.getByTestId('parts-switch').getByRole('button', { name: 'On hand' }).click();
  await page.getByTestId('stock-panel').waitFor({ timeout: 15000 });
}
const stockText = async (page) => {
  await onHand(page);
  return text(page.getByTestId('stock-panel'));
};

const openItem = async (page, serial) => {
  await onHand(page);
  await page.getByTestId('stock-panel').getByText(serial).first().click();
  await page.getByText(serial).first().waitFor();
};

async function home(page) {
  const tabs = page.locator('.home-tabs');
  const brand = page.locator('.shell-bar__brand');
  // A sole design opens itself at sign-in, which may still be on its way.
  await brand.or(tabs).first().waitFor({ timeout: 20000 });
  await page.waitForTimeout(1500);
  for (let go = 0; go < 4 && !(await tabs.isVisible()); go += 1) {
    await brand.click();
    await tabs.waitFor({ timeout: 5000 }).catch(() => {});
  }
  await tabs.waitFor({ timeout: 5000 });
}

/** Home, the purchase, the slip, its items shown. Answers the slip's card. */
async function slipItems(page) {
  await home(page);
  await page.getByRole('tab', { name: 'Purchases' }).click();
  // The tab may still be on the purchase that was open before.
  await page.getByTestId('purchase-row').first().or(page.getByTestId('purchase-page')).first().waitFor({ timeout: 15000 });
  if ((await page.getByTestId('purchase-row').count()) > 0) await openPurchase(page, 'PO-3001');
  return showItems(page);
}
async function showItems(page) {
  const slip = page.getByTestId('purchase-slip').filter({ hasText: 'SL-88001' });
  const show = slip.getByRole('button', { name: /^Show items/ });
  // Items already shown are read afresh: purchase pages are not live.
  const hide = slip.getByRole('button', { name: /^Hide items/ });
  if ((await hide.count()) > 0) await hide.click();
  await show.click();
  await slip.getByTestId('slip-items').waitFor({ timeout: 15000 });
  return slip;
}
const states = async (slip) => (await slip.getByTestId('slip-state').allInnerTexts()).map((t) => t.replace(/\s+/g, ' ')).join(' | ');

/** Choose these serials on the slip's "Put items into a design". */
async function choose(slip, serials) {
  await slip.getByRole('button', { name: 'Put items into a design' }).click();
  const place = slip.getByTestId('place-items');
  await place.getByRole('button', { name: 'Untick all' }).click();
  for (const serial of serials) await place.getByLabel(new RegExp(serial)).check();
  return place;
}

const saved = (page) => page.waitForTimeout(2500);
// The bar's own buttons.
const undo = (page) => page.getByRole('button', { name: /^Undo/ }).first().click();
const redo = (page) => page.getByRole('button', { name: /^Redo/ }).first().click();

async function reload(page) {
  await page.reload();
  await page.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await toInventory(page);
}

const shot = (page, name, viewport = DESK) => tallShot(page, `${SHOTS}2c-place-${name}.png`, viewport);

/** Light and dark at the desk, and the same at phone width. */
async function shots(page, name) {
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    await shot(page, `${name}-${scheme}`);
    await page.setViewportSize(PHONE);
    await shot(page, `${name}-phone-${scheme}`, PHONE);
    const wide = await page.evaluate(() => {
      const over = ['.home__centre', '.inventory-place__main'].map((s) => document.querySelector(s)).map((el) => (el ? el.scrollWidth - el.clientWidth : 0));
      return Math.max(document.documentElement.scrollWidth - window.innerWidth, ...over);
    });
    check(`${name} at phone width does not scroll sideways (${scheme})`, wide <= 1, `${wide}px`);
    await page.setViewportSize(DESK);
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

// ---- the proof ----------------------------------------------------------------------------------

async function runProof(browser) {
  const seed = JSON.parse(readFileSync(SEED_OUT, 'utf8'));
  const open = async (address) => {
    const context = await browser.newContext({ viewport: DESK, deviceScaleFactor: 1 });
    const page = await context.newPage();
    page.on('pageerror', (e) => errors.push(String(e.stack ?? e)));
    return { page, signIn: () => kitSignIn(page, URL_, address, PASSWORD) };
  };

  // ---- Ann makes a design and draws an optic on order in it -------------------------------------
  const ann = await open(ANN);
  const A = ann.page;
  await ann.signIn();
  await A.getByRole('button', { name: 'New design' }).first().click();
  await toInventory(A);
  await onHand(A);
  await A.getByTestId('stock-add-open').click();
  const add = A.getByTestId('stock-add');
  await add.getByLabel('It is').selectOption('on_order');
  await add.locator('label.stock__field', { hasText: /^Sort/ }).locator('select').selectOption('optic');
  await add.getByLabel('Model or part no.').fill('SFP-10G-SR');
  await add.getByLabel('Bin', { exact: true }).fill('bin 7');
  await add.getByRole('button', { name: 'Add to stock' }).click();
  await saved(A);

  // ---- Uma can open no design -------------------------------------------------------------------
  const uma = await open(UMA);
  const U = uma.page;
  await uma.signIn();
  await home(U);
  await openPurchases(U);
  await openPurchase(U, 'PO-3001');
  const umaSlip = await showItems(U);
  await umaSlip.getByRole('button', { name: 'Put items into a design' }).click();
  const none = await text(umaSlip.getByTestId('place-items'));
  check('with no design to open the items wait on the purchase, and the page says so', /You cannot open any design, so these wait on this purchase/.test(none), none);
  await shot(U, 'no-design-light');
  await U.context().close();

  // ---- Rob reads the design: he sends two optics to its Unsorted ---------------------------------
  const rob = await open(ROB);
  const R = rob.page;
  await rob.signIn();
  await home(R);
  await openPurchases(R);
  await openPurchase(R, 'PO-3001');
  let robSlip = await showItems(R);
  const robPlace = await choose(robSlip, ['DEMO-SR-3007', 'DEMO-SR-3008']);
  await robPlace.getByRole('button', { name: 'Send to its Unsorted' }).waitFor({ timeout: 15000 });
  check('with Read only the choice is to send them to its Unsorted', /You can read this design but not draw in it/.test(await text(robPlace)));
  await shots(R, 'choose-read-only');
  await robPlace.getByRole('button', { name: 'Send to its Unsorted' }).click();
  await robSlip.getByTestId('slip-items-said').waitFor({ timeout: 15000 });
  const sentWords = await text(robSlip.getByTestId('slip-items-said'));
  check('and it says where they went', /^2 items are in the Unsorted of /.test(sentWords), sentWords);
  await robSlip.getByText(/2 In Unsorted/).waitFor({ timeout: 15000 });
  check('the slip says two are in Unsorted and nine wait', /2 In Unsorted of /.test(await states(robSlip)) && /6 Waiting/.test(await states(robSlip)), await states(robSlip));
  await shot(R, 'slip-in-unsorted-light');

  // ---- two go for one unit at once ---------------------------------------------------------------
  const tia = await open(TIA);
  const T = tia.page;
  // Everything the server sends Tia's browser, to be searched afterwards.
  const wire = [];
  const reading = [];
  T.on('response', (response) => {
    if (!response.url().includes('/organisations')) return;
    reading.push(Promise.race([response.body().then((b) => wire.push({ url: response.url(), body: b.toString('latin1') }), () => {}), new Promise((done) => setTimeout(done, 3000))]));
  });
  T.on('websocket', (ws) => ws.on('framereceived', (f) => wire.push({ url: ws.url(), body: Buffer.from(f.payload).toString('latin1') })));
  await tia.signIn();
  await toInventory(T);
  await unsorted(T);
  await T.getByTestId('unsorted-offer').first().waitFor({ timeout: 15000 });
  await A.reload();
  await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await toInventory(A);
  await unsorted(A);
  await A.getByTestId('unsorted-offer').first().waitFor({ timeout: 15000 });
  const offers = await text(T.getByTestId('unsorted-list'));
  check('Unsorted lists what was sent, marked From a purchase', (await T.getByTestId('unsorted-offer').count()) === 2 && /From a purchase/i.test(offers) && /Sent by Rob Reece/.test(offers), offers);
  await shots(T, 'unsorted-offers');
  for (const page of [T, A]) await page.getByLabel('Choose SFP-10G-SR DEMO-SR-3007').check();
  await Promise.all([T, A].map((page) => page.getByRole('button', { name: /^Sort ticked/ }).click()));
  await Promise.race([T, A].map((page) => page.getByTestId('unsorted-sort').waitFor({ timeout: 20000 })));
  await T.waitForTimeout(2000);
  const panels = [await T.getByTestId('unsorted-sort').count(), await A.getByTestId('unsorted-sort').count()];
  const loser = panels[0] === 0 ? T : A;
  const lost = await body(loser);
  check('two go for one unit: one gets the panel and the other is told why not', panels[0] + panels[1] === 1 && /Cannot be put in now: SFP-10G-SR DEMO-SR-3007 \((someone else is placing it|you are placing it already)\)/.test(lost), `${panels} ${/Cannot be put in now[^.]*\./.exec(lost)?.[0]}`);
  await shot(loser, 'unsorted-race-light');
  const winner = loser === T ? A : T;
  await winner.getByTestId('unsorted-sort').getByRole('button', { name: 'Cancel' }).click();
  await T.waitForTimeout(1500);
  await unsorted(A);

  // ---- Tia, with Draw and nothing in Purchases, sorts both --------------------------------------
  await reload(T);
  await unsorted(T);
  await T.getByTestId('unsorted-offer').first().waitFor({ timeout: 15000 });
  await T.getByRole('button', { name: 'Tick all' }).click();
  await T.getByRole('button', { name: 'Sort ticked (2)' }).click();
  const panel = T.getByTestId('unsorted-sort');
  await panel.waitFor({ timeout: 20000 });
  const asked = await text(panel);
  check('the panel asks whether these are what was on order, with nothing chosen', /Is this what was on order\?/i.test(asked) && (await panel.getByTestId('sort-ordered').locator('input:checked').count()) === 0 && (await panel.locator('button[type=submit]').isDisabled()), asked);
  check('both are optics to the client, so each is chosen as a part of that sort',
    (await panel.getByLabel('What SFP-10G-SR DEMO-SR-3007 becomes').inputValue()) === 'part' && (await panel.getByLabel('What part SFP-10G-SR DEMO-SR-3008 is').inputValue()) === 'optic');
  await shots(T, 'sort-panel');
  await panel.getByTestId('sort-ordered').getByLabel(/^No/).check();
  await panel.locator('button[type=submit]').click();
  await T.getByTestId('unsorted-said').waitFor({ timeout: 20000 });
  const sorted = await text(T.getByTestId('unsorted-said'));
  check('both are sorted in, in one step', /^Added 2 parts, with serials\. One Undo takes them all back\./.test(sorted), sorted);
  await saved(T);
  await T.getByTestId('unsorted-offer').first().waitFor({ state: 'detached', timeout: 15000 }).catch(() => {});
  check('and Unsorted holds neither', (await T.getByTestId('unsorted-offer').count()) === 0);
  const tiaStock = await stockText(T);
  check('both are in stock as spare optics, and the one on order is still on order', /DEMO-SR-3007/.test(tiaStock) && /DEMO-SR-3008/.test(tiaStock) && /on order 1/i.test(tiaStock), tiaStock.slice(0, 500));
  await openItem(T, 'DEMO-SR-3007');
  await T.waitForTimeout(1500);
  check('Tia sees no sign of where it came from', (await T.getByTestId('came-from').count()) === 0 && !/Came from|Example Supply|PO-3001/.test(await body(T)));
  await Promise.all(reading);
  const secrets = ['Example Supply', 'PO-3001', 'SL-88001', 'SO-DEMO-3', '417.35', '49.85', '"GBP"', 'poNumber', 'slipNumber', seed.purchase];
  const leaks = wire.flatMap((w) => secrets.filter((s) => w.body.includes(s)).map((s) => `${w.url.split('/organisations/')[1]}: ${s}`));
  check(`nothing the server sent Tia holds a supplier, PO, slip or price (${wire.length} answers, offers among them)`, wire.some((w) => /purchase-offers/.test(w.url)) && leaks.length === 0, leaks.slice(0, 5).join(' ; '));

  // ---- where a spare came from, for Ann ----------------------------------------------------------
  await reload(A);
  await openItem(A, 'DEMO-SR-3007');
  await A.getByTestId('came-from').waitFor({ timeout: 15000 });
  const cameFrom = await text(A.getByTestId('came-from'));
  check('the spare’s page says where it came from', /Example Supply/.test(cameFrom) && /PO-3001/.test(cameFrom) && /SL-88001/.test(cameFrom) && /Ann Alder/.test(cameFrom), cameFrom);
  await shots(A, 'came-from-spare');
  await A.getByTestId('came-from').getByRole('button', { name: 'Open the purchase' }).click();
  await A.getByTestId('purchase-page').locator('.purchase__facts').waitFor({ timeout: 20000 });
  check('and opens the purchase', /PO-3001/.test(await body(A)));

  // ---- Ann places a switch as a device, and the optic that was on order ---------------------------
  let slip = await showItems(A);
  check('the slip shows where each is, with the design named', /2 Placed in /.test(await states(slip)) && /6 Waiting/.test(await states(slip)), await states(slip));
  let place = await choose(slip, ['DEMO-SW-3001', 'DEMO-SR-3001']);
  await shots(A, 'choose');
  await place.getByRole('button', { name: 'Put them in' }).click();
  let sort = A.getByTestId('unsorted-sort');
  await sort.waitFor({ timeout: 30000 });
  const switchKind = sort.getByLabel('What EX2300-24P DEMO-SW-3001 becomes');
  check('a switch the catalogue does not know has nothing chosen, beside an optic chosen as a part',
    (await switchKind.inputValue()) === '' && (await sort.getByLabel('What SFP-10G-SR DEMO-SR-3001 becomes').inputValue()) === 'part' && (await sort.getByLabel('What part SFP-10G-SR DEMO-SR-3001 is').inputValue()) === 'optic');
  await sort.getByTestId('sort-ordered').getByLabel('Yes, this is that one').check();
  check('and the button waits for it', (await sort.locator('button[type=submit]').isDisabled()) && /Say what the one left is before going on\./.test(await text(sort)));
  await shots(A, 'sort-unchosen');
  await switchKind.selectOption('device');
  await sort.getByLabel(/^Device name/).fill('edge-01');
  await shot(A, 'sort-device-and-order-light');
  await sort.locator('button[type=submit]').click();
  await A.getByTestId('unsorted-said').waitFor({ timeout: 20000 });
  const placedWords = await text(A.getByTestId('unsorted-said'));
  check('a device and a part go in, in one step', /^Made 1 device and added 1 part, with serials\. One Undo takes them all back\./.test(placedWords), placedWords);
  await shots(A, 'placed');
  await saved(A);

  const onOrderGone = (words) => /DEMO-SR-3001/.test(words) && /on order 0/i.test(words);
  await reload(A);
  let stock = await stockText(A);
  check('after a reload the spare is there, in the bin the order was for, and nothing is on order', onOrderGone(stock) && /bin 7/.test(stock), stock.slice(0, 500));
  await openItem(A, 'DEMO-SR-3001');
  await A.getByTestId('came-from').waitFor({ timeout: 15000 });

  await onHand(A);
  await undo(A);
  await A.getByTestId('put-back-notice').waitFor({ timeout: 15000 });
  await saved(A);
  stock = await stockText(A);
  check('one Undo takes the placing back: no spare, and the order is on order again', !/DEMO-SR-3001/.test(stock) && /on order 1/i.test(stock), stock.slice(0, 500));
  const offer = await text(A.getByTestId('put-back-notice'));
  check('the notice offers to put them back, and asks first', /2 items from a purchase were taken out\. Redo brings them back until put back to waiting\. Was any fitted, or thrown away\? Then leave it as it is\./.test(offer), offer);
  await shots(A, 'undone-notice');
  await redo(A);
  await saved(A);
  stock = await stockText(A);
  check('until it is pressed, Redo brings them back', onOrderGone(stock), stock.slice(0, 300));
  await reload(A);
  check('and they are still there after a reload', onOrderGone(await stockText(A)));

  await onHand(A);
  await undo(A);
  await A.getByTestId('put-back-notice').getByRole('button', { name: 'Put back to waiting' }).click({ timeout: 20000 });
  await A.getByTestId('put-back-notice').getByText(/waiting/).first().waitFor({ timeout: 15000 });
  await A.waitForTimeout(1500);
  await redo(A);
  await A.getByText(/Nothing was changed\./).first().waitFor({ timeout: 20000 });
  const refused = await body(A);
  check('after it, Redo is refused and says why', /placed or claimed once already/.test(refused), /Nothing was changed[^]{0,200}/.exec(refused)?.[0]);
  await shot(A, 'redo-refused-light');
  await reload(A);
  stock = await stockText(A);
  check('and nothing of it is in the design', !/DEMO-SR-3001/.test(stock) && /on order 1/i.test(stock), stock.slice(0, 300));
  slip = await slipItems(A);
  check('the slip says both wait again', /3 Waiting/.test(await states(slip)) && /6 Waiting/.test(await states(slip)), await states(slip));

  // ---- a device placed, where it came from, and put back from the slip ----------------------------
  place = await choose(slip, ['DEMO-SW-3002']);
  await place.getByRole('button', { name: 'Put them in' }).click();
  sort = A.getByTestId('unsorted-sort');
  await sort.waitFor({ timeout: 30000 });
  check('one unknown item alone has nothing chosen either', (await sort.locator('.unsorted-sort__kinds input:checked').count()) === 0 && (await sort.locator('button[type=submit]').isDisabled()));
  await sort.getByLabel('Device to place').check();
  await sort.getByLabel(/^Device name/).fill('edge-02');
  await sort.locator('button[type=submit]').click();
  await A.getByTestId('unsorted-said').waitFor({ timeout: 20000 });
  await saved(A);
  await rail(A, 'Devices');
  await A.getByText('edge-02').first().click();
  await A.getByTestId('came-from').waitFor({ timeout: 15000 });
  check('the device’s page says where it came from', /Example Supply/.test(await text(A.getByTestId('came-from'))));
  await shots(A, 'came-from-device');
  await reload(T);
  await rail(T, 'Devices');
  await T.getByText('edge-02').first().click();
  await T.waitForTimeout(1500);
  check('and shows Tia nothing', (await T.getByTestId('came-from').count()) === 0 && !/Came from|Example Supply/.test(await body(T)));

  await rail(A, 'Devices');
  await undo(A);
  await A.getByTestId('put-back-notice').waitFor({ timeout: 15000 });
  await saved(A);
  slip = await slipItems(A);
  await slip.getByRole('button', { name: /^Check/ }).first().click().catch(() => {});
  await slip.getByText(/No longer in the design/).waitFor({ timeout: 15000 });
  check('a placed item whose device is gone says No longer in the design', /1 No longer in the design/.test(await states(slip)), await states(slip));
  await slip.getByRole('button', { name: 'Put back to waiting EX2300-24P DEMO-SW-3002' }).click();
  const back = slip.getByTestId('put-back');
  check('putting back from the slip asks, and needs a reason', /Was it fitted, or thrown away\? Then leave it as it is\./.test(await text(back)) && (await back.getByRole('button', { name: 'Put back to waiting' }).isDisabled()));
  await back.getByLabel('Why put it back').fill('Sent to the wrong site');
  await shots(A, 'put-back');
  await back.getByRole('button', { name: 'Put back to waiting' }).click();
  await slip.getByText('Put back to waiting.', { exact: true }).waitFor({ timeout: 15000 });
  await slip.getByText(/3 Waiting/).waitFor({ timeout: 15000 });
  check('and it waits again', !/No longer in the design/.test(await states(slip)), await states(slip));

  // ---- take back an item sent to Unsorted --------------------------------------------------------
  await R.reload();
  await R.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  robSlip = await slipItems(R);
  const again = await choose(robSlip, ['DEMO-SR-3002']);
  await again.getByRole('button', { name: 'Send to its Unsorted' }).click();
  await robSlip.getByTestId('slip-items-said').waitFor({ timeout: 15000 });
  slip = await slipItems(A);
  await slip.getByRole('button', { name: 'Take back SFP-10G-SR DEMO-SR-3002' }).waitFor({ timeout: 15000 });
  await shots(A, 'slip-states');
  // A slow answer to the re-read: the page must not say it is done over the old list.
  const reread = /\/purchases\/[^/]+\/slips\/[^/]+$/;
  await A.route(reread, async (route) => {
    await new Promise((r) => setTimeout(r, 1500));
    await route.continue();
  });
  await slip.getByRole('button', { name: 'Take back SFP-10G-SR DEMO-SR-3002' }).click();
  await slip.getByText('Taken back. It waits on this purchase.').waitFor({ timeout: 15000 });
  check('an item sent to Unsorted can be taken back with Edit', !/In Unsorted/.test(await states(slip)), await states(slip));
  await A.unroute(reread);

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
