// Walks the "Maintenance window" lesson (corpus/lessons/maintenance-window.json) on the real client: Start opens a
// copy of the maintenance-lab sample (ADR-0117), choosing a version in switch-1's Firmware section makes
// fw.device.behind-chosen-version fire, Plan a firmware upgrade offers the written steps, and typing the new running
// version clears it. Screenshots land in
// FATHOM_SHOTS; FATHOM_THEME=dark takes them dark. Usage: bash scripts/build-wasm.sh (once), then
// node scripts/drive-lesson-maintenance.mjs. Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT.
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
  const row = page.locator('[data-testid=lesson-maintenance-window]');
  check('Home lists the maintenance window lesson', (await row.count()) === 1, await row.innerText().catch(() => ''));
  await row.scrollIntoViewIfNeeded();
  await shot(page, `MW-01-home-${theme}`);
  await row.getByRole('button', { name: 'Start' }).click();
  await page.waitForSelector('[data-testid=lesson-panel]', { timeout: 30_000 });
  await page.waitForSelector('.react-flow__pane', { timeout: 20_000 });
  await page.waitForTimeout(2000);
  const panel = page.locator('[data-testid=lesson-panel]');
  const panelText = async () => (await panel.textContent()) ?? '';
  check('the lesson opens at step 1 of 6', /step 1 of 6/i.test(await panelText()), (await panelText()).slice(0, 160));
  await shot(page, `MW-02-read-window-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  const box = (host) => page.locator('.react-flow__node-chassis', { hasText: host }).first();
  await box('web-1').click({ position: { x: 20, y: 6 } });
  await page.waitForTimeout(400);
  check('a wrong pick gets the hint', /top of the rack/.test(await panelText()), (await panelText()).slice(0, 300));
  await box('switch-1').click({ position: { x: 20, y: 6 } });
  await page.waitForTimeout(600);
  check('switch-1 passes', /runs 22\.4R3-S2/.test(await panelText()), (await panelText()).slice(0, 300));
  // Details › Firmware, as the after-text says. Checks takes the side panel when a Check fires, so this opens it again.
  const fwFold = page.locator('summary.drawing-editor__fold-head', { hasText: /^\s*Firmware/i }).first();
  async function openFirmware() {
    if ((await page.getByTestId('dock-details').count()) === 0) {
      await box('switch-1').click({ position: { x: 20, y: 6 } });
      await page.waitForTimeout(500);
    }
    const details = page.getByTestId('dock-details');
    if ((await details.getAttribute('aria-label').catch(() => '')) === 'Open the details' || !(await page.getByTestId('firmware-section').isVisible().catch(() => false))) {
      if (!(await fwFold.isVisible().catch(() => false))) await details.click();
    }
    await page.waitForTimeout(400);
    if (!(await page.getByTestId('firmware-section').isVisible().catch(() => false))) await fwFold.click();
    await page.waitForTimeout(400);
  }
  await openFirmware();
  const fw = page.getByTestId('firmware-section');
  check('the Firmware section shows 22.4R3-S2 running and none chosen', /22\.4R3-S2/.test(await fw.innerText()) && /none chosen yet/i.test(await fw.innerText()), (await fw.innerText()).slice(0, 300));
  await shot(page, `MW-03-pick-switch-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  async function typeVersion(label, value) {
    await fw.getByRole('button', { name: `Edit ${label}` }).click();
    await fw.getByLabel(label, { exact: true }).fill(value);
    await fw.getByRole('button', { name: 'Save' }).click();
    await page.waitForTimeout(1500);
  }
  await typeVersion('Version chosen for this device', '23.4R2-S3');
  await page.waitForFunction(() => /older firmware than its chosen version/.test(document.querySelector('[data-testid=lesson-panel]')?.textContent ?? ''), null, { timeout: 15_000 }).catch(() => undefined);
  check('choosing a version makes the Check fire and the step pass', /Checks now says switch-1 runs older firmware/.test(await panelText()), (await panelText()).slice(0, 400));
  await shot(page, `MW-04-chosen-fires-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('step 4 explains the plan', /Plan a firmware upgrade/.test(await panelText()));
  await openFirmware();
  await fw.getByRole('button', { name: 'Plan a firmware upgrade' }).click();
  await page.waitForTimeout(1500);
  const body = (await page.locator('body').innerText()).replace(/\s+/g, ' ');
  check('the plan offered is the upgrade to 23.4R2-S3 with its written steps', /23\.4R2-S3/.test(body) && /Back up the running config/i.test(body) && /Record 23\.4R2-S3 as running/i.test(body), body.slice(0, 600));
  await shot(page, `MW-05-plan-${theme}`);
  await page.keyboard.press('Escape');
  await page.waitForTimeout(400);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('step 5 reads the night', /When the window opens/.test(await panelText()));
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  await openFirmware();
  await typeVersion('Running version', '23.4R2-S3');
  await page.waitForFunction(() => /cleared the flag/.test(document.querySelector('[data-testid=lesson-panel]')?.textContent ?? ''), null, { timeout: 15_000 }).catch(() => undefined);
  check('recording the running version clears the Check and passes', /Checks has cleared the flag/.test(await panelText()), (await panelText()).slice(0, 400));
  await shot(page, `MW-06-running-clears-${theme}`);
  await panel.getByRole('button', { name: 'Finish' }).click();
  await page.waitForTimeout(300);
  check('the lesson says it is done', /Lesson done/.test(await panelText()));
  await panel.getByRole('button', { name: 'Sources' }).click();
  check('the sources name Juniper and Fathom pages with read dates', /Installing Software on EX Series Switches.*read 2026-12-26/s.test(await panelText()), (await panelText()).slice(-600));
  await shot(page, `MW-07-done-sources-${theme}`);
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
