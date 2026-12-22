// Drives the REAL built client against the REAL server for the AI's changes to the IP plan
// (sign-off ai-ip-plan, look A, 2026-12-20): a Steward adds records on Steward › IP plan, then the
// AI ideas panel shows an AI's add, a change (before and after), a release (what still uses it),
// an out-of-date idea and ideas sent together; several are picked and accepted at once from the
// summary, and a batch that cannot apply says which ideas clash. Screenshots: light, dark, phone.
//
//   node scripts/drive-ai-ip-plan.mjs
//
// The ideas are a fixture served to the page, built on the REAL records' ids and versions (read
// from the server's own list answer): an AI key and a signed suggestion are proved by the server
// test an_ai_changes_and_releases_plan_records_and_a_person_accepts_several_at_once, which also
// proves batch accept (preview, clash naming, all or nothing, a batch of fifty). This shows what a
// person sees. Same needs as drive-ip-plan.mjs.
//
// Screenshots: FATHOM_SHOTS (default /mnt/project-files/briefs/ai-ip-plan/built/).
// The server is killed BY PORT, never by name.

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
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/briefs/ai-ip-plan/built') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-ai-ip-plan');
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

const signIn = (page, address, password) => kitSignIn(page, URL_, address, password);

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

async function runProof(browser, ctxA, seed) {
  const A = await ctxA.newPage();
  const errors = [];
  A.on('pageerror', (e) => errors.push(String(e)));
  const shot = (name) => A.screenshot({ path: `${SHOTS}${name}.png` });
  const plan = () => A.getByTestId('ip-plan');
  const panel = () => A.getByTestId('ip-plan-panel');
  const form = () => A.getByTestId('ip-plan-form');
  const field = (label) => form().getByLabel(label, { exact: false }).first();

  // The real records' ids and versions, read from the server's own answer as the page asks.
  const real = new Map();
  await A.route(/\/ipam\/list$/, async (route) => {
    const response = await route.fetch();
    try {
      const json = JSON.parse(await response.text());
      for (const r of json.records ?? []) real.set(String(r.fields.prefix ?? r.fields.range ?? r.fields.address ?? r.fields.name), { id: r.id, version: r.version });
    } catch {}
    await route.fulfill({ response });
  });

  await signIn(A, seed.steward, STEWARD_PASSWORD);
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await plan().waitFor({ timeout: 10000 });
  await A.getByTestId('ip-plan-empty').waitFor({ timeout: 10000 });

  await A.getByRole('button', { name: 'Add aggregate' }).click();
  await field('Prefix').fill('10.20.0.0/16');
  await A.getByTestId('ip-plan-save').click();
  await panel().waitFor({ timeout: 10000 });
  const addPrefix = async (net, role, name) => {
    await A.getByRole('button', { name: 'Add prefix' }).click();
    await field('Prefix').fill(net);
    if (name) await field('Name').fill(name);
    if (role) await field('Role').fill(role);
    await A.getByTestId('ip-plan-save').click();
    await panel().getByText('Prefix added').waitFor({ timeout: 10000 });
  };
  await addPrefix('10.20.1.0/24', 'Staff');
  await addPrefix('10.20.2.0/24', 'Guests', 'Guest Wi-Fi');
  await addPrefix('10.20.3.0/24', 'Cameras');
  await A.getByRole('button', { name: 'Add range' }).click();
  await field('Range').fill('10.20.1.100-10.20.1.199');
  await field('Role').fill('DHCP');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Range added').waitFor({ timeout: 10000 });
  await A.getByRole('tab', { name: /Addresses/ }).or(A.getByTestId('ip-plan-tab-addresses')).first().click().catch(() => undefined);
  await A.getByRole('button', { name: 'Add address' }).first().click();
  await field('Address with its length').fill('10.20.1.150/24');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Address added').waitFor({ timeout: 10000 });
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await plan().waitFor({ timeout: 30000 });
  const staff = real.get('10.20.1.0/24');
  const guests = real.get('10.20.2.0/24');
  const cameras = real.get('10.20.3.0/24');
  const dhcp = real.get('10.20.1.100-10.20.1.199');
  check('R0. the page read the real records back with ids and versions', !!(staff && guests && cameras && dhcp), JSON.stringify([...real.keys()]));

  // What the AI sent, on the real records.
  const ago = (n) => Date.now() - n * 60000;
  const base = { key: 'k', owner: 'o', ownerName: 'Claude', folder: null, state: 'open', decidedBy: null, record: null, decidedAt: null, version: 1, before: {}, uses: [], stale: false, group: '', label: '', target: null, targetVersion: null };
  const IDEAS = [
    { ...base, id: '01KAIIDEA0000000000000000A', kind: 'range', action: 'add', createdAt: ago(2), fields: { range: '10.20.2.100-10.20.2.199', status: 'active', populated: false, mark_utilised: false, role: 'DHCP' }, why: 'Guests has no DHCP range yet; the leases on edge-sw1 start at .100.' },
    { ...base, id: '01KAIIDEA0000000000000000B', kind: 'prefix', action: 'change', target: staff?.id, targetVersion: staff?.version, label: '10.20.1.0/24', createdAt: ago(4), fields: { role: 'Staff (wired)', vlan: null }, before: { role: 'Staff', vlan: '120' }, why: 'It is wired only; Wi-Fi staff sit on their own network.' },
    { ...base, id: '01KAIIDEA0000000000000000C', kind: 'range', action: 'release', target: dhcp?.id, targetVersion: dhcp?.version, label: '10.20.1.100-10.20.1.199', createdAt: ago(6), fields: {}, before: { range: '10.20.1.100-10.20.1.199', status: 'active', role: 'DHCP' }, uses: [{ what: 'record', label: '10.20.1.150/24', how: 'sits inside it', detail: 'Address' }], why: 'Staff moved to a DHCP server on the firewall; nothing leases from this range now.' },
    { ...base, id: '01KAIIDEA0000000000000000D', kind: 'prefix', action: 'release', target: cameras?.id, targetVersion: cameras?.version, label: '10.20.3.0/24', createdAt: ago(8), fields: {}, before: { prefix: '10.20.3.0/24', status: 'active', role: 'Cameras' }, uses: [], why: 'The cameras moved to 10.20.9.0/24 in the last change; this block is empty.' },
    { ...base, id: '01KAIIDEA0000000000000000E', kind: 'prefix', action: 'change', target: guests?.id, targetVersion: 99, stale: true, label: '10.20.2.0/24', createdAt: ago(30), fields: { role: 'Visitors' }, before: { role: 'Guests' }, why: 'Rename it to match the signage.' },
    { ...base, id: '01KAIIDEA0000000000000000F', kind: 'prefix', action: 'add', group: 'split 10.20.4.0/23', createdAt: ago(1), fields: { prefix: '10.20.4.0/24', status: 'active', role: 'Labs' }, why: 'Half of the /23 for the labs.' },
    { ...base, id: '01KAIIDEA0000000000000000G', kind: 'prefix', action: 'add', group: 'split 10.20.4.0/23', createdAt: ago(1), fields: { prefix: '10.20.5.0/24', status: 'active', role: 'Labs 2' }, why: 'The other half.' },
    { ...base, id: '01KAIIDEA0000000000000000H', kind: 'prefix', action: 'change', target: staff?.id, targetVersion: staff?.version, label: '10.20.1.0/24', createdAt: ago(3), fields: { role: 'Staff (office)' }, before: { role: 'Staff' }, why: 'Call it office staff, to match the floor plan.' },
  ];
  let preview = 'ok';
  // What the server says when two ideas in one batch are about the same record (its own words).
  const SAME = 'both are about the same record';
  await A.route(/\/ipam\/ideas\/devices$/, async (route) => {
    const sent = JSON.parse(route.request().postData() ?? '{}');
    const devices = Object.fromEntries((sent.ids ?? []).map((id) => [id, String(id).endsWith('C') ? [{ what: 'device', label: 'printer-2f', how: 'holds 10.20.1.150', detail: 'Northgate floor 2' }] : []]));
    await route.fulfill({ contentType: 'application/json', body: JSON.stringify({ devices }) });
  });
  await A.route(/\/ipam\/ideas$/, (route) => route.fulfill({ contentType: 'application/json', body: JSON.stringify({ ideas: IDEAS }) }));
  await A.route(/\/ipam\/ideas\/batch$/, async (route) => {
    const sent = JSON.parse(route.request().postData() ?? '{}');
    const items = (sent.items ?? []).map((i) => {
      if (preview === 'ok') return { id: i.id, state: 'ok', why: '', clashesWith: [] };
      if (i.id.endsWith('B')) return { id: i.id, state: 'clash', why: SAME, clashesWith: [IDEAS[7].id] };
      if (i.id.endsWith('H')) return { id: i.id, state: 'clash', why: SAME, clashesWith: [IDEAS[1].id] };
      return { id: i.id, state: 'ok', why: '', clashesWith: [] };
    });
    const ok = items.every((i) => i.state === 'ok');
    await route.fulfill({ contentType: 'application/json', body: JSON.stringify({ applied: ok && sent.confirm === true, ok, items, ideas: [] }) });
  });
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await plan().waitFor({ timeout: 30000 });
  await A.getByTestId('ip-plan-ideas').waitFor({ timeout: 30000 });
  check('A1. the page says eight AI ideas wait', /^AI ideas \(8\)$/i.test((await A.getByTestId('ip-plan-ideas').innerText()).trim()), await A.getByTestId('ip-plan-ideas').innerText());
  check('A2. a record a change or release is about carries the purple bar in the table', (await A.locator('.ipplan__row--ai').count()) >= 3, String(await A.locator('.ipplan__row--ai').count()));
  check('N1. a prefix has a Name, and its row leads the quiet line with it', /Guest Wi-Fi · Active · Guests/i.test(await plan().innerText()));
  await shot('ai-ip-10-plan-with-name');
  await A.getByTestId('ip-plan-ideas').click();
  const side = A.getByTestId('ip-plan-ideas-panel');
  await side.getByTestId('ai-plan-idea').first().waitFor({ timeout: 10000 });
  await side.getByText('printer-2f').waitFor({ timeout: 10000 });
  const text = await side.innerText();
  check('A3. an add, a change (before and after) and a release each say what accepting does', /Add the range 10\.20\.2\.100/.test(text) && /Change the prefix 10\.20\.1\.0\/24/.test(text) && /Remove the range 10\.20\.1\.100/.test(text) && (await side.locator('.ai-diff__old').count()) >= 3 && (await side.locator('.ai-diff__new').count()) >= 2, text.slice(0, 600));
  check('A4. a release lists what still uses it, a device in a design included', /Still uses it \(2\)/.test(text) && /printer-2f/.test(text));
  check('A5. an out-of-date idea says so and cannot be applied', /Out of date/.test(text) && (await side.locator('button[disabled]', { hasText: 'Apply change' }).count()) === 1);
  check('A6. ideas sent together are grouped', /Sent together: split 10\.20\.4\.0\/23 \(2\)/i.test(text));
  await shot('ai-ip-01-panel');
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(500);
  await shot('ai-ip-02-panel-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  // Several at once.
  await side.getByRole('checkbox', { name: /Select all shown/ }).check();
  check('B1. select all picks the ones that can apply, not the out-of-date one', /Select all shown \(7 of 8\)/.test(await side.getByTestId('ai-plan-batchbar').innerText()), await side.getByTestId('ai-plan-batchbar').innerText());
  await side.getByTestId('ai-plan-dismiss-open').click();
  await side.getByTestId('ai-plan-dismiss-confirm').waitFor({ timeout: 10000 });
  check('D1. dismissing several asks once, says nothing is kept, and names how many', /Dismiss 7 ideas\?/.test(await side.getByTestId('ai-plan-dismiss-confirm').innerText()) && /They aren’t kept/.test(await side.getByTestId('ai-plan-dismiss-confirm').innerText()));
  await shot('ai-ip-08-dismiss-several');
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(400);
  await shot('ai-ip-09-dismiss-several-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  await side.getByRole('button', { name: 'Back' }).click();
  check('D2. Back leaves the ideas ticked and nothing dismissed', (await side.getByTestId('ai-plan-dismiss-confirm').count()) === 0 && (await side.getByTestId('ai-plan-idea').count()) === 8);
  await side.getByTestId('ai-plan-review-open').click();
  await side.getByTestId('ai-plan-review').waitFor({ timeout: 10000 });
  check('B2. the summary names every idea picked and says each applies', (await side.getByTestId('ai-plan-review-line').count()) === 7 && (await side.locator('[data-state="ok"]').count()) === 7 && (await side.getByTestId('ai-plan-apply-all').isEnabled()));
  await shot('ai-ip-03-review');
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(500);
  await shot('ai-ip-04-review-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  await A.setViewportSize({ width: 390, height: 844 });
  await side.getByTestId('ai-plan-review').scrollIntoViewIfNeeded();
  await A.waitForTimeout(300);
  await shot('ai-ip-05-review-phone');
  const overflow = await A.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  check('M1. at phone width the page does not scroll sideways', overflow <= 1, `overflow ${overflow}px`);
  await A.setViewportSize(VIEWPORT);

  // A batch that cannot apply names the ideas that clash, and applies none.
  preview = 'clash';
  await side.getByRole('button', { name: 'Back' }).click();
  await side.getByTestId('ai-plan-review-open').click();
  await side.getByTestId('ai-plan-review').waitFor({ timeout: 10000 });
  const trouble = await side.getByTestId('ai-plan-review').innerText();
  check('B3. a conflict stops the whole batch and names the ideas that clash', /can’t be applied, so nothing is/.test(trouble) && /Clashes with:/.test(trouble) && (await side.getByTestId('ai-plan-apply-all').isDisabled()));
  await shot('ai-ip-06-review-clash');
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(500);
  await shot('ai-ip-07-review-clash-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  // Leave the clashing ones out, review again, apply.
  preview = 'ok';
  await side.getByRole('button', { name: /Leave out the 2 that can’t apply/ }).click();
  await A.waitForFunction(() => document.querySelectorAll('[data-testid="ai-plan-review-line"]').length === 5, null, { timeout: 10000 });
  check('B4. leaving out the ones that clash re-checks the rest, which apply', (await side.getByTestId('ai-plan-review-line').count()) === 5 && (await side.getByTestId('ai-plan-apply-all').isEnabled()));
  await side.getByTestId('ai-plan-apply-all').click();
  await side.getByTestId('ai-plan-idea-done').waitFor({ timeout: 10000 });
  check('B5. applied, it says so in one line', /Applied 5 changes to the IP plan in one go\./.test(await side.getByTestId('ai-plan-idea-done').innerText()), await side.getByTestId('ai-plan-idea-done').innerText());

  // A first fill's VLAN group idea (sign-off ai-ip-first-fill, Q1): the group and its VLANs sent
  // together; a person who is no Steward is told, and cannot accept the group.
  const fill = (needsSteward) => {
    const mk = (id, kind, fields, why) => ({ ...base, id, kind, action: 'add', createdAt: ago(1), group: 'first fill', fields, why });
    IDEAS.length = 0;
    IDEAS.push(
      { ...mk('01KAIIDEA0000000000000000J', 'vlan_group', { name: 'Bnuuy', vid_ranges: ['10-50'] }, 'The VLANs below need a group to live in.'), needsSteward },
      mk('01KAIIDEA0000000000000000K', 'vlan', { group: 'idea:Bnuuy', vid: '10', name: 'Personal', status: 'active' }, 'Personal devices.'),
      mk('01KAIIDEA0000000000000000L', 'vlan', { group: 'idea:Bnuuy', vid: '20', name: 'IoT', status: 'active' }, 'Smart-home gear.'),
      mk('01KAIIDEA0000000000000000M', 'prefix', { prefix: '10.20.10.0/24', name: 'Personal', status: 'active', role: 'Personal', is_pool: false, mark_utilised: false }, 'The Personal VLAN’s network.'),
    );
  };
  fill(true);
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await plan().waitFor({ timeout: 30000 });
  await A.getByTestId('ip-plan-ideas').click();
  await side.getByTestId('ai-plan-idea').first().waitFor({ timeout: 10000 });
  const fillText = await side.innerText();
  check('G1. a VLAN group idea says what it adds and its VLAN numbers', /Add the VLAN group Bnuuy/.test(fillText) && /VLAN numbers 10–50/.test(fillText), fillText.slice(0, 500));
  check('G2. a person who is no Steward is told, and cannot accept the group', /Only a Steward can make a VLAN group/.test(fillText) && (await side.locator('[data-testid="ai-plan-idea"]', { hasText: 'Add the VLAN group Bnuuy' }).locator('button[disabled]', { hasText: 'Add to IP plan' }).count()) === 1);
  check('G3. a VLAN says which group it waits for, and a prefix leads with its name', /In the VLAN group Bnuuy, made with it/.test(fillText) && /Name Personal/.test(fillText));
  check('G5. a VLAN that waits for its group cannot be accepted alone, and says how to add both', /which isn’t made yet/.test(fillText) && (await side.locator('[data-testid="ai-plan-idea"]', { hasText: 'VLAN 10' }).locator('button[disabled]', { hasText: 'Add to IP plan' }).count()) === 1);
  await shot('ai-ip-11-vlan-group-idea');
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(500);
  await shot('ai-ip-12-vlan-group-idea-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  fill(false);
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await plan().waitFor({ timeout: 30000 });
  await A.getByTestId('ip-plan-ideas').click();
  await side.getByTestId('ai-plan-idea').first().waitFor({ timeout: 10000 });
  check('G4. a Steward sees no warning and may accept the group', !/Only a Steward can make/.test(await side.innerText()) && (await side.locator('[data-testid="ai-plan-idea"]', { hasText: 'Add the VLAN group Bnuuy' }).locator('button[disabled]', { hasText: 'Add to IP plan' }).count()) === 0);
  await shot('ai-ip-13-vlan-group-idea-steward');

  check('Z1. no page errors', errors.length === 0, errors.join('\n'));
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
