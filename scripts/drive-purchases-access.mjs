// Drives "Start an order" and where Purchases access is said (ADR-0111 decisions 2.3 and 2.5)
// against the REAL server: the real fathom-server binary on local PostgreSQL, the real built
// client, a real headless Chromium.
//
//   node scripts/drive-purchases-access.mjs
//
// In the browser Ann makes a design, sets three levels and records what is on hand and on order.
// Rob, who may only receive, sees the models short and no button. Bea, who may edit purchases,
// presses "Start an order": Home opens a new purchase with a line a model and the quantity short,
// nothing is sent until she saves, and what she sends names no design. Ann reads the team's page,
// where the member added by the lead is said to have no Purchases through it, and the lead reads
// the same page and is told nothing. Ann reads four people's pages and follows the link to "Who
// can see purchases".
//
// Needs what drive-purchases.mjs needs, and empties the database FATHOM_DRIVE_DB names (default
// fathom_test). Screenshots: FATHOM_SHOTS (default docs/80-review/evidence/), as 2c-order-*.png,
// 2c-team-*.png and 2c-person-*.png. Only the server this run started is stopped, by its process.

import { mkdirSync, rmSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails, signIn as kitSignIn } from './drive-lib/kit.mjs';
import { DESK, emptyDatabase, input, PHONE, runSeed, startServer, tallShot, text } from './drive-lib/purchasesApp.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? resolve(ROOT, 'docs/80-review/evidence')) + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-access');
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
const SEED_DST = join(ROOT, 'crates/fathom-server/tests/seed_purchases_access.rs');
const PASSWORD = 'people-steward-passphrase-kept-for-this-proof-only';
const NOT_PURCHASES = 'Has the team’s folders, not Purchases through this team.';
const who = (name) => `${name}@northwind.example`;

let serverProc = null;
const errors = [];

async function main() {
  console.log(`==> resetting the ${DB_NAME} schema`);
  emptyDatabase(MIGRATE_URL, [MASTER_KEY, CHAIN_KEY]);
  runSeed({ root: ROOT, name: 'seed_purchases_access', replace: { PW: PASSWORD }, env: {}, migrateUrl: MIGRATE_URL, masterKey: MASTER_KEY, chainKey: CHAIN_KEY, output: SEED_OUT });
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

async function onHand(page) {
  const rail = page.locator('.inventory-place__rail');
  // A design still arriving can take the press with it.
  for (let go = 0; go < 4 && !(await rail.isVisible()); go += 1) {
    await page.locator('.shell-bar__tab', { hasText: 'Inventory' }).click({ timeout: 30000 });
    await rail.waitFor({ timeout: 5000 }).catch(() => {});
  }
  await rail.locator('button', { hasText: /^Parts/ }).first().click();
  await page.getByTestId('parts-switch').getByRole('button', { name: 'On hand' }).click();
  await page.getByTestId('stock-panel').waitFor({ timeout: 15000 });
}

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

async function addStock(page, { state, sort, model, count }) {
  await page.getByTestId('stock-add-open').click();
  const add = page.getByTestId('stock-add');
  await add.getByLabel('It is').selectOption(state);
  await add.locator('label.stock__field', { hasText: /^Sort/ }).locator('select').selectOption(sort);
  await add.getByLabel('Model or part no.').fill(model);
  await add.getByLabel('How many').fill(String(count));
  await add.getByRole('button', { name: 'Add to stock' }).click();
  await add.waitFor({ state: 'detached', timeout: 15000 });
}

async function keep(page, model, atLeast) {
  const levels = page.getByRole('region', { name: 'Keep at least' });
  await levels.getByLabel('Model').fill(model);
  await levels.getByLabel('Keep at least').fill(String(atLeast));
  await levels.getByRole('button', { name: 'Set' }).click();
  await levels.getByRole('cell', { name: model, exact: true }).waitFor({ timeout: 15000 });
}

const shot = (page, name, viewport = DESK) => tallShot(page, `${SHOTS}2c-${name}.png`, viewport);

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
  const open = async (name) => {
    const context = await browser.newContext({ viewport: DESK, deviceScaleFactor: 1 });
    const page = await context.newPage();
    page.on('pageerror', (e) => errors.push(String(e.stack ?? e)));
    const sent = [];
    page.on('request', (r) => sent.push({ method: r.method(), url: r.url(), body: r.postData() ?? '' }));
    await kitSignIn(page, URL_, who(name), PASSWORD);
    return { page, sent };
  };

  // ---- Ann makes a design with three levels kept ------------------------------------------------
  const ann = await open('ann.alder');
  const A = ann.page;
  await A.getByRole('button', { name: 'New design' }).first().click();
  await onHand(A);
  await addStock(A, { state: 'spare', sort: 'optic', model: 'SFP-10G-SR', count: 2 });
  await addStock(A, { state: 'on_order', sort: 'optic', model: 'SFP-10G-SR', count: 1 });
  await addStock(A, { state: 'on_order', sort: 'device', model: 'EX2300-24P', count: 2 });
  await keep(A, 'SFP-10G-SR', 8);
  await keep(A, 'PWR-715WAC', 1);
  await keep(A, 'EX2300-24P', 2);
  await A.waitForTimeout(2500);
  const design = ann.sent.map((r) => /\/designs\/([0-9A-HJKMNP-TV-Z]{26})/.exec(r.url)?.[1]).find(Boolean);
  check('the design was made', design !== undefined, design);

  // ---- Rob may only receive: the models short, and no button ------------------------------------
  const rob = await open('rob.reece');
  const R = rob.page;
  await onHand(R);
  await R.getByTestId('stock-short').waitFor({ timeout: 15000 });
  await R.waitForTimeout(1500);
  check('someone without Edit is told what is short and offered no order',
    /Below the level you keep/.test(await text(R.getByTestId('stock-short'))) && (await R.getByRole('button', { name: 'Start an order' }).count()) === 0);
  await R.context().close();

  // ---- Bea may edit: Start an order ---------------------------------------------------------------
  const bea = await open('bea.birch');
  const B = bea.page;
  await onHand(B);
  const start = B.getByTestId('stock-short').getByRole('button', { name: 'Start an order' });
  await start.waitFor({ timeout: 15000 });
  await shots(B, 'order-stock');
  const writes = () => bea.sent.filter((r) => r.method === 'POST' && /\/(purchases|purchase-suppliers)(\/|$)/.test(r.url));
  await start.click();
  const form = B.getByTestId('purchase-form');
  await form.waitFor({ timeout: 20000 });
  const lines = form.getByTestId('order-lines');
  const quantity = (model) => lines.getByLabel(`Quantity of ${model}`).inputValue();
  check('a new purchase opens with a line for each model short, counting what is on order',
    (await lines.locator('li').count()) === 2 && (await quantity('SFP-10G-SR')) === '5' && (await quantity('PWR-715WAC')) === '1', await text(lines));
  check('a model its order covers has no line, and nothing has been sent', !/EX2300-24P/.test(await text(lines)) && writes().length === 0);
  await shots(B, 'order-form');
  await input(form, /^Supplier$/).selectOption('new');
  await input(form, 'Supplier’s name').fill('Example Supply');
  await form.getByRole('button', { name: 'Add the purchase' }).click();
  const page = B.getByTestId('purchase-page');
  await page.locator('.purchase__facts').waitFor({ timeout: 20000 });
  await page.getByText('PWR-715WAC').first().waitFor({ timeout: 15000 });
  const saved = await text(page);
  check('saving makes the purchase with both lines', /SFP-10G-SR/.test(saved) && /PWR-715WAC/.test(saved) && !/may not have been/.test(saved), saved.slice(0, 300));
  check('nothing sent to Purchases names the design', writes().length >= 4 && writes().every((r) => !r.url.includes(design) && !r.body.includes(design)), `${writes().length} writes`);
  await shot(B, 'order-saved-light');

  // ---- the team's page ------------------------------------------------------------------------------
  await home(A);
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'Teams' }).click();
  await A.getByRole('button', { name: 'Stores', exact: true }).click();
  const members = A.getByTestId('team-members');
  await members.getByText(NOT_PURCHASES).waitFor({ timeout: 15000 });
  const row = (name) => text(members.locator('li', { hasText: name }));
  check('the member the lead added is said to have no Purchases through the team, and nobody else',
    (await row('Uma Ulm')).includes(NOT_PURCHASES) && !(await row('Tia Tran')).includes(NOT_PURCHASES) && !(await row('Lena Lowe')).includes(NOT_PURCHASES), await text(members));
  await shots(A, 'team');

  const lena = await open('lena.lowe');
  const L = lena.page;
  await home(L);
  await L.getByRole('tab', { name: 'Teams' }).click();
  await L.getByRole('button', { name: 'Stores', exact: true }).click();
  await L.getByTestId('team-history').waitFor({ timeout: 15000 });
  await L.waitForTimeout(1500);
  check('the lead, who is told no grants, sees no note and asks for none',
    !(await text(L.getByTestId('team-page'))).includes(NOT_PURCHASES) && lena.sent.every((r) => !/purchase-grants/.test(r.url)));
  await shot(L, 'team-lead-light');
  await L.context().close();

  // ---- four people's pages ------------------------------------------------------------------------
  const person = async (name) => {
    await A.locator('.org-rail__item', { hasText: 'People' }).click();
    await A.getByRole('button', { name, exact: true }).click();
    const box = A.getByTestId('person-purchases');
    await box.waitFor({ timeout: 15000 });
    await box.getByText('Loading…').waitFor({ state: 'detached', timeout: 15000 });
    return text(box);
  };
  const tia = await person('Tia Tran');
  check('their own level with its end date, and what the team gives',
    /Read, until 31 Mar 2027\./.test(tia) && /Receive from the team Stores, with no end date\./.test(tia), tia);
  await shots(A, 'person');
  const uma = await person('Uma Ulm');
  check('nothing by name, and nothing from a team that does not cover them',
    /Nothing has been given to them by name\./.test(uma) && /Nothing from the team Stores: they were added after it was signed\./.test(uma), uma);
  await shot(A, 'person-not-covered-light');
  const vic = await person('Vic Vale');
  check('access taken away', /No access: it was taken away, and no team gives it back\./.test(vic), vic);
  await shot(A, 'person-taken-away-light');
  const own = await person('Ann Alder');
  check('a Steward of the organisation has Edit without being listed', /is a Steward of the whole organisation, so has Edit without being listed/.test(own), own);
  await shot(A, 'person-steward-light');
  await A.getByTestId('person-purchases').getByRole('button', { name: 'Who can see purchases' }).click();
  await A.getByTestId('purchase-access').getByTestId('grant-row').first().waitFor({ timeout: 15000 });
  check('the link opens Who can see purchases', /Vic Vale/.test(await text(A.getByTestId('purchase-access'))));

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
