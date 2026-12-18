// Drives the REAL built client against the REAL server through Steward › IP plan (ADR-0083
// decision 7; sign-off alpha v2, 2026-11-14): a steward adds an aggregate, a site block in a
// folder, a LAN with an address and a DHCP range; asks the site block for its next free /24 and
// reserves it under a key, asks again with the same key and gets the same block back; a VRF that
// refuses the same network twice refuses it, with the store's sentence on screen; a VLAN group and
// an ASN range hand out their next free; a reservation is released; the NetBox files download in
// NetBox's columns; a reload reads it all back; route targets, a VRF and a prefix load from NetBox
// files and API JSON; the AI ideas panel opens on the page. Screenshots for the sign-off card,
// light, dark and phone width.
//
//   node scripts/drive-ip-plan.mjs
//
// Needs what drive-folder-place.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and
// `fathom_app` roles, a built client (`cd client && npm run build`), the fathom-server binary
// (`cargo build -p fathom-server --locked`) and Playwright's Chromium. The seed is
// drive-lib/seed_people.rs (Ann the steward), copied under crates/fathom-server/tests for the run
// and deleted.
//
// Screenshots: FATHOM_SHOTS (default /mnt/project-files/briefs/ip-plan/).
// The server is killed BY PORT, never by name.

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
const SHOTS = (process.env.FATHOM_SHOTS ?? '/mnt/project-files/briefs/ip-plan') + '/';
const WORK = process.env.FATHOM_DRIVE_DIR ?? join(process.env.TMPDIR ?? '/tmp', 'fathom-drive-ip-plan');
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

async function runProof(browser, ctxA, seed) {
  const A = await ctxA.newPage();
  const errors = [];
  A.on('pageerror', (e) => errors.push(String(e)));
  const shot = (name, page = A) => page.screenshot({ path: `${SHOTS}${name}.png` });
  const plan = () => A.getByTestId('ip-plan');
  const panel = () => A.getByTestId('ip-plan-panel');
  const form = () => A.getByTestId('ip-plan-form');
  const field = (label) => form().getByLabel(label, { exact: false }).first();
  const pickFolder = async (sel, name) => {
    const label = (await form().locator(`${sel} option`, { hasText: name }).first().textContent()).trim();
    await form().locator(sel).selectOption({ label });
  };

  await signIn(A, seed.steward, STEWARD_PASSWORD);
  await A.getByRole('tab', { name: 'Steward' }).click();

  // A folder to put the site's block in.
  await A.locator('.org-rail__item', { hasText: 'Folders' }).click();
  await A.getByRole('button', { name: 'New site' }).first().click();
  await A.locator('#home-new-scope-label').fill('Northgate');
  await A.getByRole('button', { name: 'Create', exact: true }).click();
  await A.locator('.home-folders__row', { hasText: 'Northgate' }).waitFor({ timeout: 10000 });

  const rail = A.locator('.org-rail__item', { hasText: 'IP plan' });
  check('P0. IP plan is in the Steward rail without the Not finished mark', (await rail.count()) === 1 && (await rail.getByTestId('not-finished').count()) === 0, await rail.innerText());
  await rail.click();
  await plan().waitFor({ timeout: 10000 });
  await A.getByTestId('ip-plan-empty').waitFor({ timeout: 10000 });
  check('P1. an empty plan says where to start', /Start with an aggregate/.test(await plan().innerText()));
  await shot('ip1-empty');

  // The aggregate.
  await A.getByRole('button', { name: 'Add aggregate' }).click();
  await field('Prefix').fill('10.0.0.0/8');
  await field('Where it came from').fill('RFC 1918');
  await A.getByTestId('ip-plan-save').click();
  await panel().waitFor({ timeout: 10000 });
  check('P2. the aggregate is saved and opens in the panel, with its usable count', /Aggregate added/.test(await panel().innerText()) && /16777216 addresses/.test(await panel().innerText()), await panel().innerText());

  // A site block in Northgate.
  await A.getByRole('button', { name: 'Add prefix' }).click();
  await field('Prefix').fill('10.20.0.0/16');
  await form().locator('#ipplan-prefix-status').selectOption('container');
  await pickFolder('#ipplan-prefix-folder', 'Northgate');
  await field('Role').fill('Site');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Prefix added').waitFor({ timeout: 10000 });

  // A LAN, an address in it and a DHCP range.
  await A.getByRole('button', { name: 'Add prefix' }).click();
  await field('Prefix').fill('10.20.1.0/24');
  await field('Role').fill('Staff');
  await field('VLAN ID').fill('120');
  await pickFolder('#ipplan-prefix-folder', 'Northgate');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Prefix added').waitFor({ timeout: 10000 });
  await panel().getByRole('button', { name: 'Add an address in it' }).click();
  check('P3. an address added from a prefix starts with its length', (await field('Address with its length').inputValue()) === '/24');
  await field('Address with its length').fill('10.20.1.1/24');
  await form().locator('#ipplan-address-role').selectOption('vrrp');
  await field('Meant for').fill('core-sw1 vlan120');
  await field('DNS name').fill('gw.northgate.example.net');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Address added').waitFor({ timeout: 10000 });
  await A.getByRole('button', { name: 'Add range' }).click();
  await field('Range').fill('10.20.1.100-10.20.1.199');
  await field('Role').fill('DHCP');
  await form().getByLabel('Populated', { exact: false }).check();
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Range added').waitFor({ timeout: 10000 });

  // Next free /24 in the site block, reserved under a key.
  const tree = A.getByTestId('ip-plan-tree');
  await tree.getByRole('button', { name: /^10\.20\.0\.0\/16/ }).click();
  await panel().getByTestId('ip-plan-length').selectOption('24');
  await panel().getByTestId('ip-plan-look').click();
  await panel().getByTestId('ip-plan-found').waitFor({ timeout: 10000 });
  const found = (await panel().getByTestId('ip-plan-found').innerText()).trim();
  check('N1. next free /24 in 10.20.0.0/16 skips the LAN and offers 10.20.0.0/24', /10\.20\.0\.0\/24/.test(found), found);
  await panel().getByTestId('ip-plan-key').fill('W-1042/lan');
  await panel().getByTestId('ip-plan-reason').fill('Second floor staff');
  await panel().getByLabel('Piece of work').fill('W-1042');
  await shot('ip2-next-free');
  await panel().getByTestId('ip-plan-take').click();
  await panel().getByText(/is yours until you release it/).waitFor({ timeout: 10000 });
  check('N2. the reservation is made, held by the work, ending in 30 days', /W-1042/.test(await panel().innerText()) && /reservation/i.test(await panel().innerText()) && /Ends\s+\d{4}-\d{2}-\d{2}/.test(await panel().innerText()), await panel().innerText());

  // The same key again gives the same block back.
  await tree.getByRole('button', { name: /^10\.20\.0\.0\/16/ }).click();
  await panel().getByTestId('ip-plan-length').selectOption('24');
  await panel().getByTestId('ip-plan-look').click();
  await panel().getByTestId('ip-plan-found').waitFor({ timeout: 10000 });
  const second = (await panel().getByTestId('ip-plan-found').innerText()).trim();
  check('N3. looking again offers the next /24, 10.20.2.0/24', /10\.20\.2\.0\/24/.test(second), second);
  await panel().getByTestId('ip-plan-key').fill('W-1042/lan');
  await panel().getByTestId('ip-plan-reason').fill('Asked twice');
  await panel().getByTestId('ip-plan-take').click();
  await panel().getByText(/answered before/).waitFor({ timeout: 10000 });
  check('N4. the same key gives the same block back, not a second one', /10\.20\.0\.0\/24, unchanged/.test(await panel().innerText()), await panel().innerText());
  check('N5. only one reservation is in the tree', (await tree.getByRole('button', { name: /Reserved for/ }).count()) === 1);
  await shot('ip3-tree');

  // A past end shows lapsed.
  await A.getByRole('button', { name: 'Add reservation' }).click();
  await field('What it holds').fill('10.20.1.9');
  await field('Reason').fill('Old printer');
  await form().locator('#ipplan-reservation-ends').fill('2026-11-01');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Reservation added').waitFor({ timeout: 10000 });
  check('N6. a reservation past its end is marked lapsed', /lapsed/.test(await panel().innerText()) && (await A.locator('.ipplan__row--lapsed').count()) === 1, await panel().innerText());

  // Release it.
  await panel().getByTestId('ip-plan-delete').click();
  await shot('ip4-release');
  await panel().getByTestId('ip-plan-delete-yes').click();
  await panel().waitFor({ state: 'detached', timeout: 10000 });
  await A.locator('.ipplan__row--lapsed').waitFor({ state: 'detached', timeout: 10000 }).catch(() => undefined);
  check('N7. released, it is gone from the tree', (await A.locator('.ipplan__row--lapsed').count()) === 0);

  // Edit: the LAN's role.
  await tree.getByRole('button', { name: /^10\.20\.1\.0\/24/ }).click();
  await panel().getByRole('button', { name: 'Edit' }).click();
  await field('Role').fill('Staff, floor 1');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Saved.').waitFor({ timeout: 10000 });
  await tree.getByText(/Staff, floor 1/).waitFor({ timeout: 10000 }).catch(() => undefined);
  check('E1. a change is saved and shown', /Staff, floor 1/i.test(await tree.innerText()));
  await shot('ip5-block-panel');

  // A VRF that refuses the same network twice.
  await A.getByTestId('ip-plan-tab-vrfs').click();
  await A.getByRole('button', { name: 'Add route target' }).click();
  await field('Route target').fill('65000:100');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Route target added').waitFor({ timeout: 10000 });
  await A.getByRole('button', { name: 'Add VRF' }).click();
  await field('Name').fill('CUSTOMER-A');
  await field('Route distinguisher').fill('65000:1');
  await form().getByLabel('Refuse the same network twice').check();
  await form().getByLabel('65000:100').first().check();
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('VRF added').waitFor({ timeout: 10000 });
  await shot('ip6-vrfs');
  await A.getByTestId('ip-plan-tab-addresses').click();
  for (const attempt of [1, 2]) {
    await A.getByRole('button', { name: 'Add prefix' }).click();
    await field('Prefix').fill('192.0.2.0/24');
    await form().locator('#ipplan-prefix-vrf').selectOption({ label: 'CUSTOMER-A' });
    await A.getByTestId('ip-plan-save').click();
    if (attempt === 1) await panel().getByText('Prefix added').waitFor({ timeout: 10000 });
  }
  await A.getByTestId('ip-plan-form-error').waitFor({ timeout: 10000 });
  const refusal = await A.getByTestId('ip-plan-form-error').innerText();
  check('V1. the VRF refuses the same network twice, and the page shows the store’s own sentence', refusal.length > 10 && !/^refused$/i.test(refusal), refusal);
  await A.getByTestId('ip-plan-form-error').scrollIntoViewIfNeeded();
  await shot('ip7-refused');
  await form().getByRole('button', { name: 'Cancel' }).click();
  await A.getByTestId('ip-plan-vrf').selectOption({ label: 'CUSTOMER-A' });
  check('V2. the VRF picker shows the VRF’s own tree', /192\.0\.2\.0\/24/.test(await tree.innerText()) && !/10\.0\.0\.0\/8/.test(await tree.innerText()));
  await A.getByTestId('ip-plan-vrf').selectOption({ label: 'Global table' });

  // VLANs.
  await A.getByTestId('ip-plan-tab-vlans').click();
  await A.getByRole('button', { name: 'Add VLAN group' }).click();
  await field('Name').fill('Campus');
  await field('VLAN IDs').fill('100-199');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('VLAN group added').waitFor({ timeout: 10000 });
  await panel().getByTestId('ip-plan-look').click();
  await panel().getByTestId('ip-plan-found').waitFor({ timeout: 10000 });
  check('L1. next free VLAN in 100-199 is 100', /100/.test(await panel().getByTestId('ip-plan-found').innerText()));
  await panel().getByTestId('ip-plan-key').fill('W-1042/vlan');
  await panel().getByLabel('Name').fill('Staff');
  await panel().getByTestId('ip-plan-take').click();
  await panel().getByText(/is yours/).waitFor({ timeout: 10000 });
  check('L2. the VLAN is taken and listed in its group', /100/.test(await plan().innerText()) && /Staff/.test(await plan().innerText()));
  await shot('ip8-vlans');

  // AS numbers.
  await A.getByTestId('ip-plan-tab-asns').click();
  await A.getByRole('button', { name: 'Add ASN range' }).click();
  await field('Name').fill('Private 4-byte');
  await field('First').fill('4200000000');
  await field('Last').fill('4200000999');
  await field('RIR').fill('RFC 6996');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('ASN range added').waitFor({ timeout: 10000 });
  await panel().getByTestId('ip-plan-look').click();
  await panel().getByTestId('ip-plan-found').waitFor({ timeout: 10000 });
  await panel().getByTestId('ip-plan-key').fill('W-1042/asn');
  await panel().getByLabel('Meant for').fill('Northgate edge');
  await panel().getByTestId('ip-plan-take').click();
  await panel().getByText(/is yours/).waitFor({ timeout: 10000 });
  check('A1. the next free ASN is taken from the range', /4200000000/.test(await plan().innerText()) && /Northgate edge/.test(await plan().innerText()), await plan().innerText());
  await shot('ip9-asns');

  // NetBox files.
  await A.getByTestId('ip-plan-tab-addresses').click();
  await A.getByTestId('ip-plan-netbox').locator('summary').click();
  await shot('ip10-netbox');
  const [download] = await Promise.all([A.waitForEvent('download'), A.getByRole('button', { name: 'prefixes.csv' }).click()]);
  const csvText = readFileSync(await download.path(), 'utf8');
  check('X1. prefixes.csv has NetBox’s columns and the planned blocks', csvText.startsWith('prefix,vrf,vlan,status,role,is_pool,mark_utilized,description') && /10\.20\.1\.0\/24,,120,active/.test(csvText) && /192\.0\.2\.0\/24,CUSTOMER-A/.test(csvText) && /10\.20\.0\.0\/24,,,reserved/.test(csvText), csvText);
  await A.getByTestId('ip-plan-netbox').locator('summary').click();

  // A reload reads it back.
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await A.getByTestId('ip-plan-tree').waitFor({ timeout: 10000 });
  const after = await A.getByTestId('ip-plan-tree').innerText();
  check('R1. after a reload the tree is read back from the server', /10\.0\.0\.0\/8/.test(after) && /10\.20\.1\.1\/24/.test(after) && /Reserved for W-1042/i.test(after) && /Northgate/i.test(after), after);
  await A.getByTestId('ip-plan-tree').getByRole('button', { name: /^10\.20\.1\.0\/24/ }).click();
  await shot('ip11-light');

  // Dark and phone width.
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(800);
  await shot('ip12-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  await A.setViewportSize({ width: 390, height: 844 });
  await plan().scrollIntoViewIfNeeded();
  await A.waitForTimeout(300);
  await shot('ip13-phone');
  const overflow = await A.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  check('M1. at phone width the page does not scroll sideways', overflow <= 1, `overflow ${overflow}px`);
  await A.setViewportSize(VIEWPORT);

  // The AI's ideas on this page (sign-off r-ipam-ideas). The list is a fixture served to the page:
  // an AI key and a signed suggestion are proved by the server test
  // an_ai_suggests_an_ip_plan_entry_and_a_person_accepts_or_dismisses_it; this shows the panel.
  const idea = (n, kind, fields, why) => ({ id: `01KIDEA${String(n).padStart(19, '0')}`, key: 'k', owner: 'o', ownerName: 'Ann Alder', kind, folder: null, fields, why, state: 'open', decidedBy: null, record: null, createdAt: Date.now() - n * 60000, decidedAt: null, version: 1 });
  const IDEAS = /\/ipam\/ideas$/;
  await A.route(IDEAS, (route) =>
    route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify({
        ideas: [
          idea(3, 'prefix', { prefix: '192.168.70.0/24', status: 'active', role: 'Printers' }, 'The office floor has six printers on the users VLAN; a block of their own keeps them apart.'),
          idea(9, 'reservation', { prefix: '192.168.80.0/29', reason: 'New WAN hand-off', ends: '2027-01-12' }, 'The DIA order needs a /29 before the router arrives.'),
        ],
      }),
    }),
  );
  // Home keeps the page mounted, so a reload is what asks for the ideas again.
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.locator('.home, .drawing, .shell-bar').first().waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await A.getByTestId('ip-plan').waitFor({ timeout: 30000 });
  await A.getByTestId('ip-plan-ideas').waitFor({ timeout: 30000 });
  check('G1. the IP plan page says two AI ideas wait', /^AI ideas \(2\)$/i.test((await A.getByTestId('ip-plan-ideas').innerText()).trim()), await A.getByTestId('ip-plan-ideas').innerText());
  await A.getByTestId('ip-plan-ideas').click();
  const ideasPanel = A.getByTestId('ip-plan-ideas-panel');
  await ideasPanel.getByTestId('ai-plan-idea').first().waitFor({ timeout: 10000 });
  const ideasText = await ideasPanel.innerText();
  check('G2. each idea says what it adds, why, and offers Add to IP plan and Dismiss', /Add the prefix 192\.168\.70\.0\/24/.test(ideasText) && /Reserve 192\.168\.80\.0\/29/.test(ideasText) && (await ideasPanel.getByRole('button', { name: 'Add to IP plan' }).count()) === 2, ideasText);
  await shot('ip24-ai-ideas');
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(600);
  await shot('ip25-ai-ideas-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  await A.setViewportSize({ width: 390, height: 844 });
  await ideasPanel.scrollIntoViewIfNeeded();
  await A.waitForTimeout(300);
  await shot('ip26-ai-ideas-phone');
  await A.setViewportSize(VIEWPORT);
  await A.unroute(IDEAS);

  // The difference checks (decision 2): a plan for the sample home lab's space, then the sample's Checks.
  await A.getByRole('button', { name: 'Add aggregate' }).click();
  await field('Prefix').fill('192.168.0.0/16');
  await field('Where it came from').fill('RFC 1918');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Aggregate added').waitFor({ timeout: 10000 });
  await A.getByRole('button', { name: 'Add prefix' }).click();
  await field('Prefix').fill('192.168.30.0/25');
  await field('Role').fill('Cameras');
  await A.getByTestId('ip-plan-save').click();
  await panel().getByText('Prefix added').waitFor({ timeout: 10000 });
  for (const [address, meant] of [['192.168.10.1/24', 'router-1 LAN'], ['192.168.20.1/24', 'router-1 guest']]) {
    await A.getByRole('button', { name: 'Add address' }).click();
    await field('Address with its length').fill(address);
    await field('Meant for').fill(meant);
    await A.getByTestId('ip-plan-save').click();
    await panel().getByText('Address added').waitFor({ timeout: 10000 });
  }
  await A.getByRole('tab', { name: 'Designs' }).click();
  await A.getByRole('button', { name: 'Open sample' }).click();
  await A.locator('.drawing').waitFor({ timeout: 30000 });
  if ((await A.locator('[data-testid=checks-panel]').count()) === 0) await A.locator('[data-testid=dock-checks]').click();
  const checksPanel = A.locator('[data-testid=checks-panel]');
  await checksPanel.locator('[data-rule="ip-plan.not-drawn"]').waitFor({ timeout: 30000 });
  const ruleCount = (rule) => checksPanel.locator(`[data-rule="${rule}"]`).count();
  const panelText = await checksPanel.innerText();
  check('D1. three cameras drawn as /24 where the plan says /25 are each a different length', (await ruleCount('ip-plan.different-length')) === 3 && /192\.168\.30\.21\/24, but the plan says 192\.168\.30\.0\/25/.test(panelText), panelText);
  check('D2. the LAN nothing plans is one finding, under the aggregate', (await ruleCount('ip-plan.not-planned')) === 1 && /192\.168\.10\.0\/24 is drawn here but is not in the IP plan/.test(panelText), panelText);
  check('D3. the guest address planned for router-1 and not drawn on it is found', /192\.168\.20\.1\/24 is planned for router-1 but is not drawn on it/.test(panelText), panelText);
  check('D4. the planned router-1 LAN address matches, so it is not found', !/192\.168\.10\.1\/24/.test(panelText), panelText);
  await shot('ip14-checks');
  await checksPanel.locator('[data-rule="ip-plan.not-planned"]').getByRole('button', { name: 'Why?' }).click();
  await A.getByTestId('checks-why').waitFor({ timeout: 10000 });
  check('D5. Why? says where to add it', /Add 192\.168\.10\.0\/24 under 192\.168\.0\.0\/16 in Steward › IP plan/.test(await A.getByTestId('checks-why').innerText()), await A.getByTestId('checks-why').innerText());
  await shot('ip15-checks-why');
  await A.emulateMedia({ colorScheme: 'dark' });
  await A.waitForTimeout(800);
  await shot('ip16-checks-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  await A.getByTestId('checks-why').getByRole('button', { name: 'Close' }).click();

  // The planned guest address is marked on router-1 on the canvas (decision 7).
  const mark = A.getByTestId('planned-mark');
  await mark.first().waitFor({ timeout: 10000 });
  check('K1. the planned address is marked on router-1 in the plan colour', (await mark.count()) === 1 && (await mark.innerText()).trim() === 'PLAN 192.168.20.1/24', await mark.allInnerTexts());
  const box = await mark.boundingBox();
  if (box) await A.screenshot({ path: `${SHOTS}ip17-canvas-mark.png`, clip: { x: Math.max(0, box.x - 260), y: Math.max(0, box.y - 70), width: 560, height: 260 } });

  // Ignore hides it here, mark and all, and says so; Show again brings it back.
  const undrawn = () => checksPanel.locator('[data-rule="ip-plan.not-drawn"]');
  await undrawn().getByRole('button', { name: 'Ignore' }).click();
  await A.getByTestId('checks-aside').waitFor({ timeout: 10000 });
  check('K2. Ignore hides the finding and its canvas mark, and says one is ignored', (await undrawn().count()) === 0 && (await mark.count()) === 0 && /1 IP plan finding ignored in this browser/.test(await A.getByTestId('checks-aside').innerText()), await A.getByTestId('checks-aside').innerText());
  await shot('ip18-ignored');
  await A.getByTestId('checks-aside').getByRole('button', { name: 'Show again' }).click();
  await undrawn().waitFor({ timeout: 10000 });
  check('K3. Show again brings it back', (await undrawn().count()) === 1 && (await mark.count()) === 1);

  // Adopt puts the unplanned LAN into the plan, and the finding goes.
  await checksPanel.locator('[data-rule="ip-plan.not-planned"]').getByRole('button', { name: 'Adopt' }).click();
  await checksPanel.locator('[data-rule="ip-plan.not-planned"]').waitFor({ state: 'detached', timeout: 15000 });
  check('K4. Adopt adds the drawn network to the plan, and the finding goes', (await ruleCount('ip-plan.not-planned')) === 0);

  // Open sample asked whether Ann runs the server, to put the sample in a Practice space; she does not, so it opened
  // in her organisation. That question is answered quietly: Home says nothing was refused and still offers Admin
  // (ADR-0055 decision 9), since Ann never asked for it.
  await A.locator('.shell-bar__brand').click();
  await A.getByRole('tab', { name: 'Designs' }).click();
  await A.getByTestId('home-designs').waitFor({ timeout: 10000 });
  const homeNotice = await A.locator('.home__centre > [role=alert]').allInnerTexts();
  check('S1. after Open sample Home shows no refusal', homeNotice.length === 0, homeNotice.join(' | '));
  check('S2. and still offers Admin', (await A.getByTestId('console-entry').count()) === 1);
  // Open sample reopens the same copy (ui-r1-sample A), so the second design is the practice lab: the same network
  // with mistakes planted, drawing the same addresses. In use twice, found through the estate index.
  await A.getByRole('button', { name: 'Open practice lab' }).click();
  await A.locator('.drawing').waitFor({ timeout: 30000 });
  if ((await A.locator('[data-testid=checks-panel]').count()) === 0) await A.locator('[data-testid=dock-checks]').click();
  await checksPanel.locator('[data-rule="ip-plan.in-use-twice"]').first().waitFor({ timeout: 60000 });
  const twice = await checksPanel.locator('[data-rule="ip-plan.in-use-twice"]').allInnerTexts();
  check('K5. an address the plan holds, drawn in another design too, is in use twice', twice.length > 0 && twice.some((t) => /192\.168\.10\.1 on router-1 is also drawn on router-1 in Sample home lab/.test(t)), twice.join(' | '));
  await shot('ip19-in-use-twice');

  // NetBox files in (decision 6): a prefixes file and a VLAN pair, previewed, then added.
  writeFileSync(join(WORK, 'prefixes.csv'), 'Prefix,Status,VRF,Role,Is Pool,Description\n192.168.30.0/25,Active,,Cameras,,\n192.168.40.0/24,Active,,IoT,,from NetBox\n192.168.50.0/24,Reserved,,,,\n10.99.0.0/33,Active,,,,\n');
  writeFileSync(join(WORK, 'vlan-groups.csv'), 'name,slug,vid_ranges,description\nHome,home,1-4094,\n');
  writeFileSync(join(WORK, 'vlans.csv'), 'group,vid,name,status,description\nHome,30,cameras,active,\nHome,40,iot,active,\n');
  await A.locator('.shell-bar__brand').click();
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await A.getByTestId('ip-plan-import').click();
  await A.getByTestId('ip-plan-import-file').setInputFiles([join(WORK, 'prefixes.csv'), join(WORK, 'vlan-groups.csv'), join(WORK, 'vlans.csv')]);
  await A.getByTestId('ip-plan-import-counts').waitFor({ timeout: 30000 });
  const counts = await A.getByTestId('ip-plan-import-counts').innerText();
  check('I1. the files are read through the gate and each row is New, Match or not read', /5 new · 1 already in the plan · 0 differ · 1 not read/.test(counts), counts);
  await shot('ip20-import-preview');
  await A.getByTestId('ip-plan-import-add').click();
  await A.getByTestId('ip-plan-import-done').waitFor({ timeout: 30000 });
  const done = await A.getByTestId('ip-plan-import-done').innerText();
  check('I2. Add makes the five new records', /Added 5\./.test(done), done);
  await A.getByTestId('ip-plan-tree').getByText('192.168.50.0/24').first().waitFor({ timeout: 15000 });
  const imported = await A.getByTestId('ip-plan-tree').innerText();
  check('I3. the new prefixes are in the tree', /192\.168\.40\.0\/24/.test(imported) && /192\.168\.50\.0\/24/.test(imported), imported);
  await A.getByTestId('ip-plan-tree').getByText('192.168.40.0/24').first().evaluate((el) => el.scrollIntoView({ block: 'center' }));
  await shot('ip21-import-done');
  await A.getByTestId('ip-plan-tab-vlans').click();
  check('I4. the VLAN group and its two VLANs are in', /Home/i.test(await plan().innerText()) && /cameras/i.test(await plan().innerText()) && /iot/i.test(await plan().innerText()), await plan().innerText());

  // NetBox files in, part two (step 6): route targets, a VRF naming them, and JSON saved from NetBox's API.
  writeFileSync(join(WORK, 'route-targets.csv'), 'name,tenant,description\n65010:100,,hub\n65010:200,,spokes\n');
  const nested = (id, name) => ({ id, url: `https://netbox.example/api/ipam/x/${id}/`, display: name, name, description: '' });
  writeFileSync(
    join(WORK, 'vrfs.json'),
    JSON.stringify({ count: 1, next: null, previous: null, results: [{ id: 7, url: 'u', display: 'CUSTOMER-B', name: 'CUSTOMER-B', rd: '65000:2', tenant: null, enforce_unique: true, description: 'from the API', comments: '', import_targets: [nested(1, '65010:100'), nested(2, '65010:200')], export_targets: [nested(1, '65010:100')], tags: [], custom_fields: {} }] }),
  );
  writeFileSync(
    join(WORK, 'prefixes.json'),
    JSON.stringify({
      count: 1,
      next: null,
      previous: null,
      results: [{ id: 9, url: 'u', display: '198.51.100.0/24', family: { value: 4, label: 'IPv4' }, prefix: '198.51.100.0/24', vrf: { ...nested(7, 'CUSTOMER-B'), rd: '65000:2' }, status: { value: 'active', label: 'Active' }, role: null, is_pool: false, mark_utilized: false, description: 'customer B LAN', tags: [], custom_fields: {}, _depth: 0 }],
    }),
  );
  await A.getByTestId('ip-plan-import').click();
  await A.getByTestId('ip-plan-import-file').setInputFiles([join(WORK, 'prefixes.json'), join(WORK, 'vrfs.json'), join(WORK, 'route-targets.csv')]);
  await A.getByTestId('ip-plan-import-counts').waitFor({ timeout: 30000 });
  const counts2 = await A.getByTestId('ip-plan-import-counts').innerText();
  check('J1. route targets, a VRF from the API and a prefix in it are read as four new rows', /4 new · 0 already in the plan · 0 differ/.test(counts2), counts2);
  await shot('ip22-import-json');
  await A.getByTestId('ip-plan-import-add').click();
  await A.getByTestId('ip-plan-import-done').waitFor({ timeout: 30000 });
  const done2 = await A.getByTestId('ip-plan-import-done').innerText();
  check('J2. Add makes all four, targets before the VRF that names them', /Added 4\./.test(done2) && !/refused/.test(done2), done2);
  await A.getByTestId('ip-plan-tab-vrfs').click();
  await plan().getByText('CUSTOMER-B').first().waitFor({ timeout: 15000 });
  const vrfText = await plan().innerText();
  check('J3. the VRF imports both targets and exports one', /CUSTOMER-B[\s\S]*65000:2[\s\S]*65010:100, 65010:200[\s\S]*65010:100/.test(vrfText), vrfText);
  await shot('ip23-vrf-targets');

  check('F1. no page errors', errors.length === 0, errors.join(' | '));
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
