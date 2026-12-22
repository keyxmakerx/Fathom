// Drives the firmware window line on a plan (migration 0307) (ADR-0061 round 7) on the real App over the `canvas` scene: Plan a change,
// steps, Do, Went differently, Record, Show changes, list view and print, phone width, dark mode, keyboard,
// the gate, no amber. Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-plans.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { copyHarness, freePort, harnessFiles } from './drive-lib/run.mjs';
import { openTheTrail } from './drive-lib/trail.mjs';

const pw = await import(
  process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js'
);
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT
  || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM
  || '/opt/pw-browsers/chromium';
const CLIENT = ROOT + '/client';
const DRIVE_LIB = ROOT + '/scripts/drive-lib';
const PORT = await freePort();
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots')}/`;
mkdirSync(SHOTS, { recursive: true });

const HARNESS = harnessFiles(CLIENT);
const PREVIEW_HTML = HARNESS.html;
const PREVIEW_TSX = HARNESS.tsx;
const PREVIEW_SEED = HARNESS.seed;
const PREVIEW_CATALOGUE = HARNESS.catalogue;

// Step 0: the wasm artefact.
const WASM_ARTIFACT = CLIENT + '/public/engine/fathom_wasm.wasm';
if (!existsSync(WASM_ARTIFACT)) {
  console.log('==> building the wasm artefact (missing): bash scripts/build-wasm.sh');
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
check('the wasm artefact exists', existsSync(WASM_ARTIFACT), WASM_ARTIFACT);

// Step 1: copy the shared throwaway harness into `client/`. Refuses to run
// if any of these already exists, so it never overwrites another run's files.
for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
  if (existsSync(f)) {
    console.error(`refusing to run: ${f} already exists (left from an earlier run?); remove it first`);
    process.exit(2);
  }
}
writeFileSync(
  PREVIEW_HTML,
  `<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Fathom — proof preview (throwaway, not shipped)</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="${HARNESS.script}"></script>
  </body>
</html>
`,
);
mkdirSync(CLIENT + '/public', { recursive: true });
copyHarness(DRIVE_LIB + '/harness.tsx', PREVIEW_TSX, HARNESS);
copyFileSync(DRIVE_LIB + '/seed.ts', PREVIEW_SEED);
copyFileSync(DRIVE_LIB + '/catalogue.json', PREVIEW_CATALOGUE);
check('drive.html written', existsSync(PREVIEW_HTML));
check('drive.tsx copied from drive-lib/harness.tsx', existsSync(PREVIEW_TSX));
check('drive-seed.ts copied from drive-lib/seed.ts', existsSync(PREVIEW_SEED));
check('drive-catalogue.json copied from drive-lib/catalogue.json', existsSync(PREVIEW_CATALOGUE));

let viteProc = null;
let browser = null;

try {
  console.log(`==> starting the client dev server on port ${PORT}`);
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], {
    cwd: CLIENT,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });

  const up = await waitForServer(`${BASE}/${HARNESS.page}`, 30_000);
  check('client dev server answers /drive.html', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  // -------------------------------------------------------------------------
  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const shot = async (page, name) => {
    await page.screenshot({ path: SHOTS + 'plans-' + name + '.png' });
    console.log('    wrote ' + SHOTS + 'plans-' + name + '.png');
  };
  async function open({ w = 1400, h = 900, dark = false } = {}) {
    const context = await browser.newContext({ viewport: { width: w, height: h }, colorScheme: dark ? 'dark' : 'light', deviceScaleFactor: 2 });
    // A real paste (Ctrl+V of what the page's own clipboard holds) needs these.
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=canvas`);
    await page.waitForSelector('.react-flow__pane', { timeout: 15_000 });
    await page.waitForTimeout(1200);
    return { context, page, pageErrors };
  }
  const T = (page, id) => page.locator(`[data-testid=${id}]`);
  const settle = (page, ms = 700) => page.waitForTimeout(ms);
  const optionTexts = (sel) => sel.locator('option').allInnerTexts();

  async function stubWindows(page) {
    const state = { open: new Map(), calls: [] };
    const NOW = Math.floor(Date.now() / 1000);
    await page.route(/\/organisations\/[^/]+\/firmware\/windows(\/.*)?$/, async (route) => {
      const req = route.request();
      const path = new URL(req.url()).pathname;
      const reply = (obj) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(obj) });
      state.calls.push(req.method() + ' ' + path);
      if (req.method() === 'POST' && path.endsWith('/close')) {
        const sent = JSON.parse(req.postData() ?? '{}');
        const had = state.open.delete(sent.plan);
        return reply({ closed: had, urls_voided: had ? 1 : 0 });
      }
      if (req.method() === 'POST') {
        const sent = JSON.parse(req.postData() ?? '{}');
        state.open.set(sent.plan, NOW + 3 * 3600);
        return reply({ window: '01WINDOW0000000000000000AA', plan: sent.plan, expires_at_unix: NOW + 3 * 3600, opened_seq: 5 });
      }
      return reply({ windows: [...state.open].map(([plan, t]) => ({ window: '01WINDOW0000000000000000AA', plan, expires_at_unix: t })) });
    });
    return state;
  }

  for (const dark of [false, true]) {
    const tag = dark ? 'dark' : 'light';
    const { context, page, pageErrors } = await open({ dark });
    const state = await stubWindows(page);
    await page.locator('.react-flow__node-chassis', { hasText: 'fw-01' }).click({ button: 'right' });
    await page.locator('.drawing-context-menu__item', { hasText: 'Plan a change' }).click();
    await page.waitForSelector('[data-testid=plans-panel]', { timeout: 10_000 });
    await settle(page);
    const f = T(page, 'plans-add-step');
    await f.locator('[data-testid=plans-kinds] [data-kind=move]').click();
    await f.getByLabel('To rack', { exact: true }).selectOption({ index: 1 });
    await f.getByLabel('Rack unit', { exact: true }).fill('11');
    await f.getByRole('button', { name: 'Add step' }).click();
    await settle(page);
    check(`[${tag}] no window line while the plan is only planned`, (await T(page, 'plans-firmware-window').count()) === 0);
    await page.getByRole('button', { name: 'Start the maintenance' }).click();
    await settle(page, 1500);
    check(`[${tag}] Start opened the window (a POST to the windows route)`, state.calls.some((c) => c.startsWith('POST') && !c.endsWith('/close')), state.calls.join(' | '));
    const line = T(page, 'plans-firmware-window');
    check(`[${tag}] the plan says the firmware window is open`, (await line.getAttribute('data-open')) === 'yes' && /Firmware window open, closes (\w{3} )?\d/.test(await line.innerText()), await line.innerText());
    await shot(page, `window-open-${tag}`);
    await line.getByRole('button', { name: 'Close it now' }).click();
    await settle(page);
    check(`[${tag}] Close it now closes it`, (await line.getAttribute('data-open')) === 'no' && state.open.size === 0, await line.innerText());
    await shot(page, `window-closed-${tag}`);
    await line.getByRole('button', { name: 'Open for 24 hours' }).click();
    await settle(page);
    check(`[${tag}] and it can be opened again`, (await line.getAttribute('data-open')) === 'yes');
    check(`[${tag}] no uncaught page errors`, pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }

  await browser.close();
  browser = null;
} finally {
  // Cleanup, even on failure — nothing the harness needs may stay in `client/`.
  if (browser) await browser.close().catch(() => {});
  if (viteProc) {
    viteProc.kill();
    try { execFileSync('fuser', ['-k', `${PORT}/tcp`]); } catch { /* nothing was listening */ }
  }
  for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
    if (existsSync(f)) rmSync(f);
  }
  check('drive.html removed', !existsSync(PREVIEW_HTML));
  check('drive.tsx removed', !existsSync(PREVIEW_TSX));
  check('drive-seed.ts removed', !existsSync(PREVIEW_SEED));
  check('drive-catalogue.json removed', !existsSync(PREVIEW_CATALOGUE));
}

console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);

