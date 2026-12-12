// Drives the REAL built client against a REAL server through UI review round 1, package 3
// (sign-off cards ui-r1-work and ui-r1-editor-lens, approved 2026-12-11):
//
//   - Work is the design's fifth view: pressing it in the bar keeps the design (path, side panels), lists this
//     design's work, and "Every site" gives the whole list; a view tab goes back to the drawing.
//   - The bar's mark follows the place: Steward after Work leaves no view marked.
//   - The same five lenses at the left of the tool row on Canvas, Inventory and the Sheet; the ones that change
//     nothing there are greyed with a reason; on a phone they fold into one picker.
//   - One editor: the canvas panel and Inventory's page show Details · Ports · Logins · Notes · History, and
//     "Plugged into" sits in Ports.
//
//   node scripts/drive-ui-r1-work.mjs     (after cargo build -p fathom-server and npm run build in client/)
//
// The first run and the organisation are walked as drive-add-equipment.mjs walks them.

import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, URL } from 'node:url';
import { migrateUrl, runtimeUrl, superuserUrl } from './drive-lib/db.mjs';
import { base32Decode, totpCode } from './drive-lib/kit.mjs';

const ROOT = process.env.FATHOM_ROOT ?? fileURLToPath(new URL('..', import.meta.url));
// `CARGO_TARGET_DIR` is set per worktree in this project, so the binary is
// not always under ./target -- and the binary this drive wants is the one
// built beside the client it is driving.
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? join(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? join(TARGET_DIR, 'debug', 'fathom-server');
const PORT = 18139;
const BASE_URL = `http://127.0.0.1:${PORT}`;
const DB_NAME = 'fathom_ui_r1_work';
const RUNTIME_URL = runtimeUrl(DB_NAME);
const MIGRATE_URL = migrateUrl(DB_NAME);
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const PLAYWRIGHT = process.env.PW_PLAYWRIGHT ?? '/opt/node22/lib/node_modules/playwright/index.mjs';
// The setup password the server is started with (ADR-0057).
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const ADDRESS = 'owner@example.test';
const CREDENTIAL = 'harbour-lantern-copper-nine';

const WORK = process.env.FATHOM_DRIVE_DIR ?? join(tmpdir(), 'fathom-drive-ui-r1-work');
const SHOTS = process.env.FATHOM_SHOTS ?? join(WORK, 'shots');
mkdirSync(WORK, { recursive: true });
mkdirSync(SHOTS, { recursive: true });

let failures = 0;
function check(what, ok, detail = '') {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}${detail ? ' — ' + detail : ''}`);
  if (!ok) failures += 1;
}

function sh(cmd, args, options = {}) {
  const r = spawnSync(cmd, args, { encoding: 'utf8', ...options });
  if (r.status !== 0 && !options.allowFailure) {
    throw new Error(`${cmd} ${args.join(' ')} failed:\n${r.stdout ?? ''}${r.stderr ?? ''}`);
  }
  return r;
}

const psql = (sql, o = {}) => sh('psql', ['-d', superuserUrl('postgres'), '-qc', sql], o);

async function waitForHttp(url, attempts = 200) {
  for (let i = 0; i < attempts; i += 1) {
    try {
      return await fetch(url);
    } catch {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  throw new Error(`${url} never answered`);
}

let serverProc = null;
function stopServer() {
  // BY PORT. `pkill -f fathom-server` would kill another agent's run.
  sh('fuser', ['-k', `${PORT}/tcp`], { allowFailure: true });
  if (serverProc) serverProc.kill('SIGTERM');
}

function firstField(bytes) {
  const len = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
  return new TextDecoder().decode(bytes.slice(4, 4 + len));
}

async function setupState(baseUrl) {
  const response = await fetch(`${baseUrl}/setup/state`);
  if (response.status !== 200) return `HTTP ${response.status}`;
  return firstField(new Uint8Array(await response.arrayBuffer()));
}

// --- the authenticator app, in Node (RFC 6238, as credentials.rs) ----------

const currentStep = () => Math.floor(Date.now() / 1000 / 30);

/** A code for a step this run has not spent yet. */
async function freshCode(secret, spentSteps) {
  for (;;) {
    const step = currentStep();
    if (!spentSteps.has(step)) {
      spentSteps.add(step);
      return totpCode(secret, step);
    }
    await new Promise((r) => setTimeout(r, 1000));
  }
}

/** `predicate` may be sync or async — every caller here needs the latter, so
 * this awaits it rather than testing a `Promise` object's truthiness. */
async function waitUntil(predicate, timeoutMs = 10000) {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    if (await predicate()) return true;
    await new Promise((r) => setTimeout(r, 100));
  }
  return await predicate();
}

// --- the two doors this drive walks through --------------------------------

/**
 * The first run, repeated from `drive-two-custodies.mjs` rather than shared
 * (a helper module would be a second implementation of the screens' contract
 * to keep in step with). Hands back the confirmed secret to sign in with.
 */
async function walkTheFirstRun(page, { token, address, password, spent }) {
  await page.waitForSelector('#firstrun-token', { timeout: 20000 });
  await page.fill('#firstrun-token', token);
  await page.click('form.signin__card button[type=submit]');

  await page.waitForSelector('#firstrun-password', { timeout: 20000 });
  await page.fill('#firstrun-password', password);
  await page.fill('#firstrun-password-again', password);
  await page.click('form.signin__card button[type=submit]');

  await page.waitForSelector('.signin__section', { timeout: 25000 });
  if ((await page.locator('[data-testid="totp-secret"]').count()) === 0) {
    await page.click('.signin__section button.signin__submit');
  }
  await page.waitForSelector('[data-testid="totp-secret"]', { timeout: 20000 });
  const secretText = (await page.locator('[data-testid="totp-secret"]').innerText()).trim();
  const secret = base32Decode(secretText);
  await page.fill('#account-code', await freshCode(secret, spent));
  await page.click('form.signin__section:has(#account-code) button[type=submit]');

  await page.waitForSelector('.authenticator__codes', { timeout: 25000 });
  const box = page.locator('[role="checkbox"]');
  await box.click();
  await page.click('.signin__section:has(.authenticator__codes) button.signin__submit');

  await page.waitForSelector('#firstrun-code', { timeout: 20000 });
  await page.fill('#firstrun-code', await freshCode(secret, spent));
  await page.click('form.signin__card button[type=submit]');

  await page.waitForSelector('.home', { timeout: 30000 });
  return { secret };
}

// ---------------------------------------------------------------------------

async function main() {
  if (!existsSync(join(ROOT, 'client', 'dist', 'index.html'))) {
    throw new Error('no built client. Run: cd client && npm ci --ignore-scripts && npm run build');
  }
  if (!existsSync(SERVER_BIN)) {
    throw new Error(`no server binary at ${SERVER_BIN}. Run: cargo build -p fathom-server --locked`);
  }

  console.log(`==> database ${DB_NAME}`);
  psql(`DROP DATABASE IF EXISTS ${DB_NAME} WITH (FORCE);`, { allowFailure: true });
  psql(`CREATE DATABASE ${DB_NAME} OWNER fathom_test;`);

  const masterKey = join(WORK, 'master.key');
  const chainKey = join(WORK, 'chain.key');
  for (const path of [masterKey, chainKey]) rmSync(path, { force: true });
  writeFileSync(masterKey, Buffer.alloc(32, 41), { mode: 0o400 });
  writeFileSync(chainKey, Buffer.alloc(32, 43), { mode: 0o400 });

  sh('fuser', ['-k', `${PORT}/tcp`], { allowFailure: true });
  const env = { ...process.env };
  delete env.DATABASE_URL;
  serverProc = spawn(SERVER_BIN, [], {
    cwd: ROOT,
    env: {
      ...env,
      DATABASE_URL: RUNTIME_URL,
      FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL,
      FATHOM_SCHEMA_ROOT: join(ROOT, 'schema'),
      FATHOM_CLIENT_ROOT: join(ROOT, 'client', 'dist'),
      FATHOM_MASTER_KEY: `file://${masterKey}`,
      FATHOM_CHAIN_KEY: `file://${chainKey}`,
      FATHOM_OPERATOR_NOTICE_ADDRESS: ADDRESS,
      FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
      FATHOM_BIND: `127.0.0.1:${PORT}`,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let serverLog = '';
  serverProc.stdout.on('data', (d) => (serverLog += d.toString()));
  serverProc.stderr.on('data', (d) => (serverLog += d.toString()));

  try {
    const health = await waitForHttp(`${BASE_URL}/health`);
    check('the server answers /health with this worktree’s built client behind it', health.status === 200);
  } catch (e) {
    console.log(serverLog.slice(-3000));
    throw e;
  }

  const stateBefore = await setupState(BASE_URL);
  check('GET /setup/state says pending on a fresh install', stateBefore === 'pending', stateBefore);

  const pwModule = await import(PLAYWRIGHT);
  const { chromium } = pwModule.default ?? pwModule;
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });

  const errors = [];
  async function openContext(label) {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    page.on('pageerror', (e) => errors.push(`${label}: ${e}`));
    return page;
  }

  let shotNumber = 0;
  const shots = [];
  const shot = async (page, name) => {
    shotNumber += 1;
    const path = join(SHOTS, `${String(shotNumber).padStart(2, '0')}-${name}.png`);
    await page.screenshot({ path });
    shots.push(path);
    console.log(`     shot ${path}`);
  };

  // ---- 1. the first run, ending signed in on Home ----------------------------
  const pageA = await openContext('A');
  let inFlight = 0;
  let peak = 0;
  const refused = [];
  const signed = (request) => request.headers()['fathom-signature'] !== undefined;
  pageA.on('request', (request) => {
    if (!signed(request)) return;
    inFlight += 1;
    peak = Math.max(peak, inFlight);
  });
  const settle = (request) => {
    if (signed(request)) inFlight -= 1;
  };
  pageA.on('requestfinished', settle);
  pageA.on('requestfailed', settle);
  pageA.on('response', (response) => {
    if (response.status() === 401) refused.push(`${response.request().method()} ${new URL(response.url()).pathname}`);
  });
  const spent = new Set();
  await pageA.goto(`${BASE_URL}/`, { waitUntil: 'networkidle' });
  const { secret } = await walkTheFirstRun(pageA, {
    token: SETUP_PASSWORD,
    address: ADDRESS,
    password: CREDENTIAL,
    spent,
  });
  check('the first run ends signed in on Home', true);

  // ---- 2. an organisation (drive-fresh-install.mjs's steps) ----------------
  const tab = pageA;
  await tab.waitForSelector('[data-testid="console-entry"]', { timeout: 10000 });
  await tab.click('[data-testid="console-entry"]');
  await tab.waitForSelector('.console__section', { timeout: 25000 });
  await tab.click('[data-testid="console-tab-organisations"]');
  await tab.fill('#console-org-name', 'Owner Networks');
  await tab.getByRole('button', { name: 'Create the organisation and its setup link' }).click();
  await tab.waitForSelector('li.console__minted-row', { timeout: 15000 });
  await tab.getByRole('button', { name: 'Claim it now' }).click();
  await tab.waitForSelector('#claim-token', { timeout: 15000 });
  await tab.getByRole('button', { name: 'Claim', exact: true }).click();
  await tab.waitForSelector('[data-testid="recovery-key"]', { timeout: 20000 });
  await tab.locator('[role="checkbox"]').click();
  await tab.getByRole('button', { name: 'Continue' }).click();
  await tab.waitForSelector('.home', { timeout: 20000 });
  await tab.waitForTimeout(1000);
  check('an organisation exists and the person is still signed in', (await tab.locator('#signin-password').count()) === 0);

  const barWords = async () => (await tab.locator('.shell-bar__tabs--views .shell-bar__tab').allInnerTexts()).map((t) => t.trim().toLowerCase());
  check('a fresh Home names the same five in the bar (ui-r1-rules)', JSON.stringify(await barWords()) === JSON.stringify(['diagram', 'canvas', 'inventory', 'sheet', 'work']), (await barWords()).join(' '));
  await shot(tab, 'home-fresh-bar-light');

  // ---- 3. open the sample ----------------------------------------------------
  await tab.getByRole('tab', { name: 'Designs' }).click();
  await tab.waitForTimeout(800);
  await tab.getByRole('button', { name: 'Open sample' }).click();
  await tab.waitForSelector('.react-flow__pane', { timeout: 30000 });
  await tab.waitForTimeout(4000);
  // The design's own crumb can land after the canvas when the sample first makes the Practice space (#426).
  await tab.waitForSelector('.shell-bar__path .shell-bar__path-label--current', { timeout: 15000 });
  const pathBefore = (await tab.locator('.shell-bar__path').innerText()).trim();
  check('the sample is open on the canvas', (await tab.locator('.react-flow__pane').count()) > 0, pathBefore);

  // ---- 4. Work is the design's fifth view (ui-r1-work, pick A) --------------------
  await tab.click('[data-testid="view-work"]');
  await tab.waitForSelector('[data-testid="design-work"]', { timeout: 15000 });
  await tab.waitForSelector('[data-testid="work-page"] select[aria-label="Site"]', { timeout: 15000 });
  await tab.waitForTimeout(800);
  const pathOnWork = (await tab.locator('.shell-bar__path').innerText()).trim();
  check('Work keeps the design: the path is the same as on the canvas', pathOnWork === pathBefore, `${pathBefore} -> ${pathOnWork}`);
  check('Work does not go Home', (await tab.locator('.home').count()) === 0);
  check('the bar marks Work as current', (await tab.locator('[data-testid="view-work"][aria-current="page"]').count()) === 1);
  check('the side panels stay (the right-hand dock is there)', (await tab.locator('[data-testid^="dock-"]').count()) > 0);
  const site = tab.locator('[data-testid="work-page"] select[aria-label="Site"]');
  const siteName = (await site.locator('option:checked').innerText()).trim();
  check('Work starts on this design, not every site', siteName !== 'Every site' && pathBefore.toLowerCase().includes(siteName.toLowerCase()), `${siteName} / path: ${pathBefore.replace(/\n/g, ' ')}`);
  await shot(tab, 'work-in-design-light');
  await site.selectOption('');
  await tab.waitForTimeout(400);
  check('"Every site" gives the whole list', (await site.locator('option:checked').innerText()).trim() === 'Every site');
  await site.selectOption({ index: 1 });
  await tab.click('[data-testid="view-canvas"]');
  await tab.waitForSelector('.react-flow__pane', { timeout: 15000 });
  check('a view tab goes back to the drawing', (await tab.locator('[data-testid="design-work"]').count()) === 0);

  // ---- 5. the lenses on the canvas (ui-r1-editor-lens, lenses A) ------------------------
  const lensOrder = async () => tab.locator('[data-testid^="lens-"]').evaluateAll((els) => els.map((e) => e.getAttribute('data-testid').slice(5) + (e.getAttribute('aria-disabled') === 'true' ? '(off)' : '')));
  const canvasLenses = await lensOrder();
  // Power draws on the canvas since MOD-7 (#421), so only Owner is greyed there.
  check('the canvas shows the five lenses, Owner greyed', JSON.stringify(canvasLenses) === JSON.stringify(['cables', 'links', 'routing', 'power', 'owner(off)']), canvasLenses.join(' '));
  const ownerTitle = await tab.locator('[data-testid="lens-owner"]').getAttribute('title');
  check('a greyed lens says why on hover', (ownerTitle ?? '').includes('Inventory and the Sheet'), ownerTitle);
  await tab.locator('[data-testid="lens-power"]').hover();
  await tab.waitForTimeout(900);
  await shot(tab, 'canvas-lenses-light');

  // ---- 6. the canvas panel's five tabs ----------------------------------------------
  const tabWords = async (scope) => (await tab.locator(`${scope} [role="tab"]`).allInnerTexts()).map((t) => t.replace(/\s+\d+$/, '').trim().toLowerCase());
  await tab.click('[data-testid="view-inventory"]');
  await tab.waitForSelector('[data-testid="inv-toolrow"]', { timeout: 15000 });
  await tab.waitForTimeout(1200);
  const invLenses = await lensOrder();
  check('Inventory shows the same five lenses, Links greyed', JSON.stringify(invLenses) === JSON.stringify(['cables', 'links(off)', 'routing', 'power', 'owner']), invLenses.join(' '));
  const lensBeforeFind = await tab.evaluate(() => {
    const row = document.querySelector('[data-testid="inv-toolrow"]');
    const lenses = row?.querySelector('.shell-bar__lenses');
    const find = row?.querySelector('.inv-find');
    return lenses != null && find != null && lenses.getBoundingClientRect().left < find.getBoundingClientRect().left;
  });
  check("Inventory's lens group sits at the left of its tool row, before Find", lensBeforeFind);
  // A device's page: the first device row.
  await tab.locator('.inv-table__row').first().locator('[role=gridcell]').nth(1).click();
  await tab.waitForSelector('.inv-page--panel', { timeout: 10000 });
  await tab.waitForTimeout(600);
  const pageTabs = await tabWords('.inv-page');
  check("Inventory's device page has Details · Ports · Logins · Notes · History", JSON.stringify(pageTabs) === JSON.stringify(['details', 'ports', 'logins', 'notes', 'history']), pageTabs.join(' '));
  check('the page opens on Details, with no "Plugged into" above the device', !(await tab.locator('.inv-page .inv-plug').first().isVisible().catch(() => false)));
  await shot(tab, 'inventory-page-details-light');
  await tab.locator('.inv-page [role="tab"]', { hasText: 'Ports' }).click();
  await tab.waitForTimeout(400);
  check('"Plugged into" is on the Ports tab', await tab.locator('.inv-page .inv-plug').first().isVisible());
  await shot(tab, 'inventory-page-ports-light');
  await tab.locator('.inv-page [role="tab"]', { hasText: 'History' }).click();
  await tab.waitForTimeout(300);
  check('the History tab lists changes', (await tab.locator('.inv-page [data-testid="history-list"]').count()) === 1);
  await tab.locator('.inv-page [role="tab"]', { hasText: 'Details' }).click();
  // The same device on the canvas.
  await tab.getByRole('button', { name: 'Show on canvas' }).click();
  await tab.waitForSelector('.react-flow__pane', { timeout: 15000 });
  await tab.waitForSelector('.dev-panel__head', { timeout: 15000 }).catch(() => {});
  await tab.waitForTimeout(1200);
  const panelTabs = await tabWords('.drawing-editor__panel--device .drawing-tabs');
  check('the canvas panel has the same five tabs', JSON.stringify(panelTabs) === JSON.stringify(['details', 'ports', 'logins', 'notes', 'history']), panelTabs.join(' '));
  const tabsFit = await tab.evaluate(() => {
    const row = document.querySelector('.drawing-editor__panel--device .drawing-tabs');
    if (row == null) return 'no tabs';
    const tabs = [...row.querySelectorAll('[role="tab"]')];
    const right = row.getBoundingClientRect().right;
    const tall = tabs.some((t) => t.getBoundingClientRect().height > 40);
    const out = tabs.some((t) => t.getBoundingClientRect().right > right + 0.5);
    return tall ? 'a tab wraps' : out ? 'a tab is cut off' : 'ok';
  });
  check('the five tabs fit on one line in the panel at its default width', tabsFit === 'ok', tabsFit);
  await shot(tab, 'canvas-panel-light');

  // ---- 6b. polish rows handed over from the shared-rules thread -----------------------
  const sub = (await tab.locator('.dev-panel__sub').first().innerText().catch(() => '')).trim();
  check('the vendor is written as a name, not a catalogue id', sub === '' || !/^[a-z]/.test(sub), sub);
  check('"Stored as typed" no longer heads the device', (await tab.locator('.dev-panel__head', { hasText: 'Stored as typed' }).count()) === 0);
  await tab.locator('.drawing-editor__panel--device [role="tab"]', { hasText: 'Notes' }).click();
  await tab.waitForTimeout(400);
  const notesPanel = tab.locator('.drawing-editor__panel--device .drawing-tabs__panel:not([hidden])');
  check('Notes says "Add note" and "Add, with credentials removed"', (await notesPanel.getByRole('button', { name: 'Add note', exact: true }).count()) === 1 && (await notesPanel.getByRole('button', { name: 'Add, with credentials removed' }).count()) === 1);
  const tagsCase = await notesPanel.locator('.drawing-editor__field--tags > .drawing-editor__field-label').evaluate((e) => getComputedStyle(e).textTransform).catch(() => 'none');
  check('the Tags label is small capitals like the other headings', tagsCase === 'uppercase', tagsCase);
  await shot(tab, 'canvas-panel-notes-light');
  await tab.click('[data-testid="view-diagram"]');
  await tab.waitForTimeout(2500);
  const lit = await tab.locator('[data-testid="lens-cables"]').getAttribute('aria-pressed');
  if (lit !== 'true') await tab.locator('[data-testid="lens-cables"]').click();
  await tab.waitForTimeout(800);
  const sheathed = await tab.locator('.drawing-cable path[data-sheath]').count();
  check('under the Cables lens the Diagram draws cables in their sheath colour', sheathed > 0, `${sheathed} sheathed`);
  await shot(tab, 'diagram-cables-sheath-light');
  await tab.locator('[data-testid="lens-routing"]').click();
  await tab.waitForTimeout(800);
  check('under another lens they go back to ink', (await tab.locator('.drawing-cable path[data-sheath]').count()) === 0);
  await tab.locator('[data-testid="lens-cables"]').click();
  await tab.click('[data-testid="view-canvas"]');
  await tab.waitForTimeout(1500);

  // ---- 7. the Sheet ----------------------------------------------------------------
  await tab.click('[data-testid="view-sheet"]');
  await tab.waitForSelector('.inventory-place--sheet', { timeout: 15000 });
  await tab.waitForTimeout(800);
  const sheetLenses = await lensOrder();
  check('the Sheet shows the same five lenses, Links greyed', JSON.stringify(sheetLenses) === JSON.stringify(['cables', 'links(off)', 'routing', 'power', 'owner']), sheetLenses.join(' '));
  await shot(tab, 'sheet-lenses-light');

  // ---- 8. dark --------------------------------------------------------------------
  await tab.emulateMedia({ colorScheme: 'dark' });
  await tab.click('[data-testid="view-work"]');
  await tab.waitForSelector('[data-testid="design-work"]', { timeout: 15000 });
  await tab.waitForTimeout(800);
  await shot(tab, 'work-in-design-dark');
  await tab.click('[data-testid="view-inventory"]');
  await tab.waitForSelector('[data-testid="inv-toolrow"]', { timeout: 15000 });
  await tab.waitForTimeout(800);
  // The address still holds the device's page from step 6; open one only if it is not.
  if ((await tab.locator('.inv-page--panel').count()) === 0) await tab.locator('.inv-table__row').first().locator('[role=gridcell]').nth(1).click();
  await tab.waitForSelector('.inv-page--panel', { timeout: 10000 });
  await tab.waitForTimeout(600);
  await shot(tab, 'inventory-page-details-dark');
  await tab.click('[data-testid="view-canvas"]');
  await tab.waitForSelector('.react-flow__pane', { timeout: 15000 });
  await tab.waitForTimeout(1500);
  await shot(tab, 'canvas-panel-dark');
  await tab.emulateMedia({ colorScheme: 'light' });

  // ---- 9. Home: Work, then Steward leaves no view marked ----------------------------
  await tab.locator('.shell-bar__brand, [data-testid="shell-home"]').first().click().catch(() => {});
  await tab.waitForSelector('.home', { timeout: 15000 });
  await tab.getByRole('tab', { name: 'Work' }).click();
  await tab.waitForTimeout(800);
  check("Home's Work tab is still there and the bar marks Work", (await tab.locator('[data-testid="view-work"][aria-current="page"]').count()) === 1);
  await tab.getByRole('tab', { name: 'Steward' }).click();
  await tab.waitForTimeout(800);
  check('Home after a design keeps the same five', JSON.stringify(await barWords()) === JSON.stringify(['diagram', 'canvas', 'inventory', 'sheet', 'work']), (await barWords()).join(' '));
  check('on Steward no view is marked', (await tab.locator('.shell-bar__tabs--views [aria-current="page"]').count()) === 0);
  check('and no underline is left under Work', (await tab.locator('.shell-bar__tabs-mark').count()) === 0);
  await shot(tab, 'home-steward-no-mark-light');

  // ---- 10. the phone: the lenses fold into one picker ----------------------------------
  await tab.setViewportSize({ width: 390, height: 844 });
  await tab.getByRole('tab', { name: 'Designs' }).click();
  await tab.waitForTimeout(600);
  await tab.getByRole('button', { name: 'Open sample' }).click();
  await tab.waitForSelector('[data-testid="inv-toolrow"]', { timeout: 30000 });
  await tab.waitForTimeout(1500);
  check('on a phone the lenses are one picker', (await tab.locator('[data-testid="lens-picker"]').count()) === 1 && (await tab.locator('.inv-toolrow .shell-bar__lenses').count()) === 0);
  await tab.click('[data-testid="lens-picker"]');
  await tab.waitForTimeout(500);
  const rows = await tab.locator('.shell-popover [data-testid^="lens-"]').evaluateAll((els) => els.map((e) => e.getAttribute('data-testid').slice(5) + (e.getAttribute('aria-disabled') === 'true' ? '(off)' : '')));
  check('the picker lists the five, Links greyed', JSON.stringify(rows) === JSON.stringify(['cables', 'links(off)', 'routing', 'power', 'owner']), rows.join(' '));
  await shot(tab, 'phone-lens-picker-light');
  await tab.emulateMedia({ colorScheme: 'dark' });
  await tab.waitForTimeout(300);
  await shot(tab, 'phone-lens-picker-dark');
  await tab.keyboard.press('Escape');

  check('no signed request was refused with a 401', refused.length === 0, refused.slice(0, 5).join(', '));
  check('no uncaught exception', errors.length === 0, errors.join(' | '));

  await browser.close();
  console.log('\nscreenshots:');
  for (const path of shots) console.log(`  ${path}`);
}

try {
  await main();
} catch (error) {
  failures += 1;
  console.error(error);
} finally {
  stopServer();
  psql(`DROP DATABASE IF EXISTS ${DB_NAME} WITH (FORCE);`, { allowFailure: true });
}
console.log(failures === 0 ? '\nOK: every check passed' : `\n${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
