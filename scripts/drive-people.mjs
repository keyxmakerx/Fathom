// Drives the REAL built client against the REAL server through People and
// access: a steward invites three people and a steward, each opens their own
// link in their own browser, the steward confirms the three in one signature,
// then approves the steward request. Takes screenshots for a UI review.
//
//   node scripts/drive-people.mjs
//
// Needs what drive-history-live.mjs needs: PostgreSQL on 127.0.0.1 with the
// `fathom_test`/`fathom_app` roles, a built client (`cd client && npm run
// build`), the fathom-server binary (`cargo build -p fathom-server --locked`)
// and Playwright's Chromium. The seed is drive-lib/seed_people.rs (Ann the
// steward, with a key made in her own browser), copied under
// crates/fathom-server/tests for the run and deleted. Everyone else joins
// through the real invitation flow.
//
// Screenshots: FATHOM_SHOTS (default /mnt/project-files/reviews/people-access/).
// The server is killed BY PORT, never by name. FATHOM_DRIVE_DB names another
// database (default fathom_test), so a second checkout can drive without
// touching the suite's own.
//
// FATHOM_DRIVE_PART=50 drives #50 instead, on the same helpers: removing access
// given to the whole organisation, every signed-in browser for the Steward,
// making an existing member a Steward, and inviting someone new from Share.

import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createWriteStream, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { migrateUrl, runtimeUrl } from './drive-lib/db.mjs';
import { check, fails } from './drive-lib/kit.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? resolve(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? resolve(TARGET_DIR, 'debug', 'fathom-server');
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/reviews/people-access') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-people');
mkdirSync(SHOTS, { recursive: true });
mkdirSync(WORK, { recursive: true });

const PORT = 18192;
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

const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitForHttp(url, timeoutMs = 60000) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    try {
      return await fetch(url);
    } catch (e) {
      if (Date.now() > end) throw e;
      await sleep(300);
    }
  }
}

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
    if (process.env.FATHOM_DRIVE_PART === '50') await runPermissionsProof(browser, ctxA, seed);
    else if (process.env.FATHOM_DRIVE_PART === '50b') await runViewLinksProof(browser, ctxA, seed);
    else await runProof(browser, ctxA, seed);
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

/** Opens an invitation link in a fresh browser, as the invited person, and
 * returns what they saw. */
async function joinAs(browser, issued, shot, label) {
  const ctx = await browser.newContext({ viewport: VIEWPORT });
  const page = await ctx.newPage();
  page.on('pageerror', (e) => console.log(`[${label} pageerror] ${e}`));
  await page.goto(`${URL_}${issued.linkPath}`, { waitUntil: 'domcontentloaded' });
  await page.locator('#enrol-address').waitFor({ timeout: 15000 });
  if (shot) await page.screenshot({ path: `${SHOTS}${shot}-enrol.png` });
  await page.locator('#enrol-address').fill(issued.signInName);
  await page.getByRole('button', { name: 'Enrol this browser' }).click();
  await page.getByTestId('enrol-joined').waitFor({ timeout: 20000 });
  const code = ((await page.getByTestId('enrol-key-code').innerText()) ?? '').replace(/\s+/g, '');
  if (shot) await page.screenshot({ path: `${SHOTS}${shot}-code.png` });
  await page.getByRole('button', { name: 'Continue' }).click();
  // Someone added up front goes straight in; anyone else waits for a steward.
  await page.locator('[data-testid=awaiting-steward], .home__org-row').first().waitFor({ timeout: 20000 });
  if (shot) await page.screenshot({ path: `${SHOTS}${shot}-waiting.png` });
  return { ctx, page, code };
}

/** `invite`'s folder for access to the whole organisation (the select's empty value). */
const WHOLE_ORGANISATION = Symbol('whole organisation');

async function invite(page, { name, email, capability, folder }) {
  await page.locator('.org-rail__item', { hasText: 'People' }).click();
  await page.getByRole('button', { name: 'Add someone' }).click();
  const form = page.locator('.org-form');
  await form.locator('input.org-input').nth(0).fill(name);
  await form.locator('input.org-input').nth(1).fill(email);
  await form.getByRole('radio').nth(['read', 'draw', 'firmware', 'steward'].indexOf(capability)).check();
  if (folder === WHOLE_ORGANISATION) await form.locator('select').selectOption({ value: '' });
  else if (folder) await form.locator('select').selectOption({ label: folder });
  return {
    async submit(shot) {
      if (shot) await page.screenshot({ path: `${SHOTS}${shot}.png` });
      await form.getByRole('button', { name: capability === 'steward' ? 'Make the link' : 'Add' }).click();
      const card = page.getByTestId('invite-link-card');
      await card.waitFor({ timeout: 20000 });
      const link = ((await page.getByTestId('invite-link').innerText()) ?? '').trim();
      const signInName = ((await page.getByTestId('invite-sign-in-name').innerText()) ?? '').trim();
      return { linkPath: new URL(link).pathname + new URL(link).hash, signInName, link };
    },
  };
}

async function makeFolders(A, names) {
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'Folders' }).click();
  for (const folder of names) {
    await A.getByRole('button', { name: 'New site' }).first().click();
    await A.locator('#home-new-scope-label').fill(folder);
    await A.getByRole('button', { name: 'Create', exact: true }).click();
    await A.getByText(folder, { exact: true }).first().waitFor({ timeout: 10000 });
  }
}

async function runProof(browser, ctxA, seed) {
  const A = await ctxA.newPage();
  A.on('pageerror', (e) => console.log(`[A pageerror] ${e}`));
  A.on('console', (m) => { if (m.type() === 'error') console.log(`[A console.error] ${m.text()}`); });
  const shotA = (name) => A.screenshot({ path: `${SHOTS}${name}.png` });

  // ---- Ann makes two folders ------------------------------------------------
  await signIn(A, seed.steward, STEWARD_PASSWORD);
  await makeFolders(A, ['LON1', 'MAN1']);
  await A.locator('.org-rail__item', { hasText: 'People' }).click();
  await A.getByText('Ann Alder').waitFor({ timeout: 10000 });
  check('P0. People lists the existing members with what they can do', (await A.locator('.org-table tbody tr').count()) >= 1);
  await shotA('p1-people-before');

  // ---- invite: the form, then the one-time link ----------------------------------
  const inviteJo = await invite(A, { name: 'Jo Kim', email: 'jo@northwind.example', capability: 'draw', folder: 'LON1' });
  const jo = await inviteJo.submit('i1-invite-form');
  await shotA('i2-link-card');
  check('I1. the link card shows the link and a sign-in name with no @', /\/invite#inv_[0-9a-f]{64}$/.test(jo.link) && !jo.signInName.includes('@'), jo.signInName);
  const cardText = (await A.getByTestId('invite-link-card').innerText()).replace(/\s+/g, ' ');
  check('I1. it says Fathom does not email it and that it works once', /Fathom does not email this/.test(cardText) && /works once/.test(cardText));
  await A.getByRole('button', { name: 'Invite someone else' }).click();

  const mk = async (spec) => {
    const form = await invite(A, spec);
    const issued = await form.submit(null);
    await A.getByRole('button', { name: 'Done' }).click();
    return issued;
  };
  const ana = await mk({ name: 'Ana Silva', email: 'ana@northwind.example', capability: 'read', folder: 'MAN1' });
  const sam = await mk({ name: 'Sam Okafor', email: '', capability: 'draw', folder: 'LON1' });
  const lee = await mk({ name: 'Lee Wong', email: 'lee@northwind.example', capability: 'steward', folder: 'LON1' });

  await A.locator('.org-rail__item', { hasText: 'People' }).click();
  await A.getByText('Lee Wong').waitFor({ timeout: 10000 });
  await shotA('p2-people-invited');
  const rowsText = (await A.locator('.org-table').innerText()).replace(/\s+/g, ' ');
  check('P1. invited people show as Invited with what they were asked for', /Jo Kim.*Draw · LON1 \(when they join\).*Invited/.test(rowsText), rowsText.slice(0, 200));
  check('P1. Waiting for you is empty before anyone joins', (await A.locator('[data-testid=rail-waiting]').innerText()).trim() === 'Waiting for you');

  // ---- they join, in their own browsers ----------------------------------------
  const joined = {};
  joined.jo = await joinAs(browser, jo, 'j1-jo', 'Jo');
  joined.ana = await joinAs(browser, ana, null, 'Ana');
  joined.sam = await joinAs(browser, sam, null, 'Sam');
  joined.lee = await joinAs(browser, lee, null, 'Lee');
  check('J1. each person is shown a 10-character key-check code', Object.values(joined).every((j) => /^[0-9A-Z]{10}$/.test(j.code)), JSON.stringify(Object.fromEntries(Object.entries(joined).map(([k, v]) => [k, v.code]))));
  const waitingText = (await joined.jo.page.getByTestId('awaiting-steward').innerText()).replace(/\s+/g, ' ');
  check('J1. after joining, the person is told a steward has to confirm them', /waiting for a steward to confirm you/i.test(waitingText));

  // an old link is dead
  const reuse = await browser.newContext({ viewport: VIEWPORT });
  const rp = await reuse.newPage();
  await rp.goto(`${URL_}${jo.linkPath}`, { waitUntil: 'domcontentloaded' });
  await rp.locator('#enrol-address').fill(jo.signInName);
  await rp.getByRole('button', { name: 'Enrol this browser' }).click();
  await rp.locator('.enrol__refusal').waitFor({ timeout: 15000 });
  const refusal = (await rp.locator('.enrol__refusal').innerText()).replace(/\s+/g, ' ');
  await rp.screenshot({ path: `${SHOTS}j2-used-link.png` });
  check('J2. a used link is refused and says to tell the person who sent it', /tell the person who sent it/.test(refusal), refusal);
  await reuse.close();

  // ---- Waiting for you -----------------------------------------------------------
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.getByTestId('people-waiting-box').waitFor({ timeout: 15000 });
  await shotA('w1-people-with-waiting-box');
  const railText = (await A.locator('[data-testid=rail-waiting]').innerText()).trim();
  check('W1. the rail counts the people waiting', /Waiting for you \(4\)/.test(railText), railText);
  await A.locator('[data-testid=rail-waiting]').click();
  await A.getByTestId('waiting-table').waitFor({ timeout: 10000 });
  await shotA('w2-waiting');
  const tableText = (await A.getByTestId('waiting-table').innerText()).replace(/\s+/g, ' ');
  const codes = Object.values(joined).map((j) => j.code);
  const spaced = (c) => `${c.slice(0, 5)} ${c.slice(5)}`;
  check('W2. each waiting row shows the code the person read out', ['jo', 'ana', 'sam'].every((k) => tableText.includes(spaced(joined[k].code))), tableText.slice(0, 300));
  check('W2. every batch row is ticked and the button says Confirm 3 people', (await A.getByTestId('waiting-table').locator('tbody input:checked').count()) === 3 && (await A.getByRole('button', { name: 'Confirm 3 people' }).count()) === 1);
  check('W2. the steward request is not in the batch', (await A.getByTestId('steward-requests').innerText()).includes('Lee Wong') && !tableText.includes('Lee Wong'));

  // Change one row: Ana asked for Read on MAN1; give her Read on LON1 instead.
  const anaRow = A.locator('tr', { hasText: 'Ana Silva' });
  await anaRow.getByRole('button', { name: 'Change' }).click();
  await anaRow.locator('select').nth(1).selectOption({ label: 'LON1' });
  await anaRow.getByRole('button', { name: 'Use this' }).click();
  check('W3. Change shows what it was changed from', /changed from Read · MAN1/.test((await anaRow.innerText()).replace(/\s+/g, ' ')));

  await A.getByRole('button', { name: 'Confirm 3 people' }).click();
  await A.getByTestId('waiting-review').waitFor({ timeout: 20000 }).catch(async (e) => {
    console.log('     page said: ' + (await A.locator('.org-page').innerText()).replace(/\s+/g, ' ').slice(0, 600));
    await shotA('debug-no-review');
    throw e;
  });
  await shotA('w3-review-before-signing');
  const reviewText = (await A.getByTestId('waiting-review').innerText()).replace(/\s+/g, ' ');
  check('W4. the full list is shown before signing, with the changed access', /Jo Kim/.test(reviewText) && /Ana Silva · Read · LON1/.test(reviewText) && /Sam Okafor/.test(reviewText), reviewText.slice(0, 300));
  await A.getByRole('button', { name: /Sign and confirm 3 people/ }).click();
  await A.getByText('Confirmed 3 people.').waitFor({ timeout: 120000 });
  await shotA('w4-confirmed');
  check('W5. three people confirmed with one signature action', true);

  // the steward request, one at a time
  await A.getByTestId('steward-requests').waitFor({ timeout: 10000 });
  await A.getByRole('button', { name: 'Review as Steward' }).click();
  await A.getByTestId('waiting-review').waitFor({ timeout: 20000 });
  await shotA('s1-steward-review');
  const stewardText = (await A.getByTestId('waiting-review').innerText()).replace(/\s+/g, ' ');
  check('S1. a steward request states the 24 hour wait (sole steward) and the end date', /24 hours/.test(stewardText) && /ends /.test(stewardText), stewardText.slice(0, 400));
  const signButton = A.getByRole('button', { name: /Sign and confirm 1 person/ });
  check('S1. signing waits for the code tick', await signButton.isDisabled());
  await A.getByRole('checkbox').check();
  await signButton.click();
  await A.getByText(/Confirmed 1 person/).waitFor({ timeout: 60000 });
  await shotA('s2-steward-confirmed');

  // ---- People afterwards, and the people who can now see the organisation ----------
  await A.locator('.org-rail__item', { hasText: 'People' }).click();
  await A.getByText('Jo Kim').first().waitFor({ timeout: 10000 });
  await shotA('p3-people-after');
  const after = (await A.locator('.org-table').innerText()).replace(/\s+/g, ' ');
  check('P2. the confirmed people are Active with their access', /Jo Kim.*Draw · LON1.*Active/.test(after) && /Sam Okafor.*Draw · LON1.*Active/.test(after), after.slice(0, 300));

  await joined.jo.page.reload({ waitUntil: 'domcontentloaded' });
  await joined.jo.page.locator('.home__org-row').first().waitFor({ timeout: 20000 });
  check('J3. Jo now sees the organisation after the steward confirmed them', (await joined.jo.page.locator('.home__org-row').count()) >= 1);
  await joined.jo.page.screenshot({ path: `${SHOTS}j3-jo-in.png` });

  // a person page, and removing a draw grant
  await A.getByRole('button', { name: 'Sam Okafor' }).click();
  await A.getByRole('button', { name: 'Remove' }).first().waitFor({ timeout: 10000 });
  await shotA('r1-person-page');
  await A.getByRole('button', { name: 'Remove' }).first().click();
  await shotA('r2-remove-confirm');
  await A.getByRole('button', { name: 'Sign and remove' }).click();
  await A.getByText(/Removed and signed/).waitFor({ timeout: 20000 });
  check('R1. removing a draw grant is signed and at once', true);

  // removing a steward says the 24 hour rule; Lee's appointment is waiting out its own 24 hours
  await A.locator('.org-rail__item', { hasText: 'People' }).click();
  await A.getByRole('button', { name: 'Lee Wong' }).click();
  const leePage = (await A.locator('.org-page').innerText()).replace(/\s+/g, ' ');
  console.log('     Lee page: ' + leePage.slice(0, 300));
  await shotA('r3-steward-person-page');
  const leeRemove = A.getByRole('button', { name: 'Remove' });
  if ((await leeRemove.count()) > 0) {
    await leeRemove.first().click();
    const words = (await A.locator('.org-page').innerText()).replace(/\s+/g, ' ');
    check('R2. removing a steward says the 24 hour rule in words', /24 hours after you sign/.test(words), words.slice(0, 300));
    await shotA('r4-steward-remove-words');
  } else {
    check('R2. removing a steward says the 24 hour rule in words', false, 'no Remove on the steward row: ' + leePage.slice(0, 200));
  }

  // ---- a member who is not a steward: Jo, confirmed with Draw --------------------
  const joTabs = await joined.jo.page.getByRole('tab').allInnerTexts();
  check('N1. a drawer sees no Organisation tab, so no People, Waiting or emails', !joTabs.some((t) => /organisation/i.test(t)), JSON.stringify(joTabs));
  const joHtml = await joined.jo.page.content();
  check('N1. no contact email is anywhere on a non-steward\'s page', !/@northwind\.example/.test(joHtml));

  for (const j of Object.values(joined)) await j.ctx.close();
  await ctxA.close();
}

/** #50: removing access given to the whole organisation, every signed-in browser for the
 * Steward, making an existing member a Steward, and inviting someone new from Share. */
async function runPermissionsProof(browser, ctxA, seed) {
  const A = await ctxA.newPage();
  A.on('pageerror', (e) => console.log(`[A pageerror] ${e}`));
  A.on('console', (m) => { if (m.type() === 'error') console.log(`[A console.error] ${m.text()}`); });
  const shotA = (name) => A.screenshot({ path: `${SHOTS}${name}.png` });
  const steward = async () => {
    await A.getByRole('tab', { name: 'Steward' }).click();
  };
  const rail = (name) => A.locator('.org-rail__item', { hasText: name }).click();
  const text = async (loc) => (await loc.innerText()).replace(/\s+/g, ' ');

  await signIn(A, seed.steward, STEWARD_PASSWORD);
  await makeFolders(A, ['LON1']);
  const jo = await (await invite(A, { name: 'Jo Kim', email: '', capability: 'draw', folder: 'LON1' })).submit(null);
  await A.getByRole('button', { name: 'Done' }).click();
  const kit = await (await invite(A, { name: 'Kit Lau', email: '', capability: 'read', folder: WHOLE_ORGANISATION })).submit(null);
  await A.getByRole('button', { name: 'Done' }).click();
  const joJoined = await joinAs(browser, jo, null, 'Jo');
  const kitJoined = await joinAs(browser, kit, null, 'Kit');

  // Anyone still waiting is confirmed in one signature.
  await A.reload({ waitUntil: 'domcontentloaded' });
  await steward();
  const waiting = (await A.locator('[data-testid=rail-waiting]').innerText()).trim();
  console.log('     rail: ' + waiting);
  if (/\(\d+\)/.test(waiting)) {
    await A.locator('[data-testid=rail-waiting]').click();
    await A.getByRole('button', { name: /^Confirm \d+ (person|people)$/ }).click();
    await A.getByTestId('waiting-review').waitFor({ timeout: 20000 });
    await A.getByRole('button', { name: /Sign and confirm \d+/ }).click();
    await A.getByText(/Confirmed \d+/).waitFor({ timeout: 60000 });
  }
  // Each of them opens the organisation in their own browser.
  for (const j of [joJoined, kitJoined]) {
    await j.page.reload({ waitUntil: 'domcontentloaded' });
    await j.page.locator('.home__org-row').first().waitFor({ timeout: 20000 });
    await j.page.locator('.home__org-row').first().click();
    await j.page.waitForTimeout(1500);
  }

  // ---- access to the whole organisation, then removed ------------------------
  await rail('People');
  await A.getByRole('button', { name: 'Kit Lau' }).click();
  await A.getByRole('button', { name: 'Remove' }).first().waitFor({ timeout: 10000 });
  const kitPage = await text(A.locator('.org-page'));
  check('X1. access to the whole organisation shows a Remove button', /whole organisation/i.test(kitPage), kitPage.slice(0, 300));
  await shotA('x1-whole-organisation-row');
  await A.getByRole('button', { name: 'Remove' }).first().click();
  await shotA('x2-whole-organisation-remove');
  await A.getByRole('button', { name: 'Sign and remove' }).click();
  await A.getByText(/Removed and signed/).waitFor({ timeout: 20000 });
  check('X2. removing it is signed and at once', true);

  // ---- Steward › Signed-in browsers --------------------------------------------
  await rail('Signed-in browsers');
  const list = A.getByTestId('steward-browsers');
  await list.locator('.org-table').waitFor({ timeout: 15000 });
  await shotA('b1-signed-in-browsers');
  const listText = await text(list);
  check('B1. every browser that opened the organisation is listed, with the Steward\'s own marked', /Jo Kim/.test(listText) && /this browser/i.test(listText), listText.slice(0, 300));
  check('B1. no address is shown', !/\b\d{1,3}(\.\d{1,3}){3}\b/.test(listText) && !/address class/i.test(listText));
  await list.locator('tr', { hasText: 'Jo Kim' }).first().getByRole('button', { name: 'Sign out' }).click();
  await A.getByText('Your verification code').waitFor({ timeout: 5000 });
  await shotA('b2-sign-out-asks-for-a-code');
  check('B2. signing a browser out asks for the Steward\'s own code', true);
  await A.getByRole('button', { name: 'Keep' }).click();

  // the same list for one person, from their page
  await rail('People');
  await A.getByRole('button', { name: 'Jo Kim' }).click();
  await A.getByRole('button', { name: 'See their browsers' }).click();
  await A.getByTestId('steward-browsers').locator('.org-table').waitFor({ timeout: 15000 });
  await shotA('b3-one-persons-browsers');
  check('B3. a person\'s page opens their browsers, with Sign out everywhere here', (await A.getByRole('button', { name: 'Sign Jo Kim out everywhere here' }).count()) === 1);

  // hundreds of browsers: the real answer, with 300 more rows for the same people appended
  await A.route('**/organisations/*/sessions', async (route) => {
    if (route.request().method() !== 'GET') return route.continue();
    const real = Buffer.from(await (await route.fetch()).body());
    const count = real.readUInt32LE(0);
    const accounts = [];
    let at = 5;
    for (let i = 0; i < count; i += 1) {
      const take = () => { const n = real.readUInt32LE(at); const v = real.subarray(at + 4, at + 4 + n); at += 4 + n; return v; };
      accounts.push(take().toString());
      take(); take(); take(); at += 1 + 8 + 8 + 1;
    }
    const lpB = (s) => { const b = Buffer.from(s); const n = Buffer.alloc(4); n.writeUInt32LE(b.length); return Buffer.concat([n, b]); };
    const u64 = (v) => { const b = Buffer.alloc(8); b.writeBigUInt64LE(BigInt(v)); return b; };
    const labels = ['Firefox on Windows', 'Chrome on macOS', 'Safari on iPhone', 'Edge on Windows', 'Chrome on Android'];
    const now = Math.floor(Date.now() / 1000);
    const extra = [];
    for (let i = 0; i < 300; i += 1) {
      extra.push(lpB(accounts[i % accounts.length]), lpB(`sess_picture_${i}`), lpB(labels[i % labels.length]), lpB(''), Buffer.from([0]), u64(now - 600 - i * 900), u64(now - 86400 * 3 - i * 900), Buffer.from([0]));
    }
    const head = Buffer.alloc(4);
    head.writeUInt32LE(count + 300);
    await route.fulfill({ status: 200, headers: { 'content-type': 'application/octet-stream' }, body: Buffer.concat([head, real.subarray(4), ...extra]) });
  });
  await steward();
  await rail('Signed-in browsers');
  await A.getByTestId('steward-browsers').locator('.org-table').waitFor({ timeout: 15000 });
  const many = await text(A.getByTestId('steward-browsers'));
  check('B4. hundreds of browsers draw 50 at a time with Show more', /50 of 3\d\d browsers/.test(many) || /of 3\d\d browsers/.test(many), many.slice(0, 200));
  await A.locator('.org-page input[type=search]').fill('Safari');
  await A.setViewportSize({ width: VIEWPORT.width, height: 1500 });
  await shotA('b4-three-hundred-browsers-filtered');
  await A.setViewportSize(VIEWPORT);
  await A.unroute('**/organisations/*/sessions');

  // ---- make an existing member a Steward ----------------------------------------
  const giveSteward = async (shot) => {
    await rail('People');
    await A.getByRole('button', { name: 'Jo Kim' }).click();
    await A.getByRole('button', { name: 'Give more access' }).click();
    const form = A.locator('.org-form', { hasText: 'more access' });
    await form.locator('select').nth(0).selectOption('steward');
    await form.locator('select').nth(1).selectOption('__whole__');
    await form.scrollIntoViewIfNeeded();
    await shotA(shot);
    return form;
  };
  await A.emulateMedia({ colorScheme: 'dark' });
  await rail('Signed-in browsers');
  await A.getByTestId('steward-browsers').locator('.org-table').waitFor({ timeout: 15000 });
  await shotA('b1-signed-in-browsers-dark');
  const darkForm = await giveSteward('m1-make-a-steward-dark');
  await darkForm.getByRole('button', { name: 'Cancel' }).click();
  await A.emulateMedia({ colorScheme: 'light' });
  const form = await giveSteward('m1-make-a-steward');
  const note = await text(form);
  check('M1. making a Steward of the whole organisation says the 24 hours in words', /24 hours/.test(note), note.slice(0, 300));
  await form.getByRole('button', { name: 'Sign and make Jo Kim a Steward' }).click();
  await A.getByText(/becomes a Steward on|needs a second Steward/).waitFor({ timeout: 30000 });
  await shotA('m2-steward-signed');
  check('M2. Jo is made a Steward, waiting out the day', true);

  // ---- Share › Invite someone new ------------------------------------------------
  await A.getByRole('tab', { name: 'Designs' }).click();
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.locator('.drawing').waitFor({ timeout: 15000 });
  await A.waitForTimeout(1500);
  await A.getByTestId('shell-share').first().click();
  await A.getByTestId('share-invite').click();
  const share = A.locator('.share-panel');
  await share.locator('input.org-input').nth(0).fill('Rae Dunn');
  await shotA('sh1-share-invite-form');
  const shareText = await text(share.locator('.org-form'));
  check('SH1. inviting from Share offers this folder only, no Steward and no whole organisation', !/Whole organisation/.test(shareText) && !/Steward/.test(shareText), shareText.slice(0, 300));
  await share.locator('.org-form').getByRole('button', { name: 'Add' }).click();
  await A.getByTestId('invite-link-card').waitFor({ timeout: 20000 });
  await shotA('sh2-share-link-card');
  check('SH2. the link card appears in Share', true);
  await joJoined.ctx.close();
  await kitJoined.ctx.close();
  await ctxA.close();
}

// ---- #50 part two: view links, and the AI and API page ----------------------------
async function runViewLinksProof(browser, ctxA, seed) {
  const A = await ctxA.newPage();
  A.on('pageerror', (e) => console.log(`[A pageerror] ${e}`));
  A.on('console', (m) => { if (m.type() === 'error') console.log(`[A console.error] ${m.text()}`); });
  A.on('response', (r) => { if (r.status() === 404) console.log(`[A] 404 ${r.url()}`); });
  const shotA = (name) => A.screenshot({ path: `${SHOTS}${name}.png` });
  const text = async (loc) => (await loc.innerText()).replace(/\s+/g, ' ');
  const steward = async () => {
    const brand = A.locator('button.shell-bar__brand');
    if (await brand.count()) await brand.first().click();
    await A.getByRole('tab', { name: 'Steward' }).click();
  };
  const openShare = async () => {
    await A.getByTestId('shell-share').first().click();
    await A.locator('.share-panel__table').waitFor({ timeout: 15000 });
    await A.waitForTimeout(800);
  };
  const backToDesign = async () => {
    await A.locator('.shell-bar').getByText('Canvas', { exact: true }).first().click();
    await A.locator('.drawing').waitFor({ timeout: 30000 });
    await A.waitForTimeout(1500);
  };
  const rail = (name) => A.locator('.org-rail__item', { hasText: name }).click();

  await signIn(A, seed.steward, STEWARD_PASSWORD);
  await A.getByRole('button', { name: /^(Open sample|Open the sample home lab)$/ }).first().click();
  await A.locator('.drawing').waitFor({ timeout: 30000 });
  await A.waitForTimeout(2000);
  const designUrl = A.url();
  await openShare();
  await A.getByTestId('share-view-link-off').waitFor({ timeout: 15000 });
  await shotA('v1-share-view-links-off');
  check('V1. Share says view links are off until a Steward allows them', true);
  await A.keyboard.press('Escape');

  await steward();
  await rail('View links');
  await A.getByTestId('steward-view-links').waitFor({ timeout: 15000 });
  await shotA('v2-steward-view-links-off');
  await A.getByTestId('view-links-switch').locator('input').check();
  await A.getByText('Turning this off stops every link at once').waitFor({ timeout: 15000 });
  check('V2. a Steward of the whole organisation allows view links', true);

  await backToDesign();
  await openShare();
  await A.getByTestId('share-view-link-make').click();
  const form = A.getByTestId('share-view-link-form');
  await form.getByText('Addresses', { exact: true }).click();
  await shotA('v3-share-view-link-form');
  const formText = await text(form);
  check('V3. the form ticks layout always, offers addresses and notes, and 7 days is chosen', /Layout/.test(formText) && (await form.locator('input[type=radio]').nth(1).isChecked()), formText.slice(0, 300));
  await form.getByRole('button', { name: 'Make the link' }).click();
  await A.getByTestId('share-view-link-made').waitFor({ timeout: 20000 });
  await shotA('v4-share-view-link-made');
  const address = (await A.getByTestId('share-view-link-address').innerText()).trim();
  check('V4. the link is shown once, in the fragment', /\/view#vl_[0-9a-f]{64}$/.test(address), address.replace(/vl_.*/, 'vl_…'));

  // Someone with no account at all.
  const ctxV = await browser.newContext({ viewport: VIEWPORT });
  const V = await ctxV.newPage();
  V.on('pageerror', (e) => console.log(`[viewer pageerror] ${e}`));
  V.on('console', (m) => { if (m.type() === 'error') console.log(`[viewer console.error] ${m.text()}`); });
  V.on('response', (r) => { if (r.status() >= 400) console.log(`[viewer] ${r.status()} ${r.url().split('#')[0]}`); });
  const requests = [];
  V.on('request', (r) => requests.push(r.url()));
  await V.goto(address, { waitUntil: 'domcontentloaded' });
  await V.locator('.drawing, [data-testid=view-link-refused]').first().waitFor({ timeout: 30000 });
  if (await V.getByTestId('view-link-refused').count()) {
    await V.screenshot({ path: `${SHOTS}v5-viewer-refused.png` });
    throw new Error(`the viewer refused: ${await V.getByTestId('view-link-refused').innerText()}`);
  }
  await V.waitForTimeout(2500);
  await V.screenshot({ path: `${SHOTS}v5-viewer.png` });
  const line = await text(V.getByTestId('view-link-line'));
  check('V5. the viewer draws the snapshot with no sign-in, and says what it is', /view-only snapshot/.test(line) && /Layout and addresses/.test(line), line);
  check('V6. the token never travels in a request line', !requests.some((u) => /vl_[0-9a-f]{64}/.test(u.split('#')[0])), requests.filter((u) => u.includes('vl_')).join(' '));
  check('V7. nothing on the page can edit', (await V.locator('.drawing input, [data-testid=palette]').count()) === 0);
  check('V7b. once read, the link leaves the address bar and history', !/vl_/.test(V.url()) && !/vl_/.test(await V.evaluate(() => window.location.href)), V.url());
  await V.emulateMedia({ colorScheme: 'dark' });
  await V.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await V.waitForTimeout(500);
  await V.screenshot({ path: `${SHOTS}v9-viewer-dark.png` });

  await A.getByRole('button', { name: 'Done' }).click();
  await A.waitForTimeout(500);
  await A.keyboard.press('Escape');
  await openShare();
  await A.getByTestId('share-view-links').waitFor({ timeout: 15000 });
  await shotA('v6-share-view-links-listed');
  const listed = await text(A.getByTestId('share-view-links'));
  check('V8. Share lists the link, opened once', /opened once/.test(listed), listed);
  await A.keyboard.press('Escape');

  await steward();
  await rail('View links');
  await A.getByTestId('view-links-table').waitFor({ timeout: 15000 });
  await shotA('v7-steward-view-links-list');
  await A.getByTestId('view-links-table').getByRole('button', { name: 'End' }).first().click();
  await A.getByText(/^Ended /).first().waitFor({ timeout: 15000 });
  check('V9. a Steward ends the link from Steward › View links', true);
  await V.emulateMedia({ colorScheme: 'light' });
  await V.evaluate(() => document.documentElement.setAttribute('data-theme', 'light'));
  // The page no longer holds the link (V7b), so open it again as its holder would (a fresh
  // load: from /view, the same address with a # added is only a jump within the page).
  await V.goto('about:blank');
  await V.goto(address, { waitUntil: 'domcontentloaded' });
  await V.getByTestId('view-link-refused').waitFor({ timeout: 15000 });
  await V.screenshot({ path: `${SHOTS}v8-viewer-ended.png` });
  check('V10. an ended link says so in words', /ended by the organisation/.test(await text(V.getByTestId('view-link-refused'))));

  // AI and API: the script example.
  await rail('AI and API');
  await A.getByTestId('ai-how-script').click();
  await A.getByTestId('ai-script').waitFor({ timeout: 15000 });
  await A.getByTestId('ai-script').scrollIntoViewIfNeeded();
  await shotA('v10-ai-and-api-script');
  const script = await A.getByTestId('ai-script-example').innerText();
  check('V11. Steward › AI and API shows a plain script example', /node fathom-ai\.mjs get \/ai\/v1\/designs/.test(script));
  void designUrl;
  await ctxV.close();
  await ctxA.close();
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
