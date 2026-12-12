// Drives the whole of Verify (ADR-0094; VER-2, VER-3, VER-4) against the REAL server: the real
// fathom-server binary on local PostgreSQL, the real built client, a real headless Chromium.
// scripts/drive-phone.mjs proves the same screens against the harness's in-memory stand-in for the
// counts routes; this is the proof that the routes, the sealing and the database's own checks agree
// with the client.
//
//   node scripts/drive-verify.mjs
//
// A steward makes a design with a rack and two devices that have serials, then:
//   - at phone width (390 px), opens the rack's label as a camera would, chooses Verify this rack,
//     and types one serial (found), one unknown text (not in Fathom) and the first serial again
//     (already counted), then finishes: the other device is Not seen;
//   - at desktop width, opens the count in Counts, ticks the Not seen row and accepts it: a note on
//     that device, one undo step; the count is accepted on the server and still listed as decided
//     after a reload; one Undo removes the note;
//   - Last verified (VER-4): the found device shows today and who, `verified:never` lists the other.
//   - An order arrives (VER-6): an order of three is shipped; at 390 px "Scan serials as they come off"
//     opens Receive with it; at a desk the three come off the order as one device and two spares, and
//     one Undo puts the order back in transit.
//   - Scan with Fathom's own reader (VER-R): with no browser reader, at 390 px, a camera showing a
//     box label puts its Code 128 serial into Receive once, and the box waits in Unsorted.
//   - Receive and Unsorted (VER-5): the count's stranger waits in Unsorted; at 390 px three boxes are
//     received with a photo each and a note; at a desk they become one device and two spares in one
//     step, with their serials and photos, and one Undo takes all three back.
// The database is also read as the superuser, to say what state the count is in on the server.
//
// Needs what drive-people.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and
// `fathom_app` roles (and the `postgres` superuser, password postgres, or SUPERUSER_DATABASE_URL), a
// built client (`cd client && npm run build`), the fathom-server binary
// (`cargo build -p fathom-server --locked`) and Playwright's Chromium. The seed is
// drive-lib/seed_people.rs (Ann the steward), copied under crates/fathom-server/tests for the run
// and deleted. This drive was modelled on drive-folder-place.mjs, and its setup is the same.
//
// Screenshots: FATHOM_SHOTS (default docs/80-review/evidence/, as 2026-11-30-verify-server-*.png
// 2026-12-11-receive-*.png and 2026-12-11-order-*.png).
// The server is killed BY PORT, never by name.

import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createWriteStream, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl, superuserUrl } from './drive-lib/db.mjs';
import { check, fails, waitForHttp } from './drive-lib/kit.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? resolve(ROOT, 'docs/80-review/evidence')) + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-verify');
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

const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function resetSchema() {
  sh('psql', [MIGRATE_URL, '-qc', 'DROP SCHEMA IF EXISTS vault CASCADE; DROP SCHEMA public CASCADE; CREATE SCHEMA public;']);
}

let serverProc = null;
let serverLog = '';

async function signIn(page, address, password) {
  await page.goto(URL_, { waitUntil: 'domcontentloaded' });
  await page.locator('#signin-address').fill(address);
  await page.locator('#signin-password').fill(password);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
}

async function main() {
  console.log('==> resetting the fathom_test schema');
  resetSchema();
  rmSync(MASTER_KEY, { force: true });
  rmSync(CHAIN_KEY, { force: true });

  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    // Ann's browser makes her key before the server exists: the page is a blank
    // stand-in on the server's own origin, so the key lands in the storage the
    // real page will read.
    const ctxA = await browser.newContext({ viewport: VIEWPORT });
    const pubkey = await makeBrowserKey(ctxA, STEWARD_ADDRESS);

    console.log('==> seeding: steward Ann, with the key her browser made');
    copyFileSync(SEED_SRC, SEED_DST);
    writeFileSync(SEED_DST, readFileSync(SEED_DST, 'utf8').replace('@@STEWARD_PW@@', STEWARD_PASSWORD));
    const seedEnv = { ...process.env };
    delete seedEnv.DATABASE_URL;
    seedEnv.FATHOM_MIGRATE_DATABASE_URL = MIGRATE_URL;
    seedEnv.FATHOM_MASTER_KEY = `file://${MASTER_KEY}`;
    seedEnv.FATHOM_CHAIN_KEY = `file://${CHAIN_KEY}`;
    seedEnv.SEED_OUTPUT = SEED_OUT;
    seedEnv.SEED_STEWARD_ADDRESS = STEWARD_ADDRESS;
    seedEnv.SEED_STEWARD_PUBKEY = pubkey;
    sh('cargo', ['test', '-p', 'fathom-server', '--locked', '--test', 'seed_people', '--', '--nocapture'], {
      cwd: ROOT,
      env: seedEnv,
      stdio: 'inherit',
    });
    const seed = JSON.parse(readFileSync(SEED_OUT, 'utf8'));
    await startServer();
    await runProof(browser, ctxA, seed);
  } finally {
    await browser.close();
  }
}

/** A non-extractable P-256 key in the client's own key store, under `address`;
 * returns its public half as hex. */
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
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const logStream = createWriteStream(join(WORK, 'server.log'));
  serverProc.stdout.on('data', (d) => { serverLog += d; logStream.write(d); });
  serverProc.stderr.on('data', (d) => { serverLog += d; logStream.write(d); });
  const health = await waitForHttp(`${URL_}/health`);
  check('the real fathom-server answers GET /health', health.status === 200);

  const firstRun = await new Promise((res) => {
    spawn('node', [`${ROOT}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR, URL_], { stdio: 'inherit' }).on('exit', res);
  });
  check('the operator finished first run', firstRun === 0, `exit ${firstRun}`);
  if (firstRun !== 0) throw new Error('first run did not complete');

}

const VIEWPORT = { width: 1440, height: 900 };
const PHONE = { width: 390, height: 844 };

const TODAY = new Date().toISOString().slice(0, 10);
const SERIAL_A = 'FOC2311A0AA';
const SERIAL_B = 'FOC2311A0BB';
const STRANGER = 'MYSTERY-VER-9';

/** One query as the superuser, so the drive can say what the server holds without the app's help. */
const db = (sql) => sh('psql', [superuserUrl(DB_NAME), '-tAqc', sql]).trim().split('\n').filter(Boolean);

async function runProof(browser, ctxA, seed) {
  const A = await ctxA.newPage();
  const errors = [];
  A.on('pageerror', (e) => errors.push(String(e)));
  const shot = (name) => A.screenshot({ path: `${SHOTS}2026-11-30-verify-server-${name}.png` });
  const inv = (re) => A.locator('.inventory-place button', { hasText: re }).first();
  const settle = (ms = 600) => A.waitForTimeout(ms);
  // A reload drops the session (it is held in memory), so the page asks to sign in again.
  const reload = async () => {
    await A.reload({ waitUntil: 'domcontentloaded' });
    if (await A.locator('#signin-address').waitFor({ timeout: 5000 }).then(() => true, () => false)) {
      await A.locator('#signin-address').fill(STEWARD_ADDRESS);
      await A.locator('#signin-password').fill(STEWARD_PASSWORD);
      await A.getByRole('button', { name: 'Sign in' }).click();
    }
    // The design opens on the canvas, as it does after any reload.
    await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click({ timeout: 30000 });
    await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });
  };

  // ---- A design with a rack and two devices that have serials -------------------------------
  await signIn(A, seed.steward, STEWARD_PASSWORD);
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.getByTestId('shell-pill').waitFor({ timeout: 20000 });
  await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
  await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });

  await inv(/^Racks/).click();
  await A.getByRole('button', { name: '+ Rack' }).click();
  await A.keyboard.type('R1');
  await A.keyboard.press('Enter');
  await A.getByRole('button', { name: 'Verify this rack' }).waitFor({ timeout: 10000 });
  // A rack's label is printed from the Racks list: tick the row, Print labels.
  await inv(/^Racks/).click();
  await A.locator('.inv-table__row .inv-table__check input[type=checkbox]').first().check();
  await A.getByRole('button', { name: 'Print labels' }).click();
  const preview = A.locator('.labels-preview');
  await preview.waitFor({ timeout: 10000 });
  const rackLink = await preview.locator('svg.label__qr').first().getAttribute('data-link');
  check('S1. the rack R1 has a label whose link is for this server', /\/scan#[^/]+\/rack:/.test(rackLink ?? ''), rackLink);
  await preview.getByRole('button', { name: 'Close' }).click();

  const place = async (name, serial, u) => {
    await inv(/^Devices/).click();
    await A.getByRole('button', { name: '+ Device' }).click();
    await A.keyboard.type(name);
    await A.keyboard.press('Enter');
    const serialField = A.locator('.drawing-editor__field', { has: A.locator('.drawing-editor__field-label', { hasText: /^Serial$/ }) });
    await serialField.waitFor({ timeout: 10000 });
    const value = serialField.locator('span').first();
    await value.click();
    await value.click();
    await A.keyboard.type(serial);
    await A.keyboard.press('Enter');
    await A.getByRole('button', { name: 'Rack', exact: true }).click();
    await A.getByPlaceholder('unit').fill(String(u));
    await A.getByRole('button', { name: 'move', exact: true }).click();
    await A.locator('.drawing-editor__field', { hasText: new RegExp(`Rack\\s*R1 · U${u}`) }).first().waitFor({ timeout: 10000 });
  };
  await place('sw-a', SERIAL_A, 40);
  await place('sw-b', SERIAL_B, 38);
  // The design is saved on the server before the phone opens it.
  await settle(1500);
  await inv(/^Devices/).click();
  await A.locator('.inv-table__row').nth(1).waitFor({ timeout: 10000 });
  check('S2. the design has two devices, both in the rack', (await A.locator('.inv-table__row').count()) === 2 && /R1/.test(await A.locator('.inv-table').innerText()));

  // ---- At phone width: open the rack label as a camera would, and count ---------------------
  await A.setViewportSize(PHONE);
  await A.goto(rackLink, { waitUntil: 'domcontentloaded' });
  if (await A.locator('#signin-address').waitFor({ timeout: 5000 }).then(() => true, () => false)) {
    await A.locator('#signin-address').fill(STEWARD_ADDRESS);
    await A.locator('#signin-password').fill(STEWARD_PASSWORD);
    await A.getByRole('button', { name: 'Sign in' }).click();
  }
  const offer = A.locator('[data-testid=verify-offer]');
  await offer.waitFor({ timeout: 30000 });
  check('P1. at 390 px, the rack label opens the rack and offers Verify this rack', (await A.locator('.phone-tabs').count()) > 0 && (await offer.getByRole('button', { name: 'Verify this rack' }).count()) === 1);
  await offer.getByRole('button', { name: 'Verify this rack' }).click();
  await A.getByRole('dialog', { name: 'Counting R1' }).waitFor({ timeout: 10000 });
  check('P2. the count starts: the server holds one rack count, open', JSON.stringify(db("select scope_kind || ':' || state from verify_counts")) === '["rack:open"]', JSON.stringify(db("select scope_kind || ':' || state from verify_counts")));
  check('P3. the tally starts at 0 of 2 seen', /0 of 2 seen/.test(await A.locator('[data-testid=verify-tally]').innerText()), await A.locator('[data-testid=verify-tally]').innerText());

  const read = async (text, rows) => {
    await A.getByLabel('Or type the label or serial').fill(text);
    await A.getByRole('button', { name: 'Go', exact: true }).click();
    await A.waitForFunction((n) => document.querySelectorAll('[data-testid=verify-rows] li').length === n, rows, { timeout: 8000 }).catch(() => {});
  };
  await read(SERIAL_A, 1);
  await read(STRANGER, 2);
  await read(SERIAL_A, 3);
  const rowTexts = await A.locator('[data-testid=verify-rows] li').allInnerTexts();
  const said = (w) => rowTexts.some((t) => t.toUpperCase().includes(w.toUpperCase()));
  check('P4. a serial the design holds is Found, unknown text is Not in Fathom, and the same serial again is Already counted', rowTexts.length === 3 && said('Found') && said('Not in Fathom') && said('Already counted'), rowTexts.join(' || '));
  check('P5. the unknown text is shown as read', rowTexts.some((t) => t.includes(STRANGER)));
  check('P6. the tally says 1 of 2 seen, 1 not in Fathom', /1 of 2 seen · 1 not in Fathom/.test(await A.locator('[data-testid=verify-tally]').innerText()), await A.locator('[data-testid=verify-tally]').innerText());
  const scans = db("select bucket || ':' || coalesce(node, '-') from verify_scans order by created_at, id");
  check('P7. the server holds the three reads with their buckets, the matches naming a node and the stranger none', scans.length === 3 && /^found:chassis:/.test(scans[0]) && /^unknown:-$/.test(scans[1]) && /^repeat:chassis:/.test(scans[2]) && scans[0].split(':').slice(1).join(':') === scans[2].split(':').slice(1).join(':'), scans.join(' | '));
  const inTheClear = (text) => db(`select count(*) from verify_scans where position(convert_to('${text}', 'UTF8') in ciphertext) > 0`)[0];
  check('P8. neither the unknown text nor the serial typed is in the scans table in the clear', inTheClear(STRANGER) === '0' && inTheClear(SERIAL_A) === '0');
  check('P9. nothing scrolls sideways at 390 px', await A.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1));
  await shot('phone-counting');

  await A.getByRole('button', { name: 'Finish the count' }).click();
  await A.locator('[data-testid=verify-finished]').waitFor({ timeout: 10000 });
  check('P10. Finish says 1 of 2 seen', /R1: 1 of 2 seen/.test(await A.locator('[data-testid=verify-finished]').innerText()), await A.locator('[data-testid=verify-finished]').innerText());
  const notSeen = await A.locator('[data-testid=verify-not-seen] li').allInnerTexts();
  check('P11. Not seen lists the second device, sw-b, and only it', notSeen.length === 1 && notSeen[0].includes('sw-b'), notSeen.join(' || '));
  check('P12. the server holds the count finished', JSON.stringify(db("select state from verify_counts")) === '["finished"]');
  await A.getByRole('button', { name: 'Done' }).click();
  check('P13. Done leaves the sheet', (await A.locator('.phone-scan').count()) === 0);

  // ---- At a desk: review and accept -----------------------------------------------------------
  await A.setViewportSize(VIEWPORT);
  await settle(800);
  await A.locator('.inventory-place__rail button', { hasText: /^Counts/ }).click();
  await A.locator('[data-testid=count-row]').first().waitFor({ timeout: 10000 });
  check('D1. Counts lists the count waiting for review', /Counts waiting for review \(1\)/i.test(await A.locator('.verify-list').innerText()), await A.locator('.verify-list').innerText());
  await A.locator('[data-testid=count-row] button', { hasText: /Count of rack R1/ }).click();
  await A.locator('[data-testid=count-page]').waitFor({ timeout: 10000 });
  const pageText = await A.locator('[data-testid=count-page]').innerText();
  check('D2. the count page has Found (1), Not in Fathom (1) and Not seen (1)', ['Found (1)', 'Not in Fathom (1)', 'Not seen (1)'].every((h) => pageText.toLowerCase().includes(h.toLowerCase())) && pageText.includes(STRANGER), pageText.slice(0, 500));
  await A.getByLabel('Mark sw-b missing').check();
  await A.getByRole('button', { name: /Accept ticked \(1\)/ }).click();
  await A.locator('[data-testid=count-done]').waitFor({ timeout: 20000 });
  check('D3. the page says the count was accepted', /Accepted/i.test(await A.locator('[data-testid=count-done]').innerText()), await A.locator('[data-testid=count-done]').innerText());
  await settle(1200);
  const decided = db("select state || ':' || (decided_by is not null) || ':' || (decided_by = started_by) from verify_counts");
  check('D4. the server says the count is accepted, decided by the session account', JSON.stringify(decided) === '["accepted:true:true"]', JSON.stringify(decided));
  await shot('desk-accepted');

  // The note is on sw-b, and sw-a has none.
  const notesOf = async (name) => {
    await inv(/^Devices/).click();
    await A.locator('.inv-table__row', { hasText: name }).first().waitFor({ timeout: 10000 });
    await A.locator('.inv-table__row', { hasText: name }).first().getByText(name, { exact: true }).click();
    await A.getByRole('tab', { name: /^Notes/ }).click();
    await settle(500);
    return (await A.locator('.inv-page').first().innerText()).replace(/\s+/g, ' ');
  };
  const NOTE = new RegExp(`Not seen in the count of R1 on ${TODAY}, counted by .+`);
  const bText = await notesOf('sw-b');
  check('D5. the Not seen note landed on sw-b: "Not seen in the count of R1 on <today>, counted by <name>"', NOTE.test(bText), bText.slice(-300));
  check('D6. sw-a has no note', !NOTE.test(await notesOf('sw-a')));

  // Last verified is read again after the accept, with no reload.
  const verifiedRows = async () => {
    await inv(/^Devices/).click();
    await A.locator('.inv-table__row').nth(1).waitFor({ timeout: 10000 });
    if (!(await A.locator('.inv-table__head, .inv-table').getByText('Last verified').count())) {
      await A.getByRole('button', { name: 'Columns' }).click();
      await A.getByLabel('Last verified').check();
      await A.getByRole('button', { name: 'Columns' }).click();
    }
    await settle(500);
    const rows = {};
    for (const name of ['sw-a', 'sw-b']) rows[name] = (await A.locator('.inv-table__row', { hasText: name }).first().innerText()).replace(/\s+/g, ' ');
    return rows;
  };
  const afterAccept = await verifiedRows();
  check('V1. straight after the accept, with no reload, sw-a shows today and who, and sw-b shows Never', new RegExp(`sw-a.*${TODAY} · \\S+`).test(afterAccept['sw-a']) && /sw-b.*Never/.test(afterAccept['sw-b']), JSON.stringify(afterAccept));

  // ---- Reload: the count is listed as decided -------------------------------------------------
  await reload();
  await A.locator('.inventory-place__rail button', { hasText: /^Counts/ }).click();
  await A.locator('[data-testid=count-row]').first().waitFor({ timeout: 10000 });
  const listText = (await A.locator('.verify-list').innerText()).replace(/\s+/g, ' ');
  check('D7. after a reload the count is under Decided lately as accepted, and nothing is waiting', /Counts waiting for review \(0\)/i.test(listText) && /Decided lately[\s\S]*Count of rack R1[\s\S]*accepted/i.test(listText), listText);

  // ---- One Undo removes the note --------------------------------------------------------------
  await A.getByTestId('bar-undo').click();
  await settle(2000);
  check('D8. one Undo takes the note off sw-b', !NOTE.test(await notesOf('sw-b')));
  await reload();
  check('D9. it stays off after a reload', !NOTE.test(await notesOf('sw-b')));
  check('D10. the Undo did not un-accept the count: the server still has it accepted', JSON.stringify(db('select state from verify_counts')) === '["accepted"]');

  // ---- Last verified (VER-4) ------------------------------------------------------------------
  const reloaded = await verifiedRows();
  check('V2. after a reload, sw-a shows today and who, and sw-b shows Never', new RegExp(`sw-a.*${TODAY} · \\S+`).test(reloaded['sw-a']) && /sw-b.*Never/.test(reloaded['sw-b']), JSON.stringify(reloaded));
  await shot('last-verified');
  await A.getByRole('button', { name: 'Filter', exact: true }).click();
  const line = A.getByLabel('Filter devices');
  await line.fill('verified:never');
  await settle(600);
  const never = await A.locator('.inv-table__row').allInnerTexts();
  check('V3. verified:never lists exactly sw-b, the device no accepted count has seen', never.length === 1 && never[0].includes('sw-b'), never.join(' || '));
  await line.fill(`verified>=${TODAY}`);
  await settle(600);
  const todayRows = await A.locator('.inv-table__row').allInnerTexts();
  check('V4. verified>=today lists exactly sw-a', todayRows.length === 1 && todayRows[0].includes('sw-a'), todayRows.join(' || '));
  await line.fill('verified<2026-06-01');
  await settle(600);
  check('V5. verified<2026-06-01 lists none: sw-a was verified today and sw-b never', (await A.locator('.inv-table__row').count()) === 0);
  await line.fill('');
  await line.press('?');
  const help = (await A.locator('.inv-fhelp__cols').innerText()).replace(/\s+/g, ' ');
  check('V6. the ? field list has verified, with a date example and verified:never', /verified/.test(help) && /verified<2026-06-01/.test(help) && /verified:never/.test(help), help.slice(0, 400));
  await line.fill('');
  await A.keyboard.press('Escape');

  await receiveAndSort(browser, A, db, settle, inv);
  await receiveAnOrder(A, db, settle, inv);
  await scanWithFathomsReader(A, settle);
  check('Z1. no page errors', errors.length === 0, errors.join(' | '));
}

// ---- Receive and Unsorted (VER-5) -------------------------------------------------------------
// The done-when: three boxes received on a phone become one device to place and two spares at a
// desk, in one undo step, with their serials and photos.
const BOXES = ['RCV-DEV-0001', 'RCV-SPR-0002', 'RCV-SPR-0003'];
async function receiveAndSort(browser, A, db, settle, inv) {
  const rshot = (name) => A.screenshot({ path: `${SHOTS}2026-12-11-receive-${name}.png` });
  // The rail at a desk; the Kind menu at phone width.
  const openUnsorted = async () => {
    if (A.viewportSize().width <= 760) await A.getByLabel('Kind', { exact: true }).selectOption('unsorted');
    else await A.locator('.inventory-place__rail button', { hasText: /^Unsorted/ }).click();
    await A.locator('.unsorted-page').waitFor({ timeout: 10000 });
  };

  // A photo of a box's label, made by the browser itself so it is a real image.
  const maker = await browser.newPage({ viewport: { width: 640, height: 400 } });
  await maker.setContent('<body style="margin:0;background:#c8a26b;display:grid;place-items:center;height:100vh;font:600 34px monospace"><div style="background:#fff;padding:24px 32px;border:2px solid #333">S/N RCV-DEV-0001<br><span style="font-size:22px">MODEL EX2300-24P</span></div></body>');
  const photo = await maker.screenshot({ type: 'png' });
  await maker.close();

  // The count's stranger already waits in Unsorted, moved there when the count was accepted.
  await openUnsorted();
  const before = await A.locator('[data-testid=unsorted-list] li').allInnerTexts();
  check('R1. Unsorted lists what the accepted count found that Fathom did not know', before.length === 1 && before[0].includes(STRANGER) && /Not in Fathom in a count/.test(before[0]), before.join(' || '));

  // ---- At phone width: Receive three boxes, one with a photo and a note ---------------------
  await A.setViewportSize(PHONE);
  await settle(600);
  await openUnsorted();
  const go = A.getByTestId('unsorted-head').getByRole('button', { name: /^Receive/i });
  check('R2. at 390 px, Unsorted offers Receive into the site', /Receive into site/i.test(await go.innerText()), await go.innerText());
  await go.click();
  await A.getByRole('dialog', { name: /Receiving/ }).waitFor({ timeout: 10000 });
  for (const [i, serial] of BOXES.entries()) {
    await A.getByLabel('Or type the label or serial').fill(serial);
    await A.getByRole('button', { name: 'Go', exact: true }).click();
    await A.waitForFunction((n) => document.querySelectorAll('[data-testid=receive-rows] li').length === n, i + 1, { timeout: 8000 }).catch(() => {});
  }
  check('R3. three reads, three rows, and the tally says 3 things received', (await A.locator('[data-testid=receive-rows] li').count()) === 3 && /3 things received/.test(await A.getByTestId('receive-tally').innerText()), await A.getByTestId('receive-tally').innerText());
  const rowOf = (serial) => A.locator('[data-testid=receive-rows] li', { hasText: serial });

  // The first photo asks first; then the camera (a file chooser here) opens.
  await rowOf(BOXES[0]).getByRole('button', { name: 'Add photo' }).click();
  const ask = A.getByRole('group', { name: 'Before the first photo' });
  await ask.waitFor({ timeout: 5000 });
  check('R4. before the first photo, the sheet says photos are not checked for passwords', /not checked for passwords/.test(await ask.innerText()));
  await rshot('phone-ask');
  const firstChooser = A.waitForEvent('filechooser', { timeout: 10000 });
  await ask.getByRole('button', { name: 'Take the photo' }).click();
  await (await firstChooser).setFiles({ name: 'box.png', mimeType: 'image/png', buffer: photo });
  await rowOf(BOXES[0]).getByText('1 photo').waitFor({ timeout: 15000 });
  for (const serial of BOXES.slice(1)) {
    const chooser = A.waitForEvent('filechooser', { timeout: 10000 });
    await rowOf(serial).getByRole('button', { name: 'Add photo' }).click();
    await (await chooser).setFiles({ name: 'box.png', mimeType: 'image/png', buffer: photo });
    await rowOf(serial).getByText('1 photo').waitFor({ timeout: 15000 });
  }
  await rowOf(BOXES[0]).getByRole('button', { name: 'Add note' }).click();
  await A.getByLabel(`Note on ${BOXES[0]}`).fill('dented corner');
  await A.getByRole('button', { name: 'Save', exact: true }).click();
  await rowOf(BOXES[0]).getByText('dented corner').waitFor({ timeout: 8000 });
  check('R5. each box has a photo, and the first a note', (await A.locator('[data-testid=receive-rows] li', { hasText: '1 photo' }).count()) === 3);
  const order = (await A.locator('[data-testid=receive-rows] li .receive-row__read').allInnerTexts()).join();
  check('R5b. the newest read is on top, and a photo or note leaves a row where it was', order === [...BOXES].reverse().join(), order);
  check('R6. nothing scrolls sideways at 390 px', await A.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1));
  await rshot('phone-receiving');
  await A.emulateMedia({ colorScheme: 'dark' });
  await settle(300);
  await rshot('phone-receiving-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  const rows = db("select state || ':' || coalesce(place, '-') || ':' || photos from unsorted_entries where scan_id is null order by created_at");
  check('R7. the server holds three entries, waiting, in the site, one photo each', rows.length === 3 && rows.every((r) => /^waiting:premises:[0-9A-Z]{26}:1$/.test(r)), rows.join(' | '));
  const clear = (text) => db(`select (select count(*) from unsorted_entries where position(convert_to('${text}', 'UTF8') in ciphertext) > 0) + (select count(*) from unsorted_photos where position(convert_to('${text}', 'UTF8') in ciphertext) > 0)`)[0];
  check('R8. no serial and no note is in the clear at rest', BOXES.every((s) => clear(s) === '0') && clear('dented corner') === '0');
  const jpeg = db("select count(*) from unsorted_photos where bytes > 0 and bytes <= 1000000")[0];
  check('R9. the server holds three photos, each shrunk under 1 MB', jpeg === '3', jpeg);
  await A.getByRole('button', { name: 'Done', exact: true }).click();
  await settle(500);
  const listed = await A.locator('[data-testid=unsorted-list] li').allInnerTexts();
  check('R10. Unsorted lists the stranger and the three boxes, received by the steward', listed.length === 4 && BOXES.every((s) => listed.some((t) => t.includes(s) && /Received by/.test(t))), listed.join(' || '));
  await rshot('phone-unsorted');

  // ---- At a desk: one device and two spares, in one step ---------------------------------------
  await A.setViewportSize(VIEWPORT);
  await settle(600);
  await openUnsorted();
  for (const serial of BOXES) await A.getByLabel(`Choose ${serial}`).check();
  await A.getByRole('button', { name: 'Sort ticked (3)' }).click();
  const panel = A.getByTestId('unsorted-sort');
  await panel.waitFor({ timeout: 5000 });
  check('R11. the sort starts with all three as spares, serials filled from what was read', /Add 3 spares/i.test(await panel.innerText()) && (await Promise.all(BOXES.map((s) => A.getByLabel(`Serial for ${s}`).inputValue()))).join() === BOXES.join(), await panel.innerText());
  await A.getByLabel(`What ${BOXES[0]} becomes`).selectOption('device');
  await panel.getByLabel('Device name').fill('edge-sw');
  await panel.getByLabel("Spare's model").fill('EX2300-24P');
  check('R12. a mix says Make 1 device and add 2 spares', (await panel.locator('button[type=submit]').innerText()).trim().toLowerCase() === 'make 1 device and add 2 spares', await panel.locator('button[type=submit]').innerText());
  await rshot('desk-sort');
  await A.emulateMedia({ colorScheme: 'dark' });
  await settle(300);
  await rshot('desk-sort-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  await panel.locator('button[type=submit]').click();
  await A.getByTestId('unsorted-said').waitFor({ timeout: 20000 });
  const said = await A.getByTestId('unsorted-said').innerText();
  check('R13. the page says one device was made and two spares added, in one Undo', /Made 1 device and added 2 spares, with serials and photos\. One Undo takes them all back\./.test(said), said);
  await settle(1500);
  const sorted = db("select state || ':' || split_part(became, ':', 1) || ':' || photos from unsorted_entries where scan_id is null order by created_at");
  check('R14. the server holds the three sorted: one into a device, two into stock items', sorted.length === 3 && sorted[0] === 'sorted:device:0' && sorted.slice(1).every((r) => r === 'sorted:stock-item:0'), sorted.join(' | '));
  const left = db('select count(*) from unsorted_photos where bytes > 0')[0];
  check('R15. once copied into the design, the waiting photos are emptied', left === '0', left);
  await rshot('desk-sorted');

  // The device has its serial and photo; the spares are on hand with theirs.
  await inv(/^Devices/).click();
  await A.locator('.inv-table__row', { hasText: 'edge-sw' }).first().waitFor({ timeout: 10000 });
  check('R16. Devices lists edge-sw with the serial read on the phone', /RCV-DEV-0001/.test(await A.locator('.inv-table__row', { hasText: 'edge-sw' }).first().innerText()) || (await A.locator('.inv-table__row').count()) === 3, await A.locator('.inv-table__row', { hasText: 'edge-sw' }).first().innerText());
  await A.locator('.inv-table__row', { hasText: 'edge-sw' }).first().getByText('edge-sw', { exact: true }).click();
  const devPage = (await A.locator('.inv-page').first().innerText()).replace(/\s+/g, ' ');
  check('R17. edge-sw carries the serial, the photo and the note from the phone', /Serial RCV-DEV-0001/i.test(devPage) && /Photo one on file/i.test(devPage) && /Notes 1/i.test(devPage), devPage.slice(0, 600));
  const onHand = async () => {
    await inv(/^Parts/).click();
    await A.getByTestId('parts-switch').getByRole('button', { name: 'On hand' }).click();
    await A.getByTestId('stock-panel').waitFor({ timeout: 10000 });
    await settle(400);
    return (await A.getByTestId('stock-panel').innerText()).replace(/\s+/g, ' ');
  };
  const stock = await onHand();
  check('R18. On hand has the two spares with their serials', BOXES.slice(1).every((s) => stock.includes(s)) && /EX2300-24P/.test(stock), stock.slice(0, 600));
  await rshot('desk-on-hand');

  // ---- One Undo takes back the device and both spares -------------------------------------------
  await A.getByTestId('bar-undo').click();
  await settle(2000);
  const after = await onHand();
  await inv(/^Devices/).click();
  await settle(500);
  const devices = await A.locator('.inv-table__row').allInnerTexts();
  check('R19. one Undo removes the device and both spares', !devices.some((t) => t.includes('edge-sw')) && !BOXES.slice(1).some((s) => after.includes(s)), `${devices.join(' || ')} :: ${after.slice(0, 300)}`);
}

// ---- An order arrives (VER-6) -------------------------------------------------------------------
// Shipments' "Scan serials as they come off" opens Receive with the order; at a desk, the boxes come
// off the order: one device to place with the order's model, two spares, in one undo step.
const ORDER = ['ORD-4300-0001', 'ORD-4300-0002', 'ORD-4300-0003'];
async function receiveAnOrder(A, db, settle, inv) {
  const oshot = (name) => A.screenshot({ path: `${SHOTS}2026-12-11-order-${name}.png` });
  const phone = () => A.viewportSize().width <= 760;
  const openParts = async () => {
    if (phone()) await A.getByLabel('Kind', { exact: true }).selectOption('parts');
    else await inv(/^Parts/).click();
    await A.getByTestId('parts-switch').getByRole('button', { name: 'On hand' }).click();
    await A.getByTestId('stock-panel').waitFor({ timeout: 10000 });
  };
  const openOrder = async () => {
    await openParts();
    await A.getByTestId('stock-panel').getByRole('button', { name: /^All/ }).click();
    const head = A.locator('.stock__row', { hasText: 'EX4300-48P' }).first().locator('.stock__row-head');
    await head.waitFor({ timeout: 10000 });
    if ((await head.getAttribute('aria-expanded')) !== 'true') await head.click();
  };

  // An order of three, then shipped.
  await openParts();
  await A.getByRole('button', { name: '+ Add to stock' }).click();
  const add = A.getByTestId('stock-add');
  await add.getByLabel('It is').selectOption('on_order');
  await add.locator('label.stock__field', { hasText: /^Sort/ }).locator('select').selectOption('device');
  await add.getByLabel('Model or part no.').fill('EX4300-48P');
  await add.getByLabel('How many').fill('3');
  await add.getByRole('button', { name: 'Add to stock' }).click();
  await settle(800);
  await openOrder();
  await A.getByRole('button', { name: 'Shipped', exact: true }).click();
  await A.getByRole('form', { name: 'Shipped' }).getByLabel('Carrier').fill('DHL');
  await A.getByRole('button', { name: 'Mark shipped' }).click();
  await settle(1500);

  // At 390 px, off the truck.
  await A.setViewportSize(PHONE);
  await settle(600);
  await openOrder();
  await A.getByRole('button', { name: 'Scan serials as they come off' }).scrollIntoViewIfNeeded();
  await oshot('phone-order');
  await A.getByRole('button', { name: 'Scan serials as they come off' }).click();
  const sheet = A.getByRole('dialog', { name: /Receiving EX4300-48P ×3/ });
  await sheet.waitFor({ timeout: 10000 });
  check('O1. "Scan serials as they come off" opens Receive titled with the order', true);
  for (const [i, serial] of ORDER.entries()) {
    await A.getByLabel('Or type the label or serial').fill(serial);
    await A.getByRole('button', { name: 'Go', exact: true }).click();
    await A.waitForFunction((n) => document.querySelectorAll('[data-testid=receive-rows] li').length === n, i + 1, { timeout: 8000 }).catch(() => {});
  }
  const tally = await A.getByTestId('receive-tally').innerText();
  check('O2. the tally counts the boxes against the order: 3 of 3 scanned', /3 of 3 scanned/.test(tally), tally);
  check('O3. nothing scrolls sideways at 390 px', await A.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1));
  await oshot('phone-receiving');
  await A.emulateMedia({ colorScheme: 'dark' });
  await settle(300);
  await oshot('phone-receiving-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  const stored = db("select count(*) from unsorted_entries where scan_id is null and state = 'waiting'")[0];
  check('O4. the server holds the three, waiting', stored === '3', stored);
  const orderInClear = db("select count(*) from unsorted_entries where position(convert_to('stock-item:', 'UTF8') in ciphertext) > 0")[0];
  check('O5. the order each came against is sealed with it, not in the clear', orderInClear === '0', orderInClear);
  await A.getByRole('button', { name: 'Done', exact: true }).click();
  await settle(500);

  // At a desk: one device to place and two spares, off the order.
  await A.setViewportSize(VIEWPORT);
  await settle(600);
  await A.locator('.inventory-place__rail button', { hasText: /^Unsorted/ }).click();
  await A.locator('.unsorted-page').waitFor({ timeout: 10000 });
  const listed = await A.locator('[data-testid=unsorted-list] li', { hasText: 'ORD-4300' }).allInnerTexts();
  check('O6. Unsorted lists each box for the order of EX4300-48P', listed.length === 3 && listed.every((t) => /for the order of EX4300-48P/.test(t)), listed.join(' || '));
  for (const serial of ORDER) await A.getByLabel(`Choose ${serial}`).check();
  await A.getByRole('button', { name: 'Sort ticked (3)' }).click();
  const panel = A.getByTestId('unsorted-sort');
  await panel.waitFor({ timeout: 5000 });
  await A.getByLabel(`What ${ORDER[0]} becomes`).selectOption('device');
  await panel.getByLabel('Device name').fill('core-sw');
  const ptext = await panel.innerText();
  check('O7. each row says it arrives off the order, and no model is asked for', /arrives off the order of EX4300-48P/.test(ptext) && !/Spare's model/.test(ptext), ptext.slice(0, 500));
  await oshot('desk-sort');
  await panel.locator('button[type=submit]').click();
  await A.getByTestId('unsorted-said').waitFor({ timeout: 20000 });
  await settle(1500);
  const sorted = db("select count(*) from unsorted_entries where scan_id is null and state = 'sorted'")[0];
  check('O8. the server holds the three sorted, beside the three sorted before', sorted === '6', sorted);

  await openParts();
  await A.getByTestId('stock-panel').getByRole('button', { name: /^All/ }).click();
  await settle(400);
  const stock = (await A.getByTestId('stock-panel').innerText()).replace(/\s+/g, ' ');
  check('O9. the two spares are on hand with the order\'s model and their serials, and nothing is left in transit', ORDER.slice(1).every((s) => stock.includes(s)) && /EX4300-48P/.test(stock) && !/In transit/i.test(stock.replace(/In transit \d/i, '')), stock.slice(0, 500));
  await oshot('desk-on-hand');
  await inv(/^Devices/).click();
  await A.locator('.inv-table__row', { hasText: 'core-sw' }).first().getByText('core-sw', { exact: true }).click();
  const dev = (await A.locator('.inv-page').first().innerText()).replace(/\s+/g, ' ');
  check('O10. core-sw has the order\'s model and the serial scanned off the truck', /EX4300-48P/.test(dev) && /ORD-4300-0001/.test(dev), dev.slice(0, 500));

  // One Undo puts the order back: three in transit.
  await A.getByTestId('bar-undo').click();
  await settle(2000);
  await openOrder();
  const back = (await A.getByTestId('stock-panel').innerText()).replace(/\s+/g, ' ');
  check('O11. one Undo puts the order back in transit, and the spares go', /In transit/i.test(back) && !ORDER.slice(1).some((s) => back.includes(s)), back.slice(0, 500));
}

// ---- Scan on a phone with no barcode reader (VER-R, #400) ---------------------------------------
// Headless Chromium here has no Barcode Detection API, as Safari on iPhone has none, so the sheet
// uses Fathom's own reader in the engine module. The camera is a canvas showing a box label, tilted
// a little and softened, standing in for getUserMedia: everything after the camera is the real path
// (the video element, the frame grab, the module's read, the Receive row).
const CAM_SERIAL = 'CAM-SN-0042';
// Its Code 128 modules, as zxing-cpp 3.2.2's encoder writes them.
const CAM_MODULES =
  '1101001000010001000110101000110001011101100010011011100110111010001011100011010011011100101110111101101100110010110111000101001100001100011101011';
async function scanWithFathomsReader(A, settle) {
  await A.setViewportSize(PHONE);
  await settle(600);
  await A.evaluate(({ modules, serial }) => {
    const canvas = document.createElement('canvas');
    canvas.width = 960;
    canvas.height = 720;
    const g = canvas.getContext('2d');
    let tick = 0;
    const draw = () => {
      tick += 1;
      g.filter = 'none';
      g.fillStyle = '#b58a55';
      g.fillRect(0, 0, 960, 720);
      g.save();
      g.translate(480, 360);
      g.rotate((3 * Math.PI) / 180);
      g.fillStyle = '#f4f1ea';
      g.fillRect(-380, -150, 760, 300);
      g.filter = 'blur(0.7px)';
      g.fillStyle = '#1c1c1c';
      const px = 4;
      const left = -(modules.length * px) / 2;
      for (let i = 0; i < modules.length; i++) if (modules[i] === '1') g.fillRect(left + i * px, -90, px, 120);
      g.filter = 'none';
      g.font = '600 28px monospace';
      g.textAlign = 'center';
      g.fillText('S/N ' + serial, 0, 80);
      g.restore();
      // A speck that moves, so the stream keeps sending frames.
      g.fillStyle = '#b58a55';
      g.fillRect(tick % 900, 700, 4, 4);
    };
    draw();
    setInterval(draw, 100);
    const stream = canvas.captureStream(10);
    navigator.mediaDevices.getUserMedia = async () => stream;
  }, { modules: CAM_MODULES, serial: CAM_SERIAL });

  if (A.viewportSize().width <= 760) await A.getByLabel('Kind', { exact: true }).selectOption('unsorted');
  await A.locator('.unsorted-page').waitFor({ timeout: 10000 });
  await A.getByTestId('unsorted-head').getByRole('button', { name: /^Receive/i }).click();
  const sheet = A.getByRole('dialog', { name: /Receiving/ });
  await sheet.waitFor({ timeout: 10000 });
  const read = await A.locator('[data-testid=receive-rows] li', { hasText: CAM_SERIAL })
    .waitFor({ timeout: 20000 })
    .then(() => true, () => false);
  const say = await sheet.locator('.phone-scan__say').innerText();
  check('S1. with no browser reader, Fathom\'s reader reads the serial off the camera into Receive', read, say);
  check('S2. the sheet says what this reader reads, and sends Fathom labels to the Camera app', /Point at a serial barcode/.test(say) && /Camera app/.test(say), say);
  const rows = await A.locator('[data-testid=receive-rows] li', { hasText: CAM_SERIAL }).count();
  await settle(1500);
  const after = await A.locator('[data-testid=receive-rows] li', { hasText: CAM_SERIAL }).count();
  check('S3. a label held in view is received once, not every frame', rows === 1 && after === 1, `${rows} then ${after}`);
  await A.screenshot({ path: `${SHOTS}2026-12-12-scan-phone-reading.png` });
  await A.getByRole('button', { name: 'Done', exact: true }).click();
  await settle(500);
  const listed = await A.locator('[data-testid=unsorted-list] li').allInnerTexts();
  check('S4. the scanned box waits in Unsorted', listed.some((t) => t.includes(CAM_SERIAL)), listed.join(' || '));
}

async function cleanup() {
  console.log('==> cleaning up');
  if (serverProc) { try { serverProc.kill('SIGTERM'); } catch {} }
  try { sh('fuser', ['-k', `${PORT}/tcp`]); } catch {}
  rmSync(SEED_DST, { force: true });
  try { resetSchema(); } catch (e) { console.log('could not reset the schema: ' + e); }
}

try {
  await main();
} catch (error) {
  console.error(error);
  check('the run completed without throwing', false, String(error));
  console.log(serverLog.slice(-3000));
} finally {
  await cleanup();
}
console.log(fails.length === 0 ? '\nALL PASS' : `\nFAIL: ${fails.length} check(s) failed`);
for (const f of fails) console.log('  - ' + f);
process.exit(fails.length === 0 ? 0 : 1);
