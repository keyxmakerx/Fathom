// Drives warranty dates (ADR-0110) against the REAL server: the real fathom-server binary on local PostgreSQL, the
// real built client, a real headless Chromium, and a small SMTP relay of this drive's own on loopback.
//
//   node scripts/drive-warranty.mjs
//
// Ann chooses mail at once for a warranty ending, makes a design in each of two folders, sets a date on a device and
// on a spare, fits the spare in a plan and finds its date on the fitted part, copies a date out of a field of her
// own and undoes it, and reads the list on Home > Work. Rob may read one folder of the two. Then the server is
// started again, as an operator restarts it, and the reminder it sends on starting is read off the relay.
//
// Needs what drive-purchases.mjs needs, and empties the database FATHOM_DRIVE_DB names (default fathom_test).
// Screenshots: FATHOM_SHOTS (default docs/80-review/evidence/), as 3-warranty-*.png. Only the server this run
// started is stopped, by its process.

import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails, signIn } from './drive-lib/kit.mjs';
import { addStock, DESK, emptyDatabase, goHome, openOnHand, PHONE, runSeed, startServer, tallShot, text } from './drive-lib/purchasesApp.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? resolve(ROOT, 'docs/80-review/evidence')) + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-warranty');
mkdirSync(SHOTS, { recursive: true });
mkdirSync(WORK, { recursive: true });

const PORT = await freePort();
const SMTP_PORT = await freePort();
const URL_ = `http://127.0.0.1:${PORT}`;
const DB_NAME = process.env.FATHOM_DRIVE_DB ?? 'fathom_test';
const MIGRATE_URL = migrateUrl(DB_NAME);
const MASTER_KEY = join(WORK, 'master.key');
const CHAIN_KEY = join(WORK, 'chain.key');
const PASSWORD = 'people-steward-passphrase-kept-for-this-proof-only';
const ANN = 'ann.alder@northwind.example';
const ROB = 'rob.reece@northwind.example';
const FROM = 'fathom@mail.example';

const day = (n) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let serverProc = null;
const errors = [];
const mails = [];

/** A relay that keeps what it is given: enough of SMTP for one client on this machine. */
function relay() {
  return createServer((socket) => {
    let buffer = '';
    let data = null;
    let to = [];
    socket.setEncoding('utf8');
    socket.on('error', () => {});
    socket.write('220 relay.example ready\r\n');
    socket.on('data', (chunk) => {
      buffer += chunk;
      for (let at = buffer.indexOf('\r\n'); at >= 0; at = buffer.indexOf('\r\n')) {
        const line = buffer.slice(0, at);
        buffer = buffer.slice(at + 2);
        if (data !== null) {
          if (line === '.') {
            mails.push({ to, raw: data.join('\r\n') });
            data = null;
            to = [];
            socket.write('250 kept\r\n');
          } else {
            data.push(line.startsWith('.') ? line.slice(1) : line);
          }
          continue;
        }
        const verb = line.slice(0, 4).toUpperCase();
        if (verb === 'DATA') {
          data = [];
          socket.write('354 go on\r\n');
        } else if (verb === 'QUIT') {
          socket.end('221 bye\r\n');
        } else {
          if (verb === 'RCPT') to.push(line.slice(line.indexOf(':') + 1).replace(/[<>\s]/g, ''));
          socket.write('250 ok\r\n');
        }
      }
    });
  });
}

/** A mail's headers, unfolded, and its parts by content type, decoded. */
function readMail(raw) {
  const split = (s) => {
    const at = s.indexOf('\r\n\r\n');
    return [s.slice(0, at).replace(/\r\n[ \t]+/g, ' '), s.slice(at + 4)];
  };
  const [headers, body] = split(raw);
  const header = (name) => headers.match(new RegExp(`^${name}: (.*)$`, 'mi'))?.[1] ?? '';
  const boundary = header('Content-Type').match(/boundary="?([^";]+)/)?.[1];
  const chunks = boundary ? body.split(`--${boundary}`).slice(1, -1).map((c) => c.replace(/^\r\n/, '')) : [raw];
  const parts = {};
  for (const chunk of chunks) {
    const [head, content] = split(chunk);
    const type = head.match(/^Content-Type: ([^;\r\n]+)/mi)?.[1] ?? 'text/plain';
    parts[type] = /base64/i.test(head) ? Buffer.from(content.replace(/\s+/g, ''), 'base64').toString('utf8') : content;
  }
  return { headers, header, parts };
}

const start = (firstRun) =>
  startServer({
    root: ROOT, serverBin: SERVER_BIN, port: PORT, runtimeUrl: runtimeUrl(DB_NAME), migrateUrl: MIGRATE_URL,
    masterKey: MASTER_KEY, chainKey: CHAIN_KEY, log: join(WORK, 'server.log'), started: (proc) => (serverProc = proc), firstRun,
    env: { FATHOM_PUBLIC_URL: URL_, FATHOM_CI_SMTP: `127.0.0.1:${SMTP_PORT}:${FROM}` },
  });

async function stopServer() {
  if (serverProc === null || serverProc.exitCode !== null) return;
  const gone = new Promise((done) => serverProc.once('exit', done));
  serverProc.kill('SIGTERM');
  await gone;
}

async function main() {
  console.log(`==> resetting the ${DB_NAME} schema`);
  emptyDatabase(MIGRATE_URL, [MASTER_KEY, CHAIN_KEY]);
  runSeed({ root: ROOT, name: 'seed_warranty', replace: { PW: PASSWORD }, env: {}, migrateUrl: MIGRATE_URL, masterKey: MASTER_KEY, chainKey: CHAIN_KEY, output: join(WORK, 'seed.json') });
  const smtp = relay();
  await new Promise((done) => smtp.listen(SMTP_PORT, '127.0.0.1', done));
  let browser = null;
  try {
    await start(true);
    browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
    await runProof(browser);
    check('no page raised an error', errors.length === 0, errors.join(' ; ').slice(0, 600));
  } catch (error) {
    const pages = browser?.contexts().flatMap((c) => c.pages()) ?? [];
    for (const [i, page] of pages.entries()) await page.screenshot({ path: join(WORK, `stopped-${i}.png`), fullPage: true }).catch(() => {});
    console.log(`screens at the stop are in ${WORK}`);
    for (const e of errors) console.log('page error: ' + e.slice(0, 1500));
    throw error;
  } finally {
    await browser?.close();
    await stopServer();
    smtp.close();
    rmSync(join(WORK, 'seed.json'), { force: true });
  }
}

// ---- helpers over the page ----------------------------------------------------------------------

/** Light and dark at the desk and at phone width, and no sideways scroll on the phone. `of` pictures one part of a
 * page that scrolls as a whole, in a window tall enough to hold it, so that nothing pinned lies over it. */
async function shots(page, name, of) {
  const picture = async (path, viewport) => {
    if (!of) return tallShot(page, path, viewport);
    await page.setViewportSize({ width: viewport.width, height: 3000 });
    await page.waitForTimeout(250);
    await of.screenshot({ path });
    await page.setViewportSize(viewport);
  };
  for (const scheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme: scheme });
    await picture(`${SHOTS}3-warranty-${name}-${scheme}.png`, DESK);
    await page.setViewportSize(PHONE);
    await picture(`${SHOTS}3-warranty-${name}-phone-${scheme}.png`, PHONE);
    const wide = await page.evaluate(() => {
      const over = ['.home__centre', '.inventory-place__main', '.account-screen'].map((s) => document.querySelector(s)).map((el) => (el ? el.scrollWidth - el.clientWidth : 0));
      return Math.max(document.documentElement.scrollWidth - window.innerWidth, ...over);
    });
    check(`${name} at phone width does not scroll sideways (${scheme})`, wide <= 1, `${wide}px`);
    await page.setViewportSize(DESK);
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

/** A new design in `folder`, renamed, its canvas open. */
async function newDesign(page, folder, name) {
  await goHome(page);
  await page.locator('.home__scope-heading', { hasText: folder }).first().getByRole('button', { name: 'New design' }).click();
  await page.locator('.drawing').waitFor({ timeout: 20000 });
  await page.getByTestId('shell-rename-pencil').click();
  await page.getByTestId('shell-rename-input').fill(name);
  await page.getByTestId('shell-rename-input').press('Enter');
  await page.getByTestId('shell-rename-input').waitFor({ state: 'detached' });
}

/** A model from the equipment list, dropped on the rack `slot` places down. */
async function drop(page, model, slot) {
  const rail = page.getByRole('button', { name: 'Open the equipment list' });
  if ((await rail.count()) > 0) await rail.click();
  const item = page.locator('.drawing-palette__item--model', { hasText: model }).first();
  await item.waitFor({ timeout: 15000 });
  const rack = page.locator('.drawing-rack__frame').first();
  const box = await rack.boundingBox();
  const before = await page.locator('.react-flow__node-chassis').count();
  await page.evaluate(
    ([i, r, x, y]) => {
      const dt = new DataTransfer();
      i.dispatchEvent(new DragEvent('dragstart', { bubbles: true, cancelable: true, dataTransfer: dt }));
      r.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: dt, clientX: x, clientY: y }));
      r.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt, clientX: x, clientY: y }));
    },
    [await item.elementHandle(), await rack.elementHandle(), box.x + box.width / 2, box.y + 30 + slot * 140],
  );
  await page.waitForFunction((n) => document.querySelectorAll('.react-flow__node-chassis').length > n, before);
}

async function inventory(page, kind) {
  const rail = page.locator('.inventory-place__rail');
  for (let go = 0; go < 4 && !(await rail.isVisible()); go += 1) {
    await page.locator('.shell-bar__tab', { hasText: 'Inventory' }).click({ timeout: 30000 });
    await rail.waitFor({ timeout: 5000 }).catch(() => {});
  }
  await rail.locator('button', { hasText: new RegExp(`^${kind}`) }).first().click();
}

/** Names the device `from` the top of the rack on the canvas (0 is the highest), in the panel beside it. */
async function nameDevice(page, from, name) {
  const nodes = page.locator('.react-flow__node-chassis');
  const tops = [];
  for (let i = 0; i < (await nodes.count()); i += 1) tops.push([(await nodes.nth(i).boundingBox()).y, i]);
  await nodes.nth(tops.sort((a, b) => a[0] - b[0])[from][1]).click();
  // Once the details panel is open it follows the selection, and no card is shown.
  const title = page.locator('.dev-panel__name:visible');
  await title.waitFor({ timeout: 2000 }).catch(() => page.getByRole('button', { name: /^details$/i }).last().click());
  await title.waitFor({ timeout: 10000 });
  await title.locator('span').first().click();
  await title.locator('span').first().click();
  await title.locator('input').fill(name);
  await title.locator('input').press('Enter');
  await title.getByText(name, { exact: true }).waitFor({ timeout: 10000 });
  await page.locator('.react-flow__pane').click({ position: { x: 40, y: 400 } });
}

/** The page of the device whose list row says `words`. */
async function openDevice(page, words) {
  await inventory(page, 'Devices');
  await page.getByRole('row').filter({ hasText: words }).first().getByText(words, { exact: true }).first().click();
  await page.getByTestId('warranty-field').first().waitFor({ timeout: 15000 });
}

const warrantyField = (page) => page.getByTestId('warranty-field').first();

async function setDeviceWarranty(page, date) {
  const value = warrantyField(page).locator('.warranty-value > span').first();
  await value.click();
  await value.click();
  const box = warrantyField(page).locator('input[type=date]');
  await box.fill(date);
  await box.press('Enter');
}

async function warrantiesOnHome(page) {
  await goHome(page);
  await page.getByRole('tab', { name: 'Work', exact: true }).first().click();
  const section = page.getByTestId('warranties');
  await section.locator('[data-testid=warranty-row], .empty-state').first().waitFor({ timeout: 15000 });
  return section;
}

const rows = async (section) => (await section.getByTestId('warranty-row').allInnerTexts()).map((t) => t.replace(/\s+/g, ' '));

// ---- the proof ----------------------------------------------------------------------------------

async function runProof(browser) {
  const open = async () => {
    const context = await browser.newContext({ viewport: DESK, deviceScaleFactor: 2, timezoneId: 'UTC', locale: 'en-GB' });
    const page = await context.newPage();
    page.on('pageerror', (e) => errors.push(String(e.stack ?? e)));
    return page;
  };
  const A = await open();
  await signIn(A, `${URL_}/#account-mail`, ANN, PASSWORD, { settled: A.getByTestId('account-mail-choices') });

  // ---- the setting ------------------------------------------------------------------------------
  const choice = () => A.getByRole('radiogroup', { name: 'A warranty is ending' });
  check('Mail offers "A warranty is ending", daily by default', await choice().locator('input[value="digest"]').isChecked());
  const panel = await text(A.getByTestId('account-mail'));
  check('and says which items and when', /Items in designs you can draw in, 30 days and 7 days before the end\./.test(panel));
  await choice().locator('input[value="now"]').check();
  await A.getByText('Saved.').waitFor({ timeout: 10000 });
  await A.goto(`${URL_}/#account-mail`);
  await A.reload();
  await A.getByTestId('account-mail-choices').waitFor({ timeout: 20000 });
  check('the choice is kept', await choice().locator('input[value="now"]').isChecked());
  await shots(A, 'setting', A.getByTestId('account-mail'));
  await A.goto(URL_);

  // ---- a device's date --------------------------------------------------------------------------
  await newDesign(A, 'Head office', 'Head office network');
  await drop(A, 'EX4300-48P', 0);
  await drop(A, 'EX2300-48P', 2);
  await nameDevice(A, 0, 'sw-a1');
  await nameDevice(A, 1, 'sw-a2');
  await openDevice(A, 'sw-a1');
  await setDeviceWarranty(A, day(-3));
  check('a device takes a date, and says when it has passed', /Ended 3 days ago/.test(await text(warrantyField(A))), await text(warrantyField(A)));
  await warrantyField(A).getByRole('button', { name: 'Clear the warranty date' }).click();
  check('Clear takes it away', !/Ended/.test(await text(warrantyField(A))) && (await warrantyField(A).getByRole('button').count()) === 0, await text(warrantyField(A)));
  await setDeviceWarranty(A, day(-3));
  await shots(A, 'device');

  // ---- a spare's date, and fitting the spare ----------------------------------------------------
  await openOnHand(A);
  await addStock(A, { state: 'spare', sort: 'power_supply', model: 'DEMO-PSU-715', count: 1 });
  await A.getByTestId('stock-list').getByRole('button').filter({ hasText: 'DEMO-PSU-715' }).first().click();
  const detail = A.getByTestId('stock-item-detail');
  await detail.getByLabel('Serial', { exact: true }).fill('DEMO-PSU-0007');
  await detail.getByLabel('Note').fill('Bought from Example Supply');
  await detail.getByLabel('Warranty ends').fill(day(7));
  await detail.getByRole('button', { name: 'Save', exact: true }).click();
  await detail.locator('.warranty-soon').waitFor({ timeout: 10000 });
  check('a spare takes a date, and says it is close', /Ends in 7 days/.test(await text(detail)), await text(detail.locator('.warranty-soon')));
  await shots(A, 'spare');

  await A.locator('.shell-bar__tab', { hasText: 'Canvas' }).click();
  const highest = await A.locator('.react-flow__node-chassis').evaluateAll((els) => els.map((e, i) => [e.getBoundingClientRect().y, i]).sort((a, b) => a[0] - b[0])[0][1]);
  await A.locator('.react-flow__node-chassis').nth(highest).click({ button: 'right' });
  await A.locator('.drawing-context-menu__item', { hasText: 'Plan a change' }).click();
  const form = A.getByTestId('plans-add-step');
  await form.getByTestId('plans-kinds').locator('[data-kind=swap]').click();
  const pick = async (label, re) => {
    const select = form.getByLabel(label, { exact: true });
    const options = await select.locator('option').allInnerTexts();
    const at = options.findIndex((o) => re.test(o));
    if (at < 0) throw new Error(`no option ${re} under ${label}: ${options.join(' | ')}`);
    await select.selectOption({ index: at });
  };
  await pick('Device', /sw-a1/);
  await pick('Part', /Power supply/);
  await pick('From stock', /DEMO-PSU-715/);
  await form.getByRole('button', { name: 'Add step' }).click();
  await A.getByTestId('plans-step').first().waitFor();
  await A.getByRole('button', { name: 'Start the maintenance' }).click();
  await A.getByRole('button', { name: 'Mark done' }).click();
  await A.getByRole('button', { name: 'Keep as a spare' }).click();
  await A.getByRole('button', { name: 'Mark done' }).click();
  await A.getByTestId('plans-panel').locator('.plans-chip').first().click();
  await A.getByRole('button', { name: 'Record', exact: true }).click();
  await A.waitForFunction(() => document.querySelector('[data-testid=plans-panel]')?.getAttribute('data-stage') === 'recorded');
  await A.getByTestId('plans-band').getByRole('button', { name: 'Close plan' }).click();
  await openOnHand(A);
  check('the spare left stock', (await A.getByTestId('stock-list').getByRole('button').filter({ hasText: 'DEMO-PSU-0007' }).count()) === 0);
  await openDevice(A, 'sw-a1');
  // A supply's own details are with the device's ports.
  await A.locator('.inventory-place').getByRole('tab', { name: /^Ports/ }).click();
  const supply = A.locator('.inventory-place .drawing-editor__field', { has: A.locator('.drawing-editor__field-label', { hasText: /^Power$/ }) }).first();
  await supply.waitFor({ timeout: 10000 });
  const supplies = await text(supply);
  check('the fitted supply has the date the spare had', /DEMO-PSU-0007/.test(supplies) && /Ends in 7 days/.test(supplies), supplies);
  await supply.scrollIntoViewIfNeeded();
  await tallShot(A, `${SHOTS}3-warranty-supply.png`, DESK);

  // ---- copy across from a field of her own ------------------------------------------------------
  await openDevice(A, 'sw-a2');
  const main = A.locator('.inventory-place');
  // A device's own fields are with its notes.
  await main.getByRole('tab', { name: /^Notes/ }).click();
  await main.getByRole('button', { name: /Add a field/ }).first().click();
  await main.getByLabel('Field name').fill('Warranty end');
  await main.getByLabel('Field type').selectOption('date');
  await main.getByRole('button', { name: 'Add field' }).click();
  const own = main.locator('.drawing-editor__field', { has: A.locator('.drawing-editor__field-label', { hasText: /^Warranty end(?!s)/ }) });
  await own.waitFor({ timeout: 10000 });
  const cell = own.locator(':scope > span').first();
  await cell.click();
  await cell.click();
  await own.locator('input').fill(day(40));
  await own.locator('input').press('Enter');
  await inventory(A, 'Devices');
  const offer = A.getByTestId('warranty-copy');
  await offer.waitFor({ timeout: 10000 });
  check('the offer counts the dates to copy', /copy 1 date into warranty ends/i.test(await text(offer)), await text(offer));
  await shots(A, 'copy');
  await offer.getByRole('button').click();
  await offer.waitFor({ state: 'detached', timeout: 10000 });
  await openDevice(A, 'sw-a2');
  await main.getByRole('tab', { name: 'Details', exact: true }).click();
  check('one press copies it', /Ends in|[0-9]{4}/.test(await text(warrantyField(A))) && (await warrantyField(A).getByRole('button', { name: 'Clear the warranty date' }).count()) === 1, await text(warrantyField(A)));
  await main.getByRole('tab', { name: /^Notes/ }).click();
  check('the field of her own stays', (await own.count()) === 1 && /[0-9]{4}-/.test(await text(own)), await text(own));
  await main.getByRole('tab', { name: 'Details', exact: true }).click();
  await A.locator('.shell-bar').getByRole('button', { name: 'Undo', exact: true }).click();
  await warrantyField(A).getByRole('button', { name: 'Clear the warranty date' }).waitFor({ state: 'detached', timeout: 10000 });
  await inventory(A, 'Devices');
  await offer.waitFor({ timeout: 10000 });
  check('one undo takes it back, and the offer returns', /copy 1 date/i.test(await text(offer)), await text(offer));
  await offer.getByRole('button').click();
  await offer.waitFor({ state: 'detached', timeout: 10000 });

  // ---- a second design, in the other folder -----------------------------------------------------
  await newDesign(A, 'Depot', 'Depot network');
  await drop(A, 'EX2300-48P', 0);
  await nameDevice(A, 0, 'sw-depot');
  await openDevice(A, 'sw-depot');
  await setDeviceWarranty(A, day(20));
  await A.waitForTimeout(2500);

  // ---- the list ---------------------------------------------------------------------------------
  let section = await warrantiesOnHome(A);
  // The list is read once when the tab opens; a design saved a moment ago is indexed by that read.
  for (let go = 0; go < 8 && !((await section.getByTestId('warranty-row').count()) === 4 && !/behind|not yet/i.test(await text(section))); go += 1) {
    await A.waitForTimeout(2000);
    await A.reload();
    section = await warrantiesOnHome(A);
  }
  const all = await rows(section);
  check('every dated item is listed, soonest first', all.length === 4 && /sw-a1.*Ended 3 days ago/.test(all[0]) && /Ends in 7 days/.test(all[1]) && /sw-depot.*Ends in 20 days/.test(all[2]) && /sw-a2.*Ends in 40 days/.test(all[3]), all.join(' / '));
  check('each says its design', /Head office network/.test(all[0]) && /Depot network/.test(all[2]));
  await section.scrollIntoViewIfNeeded();
  await shots(A, 'list');
  await section.getByTestId('warranty-row').filter({ hasText: 'sw-depot' }).getByRole('button').click();
  await A.locator('.inventory-place').getByText('sw-depot', { exact: true }).first().waitFor({ timeout: 20000 });
  await warrantyField(A).waitFor({ timeout: 15000 });
  check('a row opens the device where it is', /Ends in 20 days/.test(await text(warrantyField(A))));

  await A.goto(`${URL_}/#work`);
  await A.reload();
  await A.getByTestId('warranties').getByTestId('warranty-row').first().waitFor({ timeout: 20000 });
  check("the mail's #work link opens the list, signed in", true);
  const fresh = await open();
  await signIn(fresh, `${URL_}/#work`, ANN, PASSWORD, { settled: fresh.getByTestId('warranties').getByTestId('warranty-row').first() });
  check("and after signing in", (await fresh.getByTestId('warranty-row').count()) === 4);
  await fresh.context().close();

  // ---- Rob reads one folder of the two ----------------------------------------------------------
  const R = await open();
  await signIn(R, URL_, ROB, PASSWORD);
  const robs = await warrantiesOnHome(R);
  const seen = await rows(robs);
  check('someone who reads one design of the two sees only its item', seen.length === 1 && /sw-depot/.test(seen[0]) && !/Head office/.test(await text(robs)), seen.join(' / '));
  await tallShot(R, `${SHOTS}3-warranty-list-reader.png`, DESK);
  await robs.getByTestId('warranty-row').getByRole('button').click();
  await R.locator('.inventory-place').getByText('sw-depot', { exact: true }).first().waitFor({ timeout: 20000 });
  await warrantyField(R).waitFor({ timeout: 15000 });
  check('and is shown the date, with nothing to change it', /Ends in 20 days/.test(await text(warrantyField(R))) && (await warrantyField(R).getByRole('button').count()) === 0);
  await R.context().close();
  await A.context().close();

  // ---- the reminder -----------------------------------------------------------------------------
  // Other mail (a new authenticator app, say) is not this drive's; only what speaks of a warranty is.
  const reminders = () => mails.filter((m) => /warranty/i.test(readMail(m.raw).header('Subject')));
  check('no reminder has been sent yet', reminders().length === 0, String(reminders().length));
  console.log('==> restarting the server: the warranty pass runs when it starts');
  await stopServer();
  await start(false);
  for (let go = 0; go < 90 && reminders().length === 0; go += 1) await sleep(1000);
  await sleep(22000);
  // When nothing arrives, the server's own words about mail say why.
  const why = () => readFileSync(join(WORK, 'server.log'), 'utf8').split('\n').filter((l) => /mail|smtp/i.test(l)).slice(-2).join(' | ');
  const got = reminders();
  check('one reminder is sent, to the one who can draw', got.length === 1 && got[0].to.join() === ANN, got.length === 0 ? why() : got.map((m) => m.to.join()).join(' ; '));
  if (got.length === 0) return;
  const mail = readMail(got[0].raw);
  const words = mail.parts['text/plain'] ?? '';
  const html = mail.parts['text/html'] ?? '';
  writeFileSync(join(WORK, 'reminder.eml'), got[0].raw);
  const line = '2 items have a warranty ending in the next 30 days, 1 of them in the next 7.';
  check('its subject is the two counts', mail.header('Subject') === line, mail.header('Subject'));
  check('its text says the counts and links to the list', words.startsWith(line) && words.includes(`${URL_}/#work`) && words.includes(`${URL_}/#account-mail`), words);
  check('it has an HTML part saying the same', html.includes(line) && html.includes(`${URL_}/#work`));
  check('it can be turned off in one press', mail.header('List-Unsubscribe').includes('/mail/off/') && mail.header('List-Unsubscribe-Post') === 'List-Unsubscribe=One-Click');
  check('it threads on nothing', mail.header('References') === '');
  // The reader's own address is in To and names the organisation's domain; nothing else may name anything.
  const said = [mail.headers.replace(/^To: .*$/m, ''), words, html].join('\n');
  const secret = ['EX4300', 'EX2300', 'DEMO-PSU', 'sw-a1', 'sw-a2', 'sw-depot', 'Head office', 'Depot', 'Northwind', 'Example Supply', 'Rack 1'];
  const named = secret.filter((s) => said.toLowerCase().includes(s.toLowerCase()));
  check('no item, model, serial, place, design, organisation or supplier is in its headers or body', named.length === 0, named.join(', '));

  const M = await open();
  await M.setViewportSize({ width: 700, height: 420 });
  const escape = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');
  const top = ['From', 'To', 'Subject'].map((h) => `${h}: ${mail.header(h)}`).join('\n');
  await M.setContent(`<pre style="font:13px monospace;white-space:pre-wrap;margin:16px">${escape(`${top}\n\n${words}`)}</pre>`);
  await M.screenshot({ path: `${SHOTS}3-warranty-mail-text.png`, fullPage: true });
  await M.setContent(`<meta charset="utf-8"><body style="margin:16px;font-family:sans-serif">${html}</body>`);
  await M.screenshot({ path: `${SHOTS}3-warranty-mail-html.png`, fullPage: true });
  await M.context().close();
}

await main();
if (fails.length > 0) {
  console.log(`\n${fails.length} FAILED:\n  ${fails.join('\n  ')}`);
  process.exit(1);
}
console.log('\nall checks passed');
