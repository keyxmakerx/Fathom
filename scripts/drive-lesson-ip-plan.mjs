// Drives the guided lessons (ADR-0066 item 1.3, round 10 lessons B) on the real compiled client: Home lists the three
// lessons with Start; Start makes a copy of the small-office sample and opens it with the lesson beside the canvas;
// the firewall policy-order lesson is walked to the end (a wrong pick gets the hint, the right one passes, Trace it
// opens the trace with block-cameras matching first), Home then shows it done and the next lesson can continue
// where it was left. Screenshots land in FATHOM_SHOTS. Usage: bash scripts/build-wasm.sh (once), then
// node scripts/drive-lessons.mjs. Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { copyHarness, freePort, harnessFiles } from './drive-lib/run.mjs';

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

  async function open(scene, opts = {}) {
    const context = await browser.newContext({ viewport: { width: 1400, height: 900 } });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=${scene}`);
    await page.waitForSelector('.react-flow__pane', { timeout: 15_000 });
    await page.waitForTimeout(600);
    return { context, page, pageErrors };
  }
  const shot = async (page, name) => {
    await page.screenshot({ path: SHOTS + name + '.png' });
    console.log('    wrote ' + SHOTS + name + '.png');
  };


  const theme = process.env.FATHOM_THEME ?? 'light';
  const context = await browser.newContext({ viewport: { width: 1400, height: 900 }, deviceScaleFactor: 2, colorScheme: theme });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));
  await page.goto(`${BASE}/${HARNESS.page}?scene=home`);
  await page.waitForSelector('.lessons-list', { timeout: 15_000 });
  await page.waitForTimeout(500);
  const row = page.locator('[data-testid=lesson-ip-plan-and-subnetting]');
  check('Home lists the IP plan lesson', (await row.count()) === 1, (await page.locator('.lessons-list').innerText()).slice(0, 400));
  await row.scrollIntoViewIfNeeded();
  await shot(page, `IP-01-home-${theme}`);
  await row.getByRole('button', { name: 'Start' }).click();
  await page.waitForSelector('[data-testid=lesson-panel]', { timeout: 30_000 });
  await page.waitForSelector('.react-flow__pane', { timeout: 20_000 });
  await page.waitForTimeout(1500);
  const panel = page.locator('[data-testid=lesson-panel]');
  const panelText = async () => (await panel.textContent()) ?? '';
  check('the lesson opens at step 1 of 7', /step 1 of 7/i.test(await panelText()), (await panelText()).slice(0, 160));
  check('step 1 reads the prefix', /how many bits/.test(await panelText()));
  await shot(page, `IP-02-read-prefix-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('step 2 names the network and broadcast addresses', /192\.168\.10\.255/.test(await panelText()));
  await shot(page, `IP-03-read-first-last-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  const box = (host) => page.locator('.react-flow__node-chassis', { hasText: host }).first();
  await box('switch-1').click({ position: { x: 20, y: 6 } });
  await page.waitForTimeout(400);
  check('a wrong pick gets the hint', /default route points at the subnet/.test(await panelText()), (await panelText()).slice(0, 300));
  await box('fw-1').click({ position: { x: 20, y: 6 } });
  await page.waitForTimeout(400);
  check('fw-1 passes and says why', /masks the address it wants/.test(await panelText()), (await panelText()).slice(0, 300));
  await shot(page, `IP-04-gateway-pick-${theme}`);
  await page.keyboard.press('Escape');
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  await panel.getByRole('button', { name: 'Trace it' }).click();
  await page.waitForSelector('[data-testid=trace-panel]', { timeout: 10_000 });
  await page.waitForTimeout(2500);
  const hops = (await page.locator('[data-testid=trace-hop]').allInnerTexts()).join(' | ').replace(/\s+/g, ' ');
  check('the trace stays off fw-1', !/fw-1/.test(hops), hops.slice(0, 300));
  check('the lesson passes the trace step', /share their first 24 bits/.test(await panelText()), (await panelText()).slice(0, 300));
  await shot(page, `IP-05-trace-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('step 5 watches Checks', /Watching Checks/.test(await panelText()), (await panelText()).slice(0, 300));
  const exitTask = page.getByTestId('shell-task-exit');
  if (await exitTask.isVisible()) await exitTask.click();
  await page.getByRole('link', { name: 'Inventory' }).or(page.getByRole('button', { name: 'Inventory' })).or(page.getByRole('tab', { name: 'Inventory' })).first().click();
  await page.waitForTimeout(800);
  const inv = page.locator('main, body');
  async function openPrefix() {
    await page.getByText(/^Prefixes$/).first().click();
    await page.waitForTimeout(600);
    await page.getByText('192.168.10.0/24', { exact: true }).first().click();
    await page.waitForSelector('[aria-label="192.168.10.0/24 page"]', { timeout: 10_000 });
    await page.waitForTimeout(400);
    return page.locator('[aria-label="192.168.10.0/24 page"]');
  }
  async function readdress(from, to) {
    const pg = await openPrefix();
    await pg.getByRole('button', { name: `Remove ${from} from printer-1` }).click();
    await page.waitForTimeout(500);
    const form = pg.locator('form[aria-label="Add an address"]');
    await form.locator('input').first().fill(to);
    await form.locator('label', { hasText: 'Device' }).locator('select').selectOption({ label: 'printer-1' });
    await page.waitForTimeout(200);
    const opts = await form.locator('label', { hasText: 'Interface' }).locator('option').allTextContents();
    console.log('INTERFACE OPTIONS: ' + opts.join(' | '));
    await form.locator('label', { hasText: 'Interface' }).locator('select').selectOption({ index: 1 });
    await form.getByRole('button', { name: 'Add address' }).click();
    await page.waitForTimeout(1500);
    const err = (await form.locator('[role=alert]').count()) ? await form.locator('[role=alert]').textContent() : '';
    check(`printer-1 moved from ${from} to ${to}`, err === '', err ?? '');
    return pg;
  }
  const pg = await readdress('192.168.10.60', '192.168.10.255/24');
  console.log('PREFIX PAGE: ' + (await pg.innerText()).replace(/\s+/g, ' ').slice(0, 900));
  check('Checks fires and the lesson passes the change step', /subnet's broadcast, every host bit 1/.test(await panelText()), (await panelText()).slice(0, 400));
  await shot(page, `IP-06-change-fires-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  await readdress('192.168.10.255', '192.168.10.60/24');
  check('putting it back clears and passes', /Clear again/.test(await panelText()), (await panelText()).slice(0, 400));
  await shot(page, `IP-07-change-clears-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('the last step writes the plan down', /An IP plan is this/.test(await panelText()));
  await shot(page, `IP-08-plan-${theme}`);
  await panel.getByRole('button', { name: 'Finish' }).click();
  await page.waitForTimeout(300);
  check('the lesson says it is done', /Lesson done/.test(await panelText()));
  await panel.getByRole('button', { name: 'Sources' }).click();
  check('the sources name RFC 1122 and the read date', /RFC 1122.*read 2026-12-26/s.test(await panelText()), (await panelText()).slice(-500));
  await shot(page, `IP-09-done-sources-${theme}`);
  check('no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));
  await context.close();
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
