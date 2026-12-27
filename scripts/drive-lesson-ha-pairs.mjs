// Walks the "HA pairs" lesson (corpus/lessons/ha-pairs.json) on the real client: Start opens a copy of the
// ha-pair-lab sample, whose two BIG-IP configs make one pair; the rack holds bigip-a, a wrong pick gets the hint,
// Inventory's Not placed view lists bigip-b, and the trace from the pair says "from this pair". Screenshots land in
// FATHOM_SHOTS; FATHOM_THEME=dark takes them dark. Usage: bash scripts/build-wasm.sh (once), then
// node scripts/drive-lesson-ha-pairs.mjs. Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT.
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
  const row = page.locator('[data-testid=lesson-ha-pairs]');
  check('Home lists the HA pairs lesson on its own sample', (await row.count()) === 1 && /Sample HA pair|HA pair/i.test(await row.innerText()), await row.innerText().catch(() => ''));
  await row.scrollIntoViewIfNeeded();
  await shot(page, `HA-01-home-${theme}`);
  await row.getByRole('button', { name: 'Start' }).click();
  await page.waitForSelector('[data-testid=lesson-panel]', { timeout: 30_000 });
  await page.waitForSelector('.react-flow__pane', { timeout: 20_000 });
  await page.waitForTimeout(2000);
  const panel = page.locator('[data-testid=lesson-panel]');
  const panelText = async () => (await panel.textContent()) ?? '';
  check('the lesson opens at step 1 of 6', /step 1 of 6/i.test(await panelText()), (await panelText()).slice(0, 160));
  check('the rack holds bigip-a and not bigip-b', /bigip-a\.example\.net/.test(await page.locator('.react-flow').innerText()) && !/bigip-b/.test(await page.locator('.react-flow').innerText()));
  await shot(page, `HA-02-read-pair-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('step 2 names the floating address', /10\.20\.0\.10/.test(await panelText()));
  await shot(page, `HA-03-read-failover-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  const box = (host) => page.locator('.react-flow__node-chassis', { hasText: host }).first();
  await box('switch-1').click({ position: { x: 20, y: 6 } });
  await page.waitForTimeout(400);
  check('a wrong pick gets the hint', /at U8 under switch-1/.test(await panelText()), (await panelText()).slice(0, 300));
  await box('bigip-a').click({ position: { x: 20, y: 6 } });
  await page.waitForTimeout(400);
  check('the racked unit passes and says why', /joined it as the second unit/.test(await panelText()), (await panelText()).slice(0, 300));
  await shot(page, `HA-04-pick-pair-${theme}`);
  await page.keyboard.press('Escape');
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('step 4 sends the learner to Not placed', /Not placed view/.test(await panelText()));
  const exitTask = page.getByTestId('shell-task-exit');
  if (await exitTask.isVisible()) await exitTask.click();
  await page.getByRole('link', { name: 'Inventory' }).or(page.getByRole('button', { name: 'Inventory' })).or(page.getByRole('tab', { name: 'Inventory' })).first().click();
  await page.waitForTimeout(800);
  await page.locator('.inventory-place__view', { hasText: 'Not placed' }).first().click();
  await page.waitForTimeout(800);
  const listed = (await page.locator('main').innerText().catch(() => page.locator('body').innerText())).replace(/\s+/g, ' ');
  console.log('NOT PLACED: ' + listed.slice(0, 700));
  check('Inventory › Devices › Not placed lists bigip-b and not bigip-a', /bigip-b\.example\.net/.test(listed) && !/bigip-a\.example\.net/.test(listed.replace(/.*Not placed/i, '')), listed.slice(0, 500));
  check('the lesson stays beside Inventory', (await panel.count()) === 1 && /Not placed yet/.test(await panelText()));
  await shot(page, `HA-05-not-placed-${theme}`);
  await page.getByRole('link', { name: 'Diagram' }).or(page.getByRole('button', { name: 'Diagram' })).or(page.getByRole('tab', { name: 'Diagram' })).first().click();
  await page.waitForSelector('.react-flow__pane', { timeout: 20_000 });
  await page.waitForTimeout(1200);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  await panel.getByRole('button', { name: 'Trace it' }).click();
  await page.waitForSelector('[data-testid=trace-panel]', { timeout: 10_000 });
  await page.waitForTimeout(2500);
  const hops = (await page.locator('[data-testid=trace-hop]').allInnerTexts()).join(' | ').replace(/\s+/g, ' ');
  console.log('HOPS: ' + hops.slice(0, 600));
  check('the trace starts at lb-pair1, tagged HA pair, from this pair', /lb-pair1/.test(hops) && /HA pair/i.test(hops) && /from this pair/.test(hops), hops.slice(0, 400));
  check('the lesson passes the trace step', /says from this pair rather than naming a unit/.test(await panelText()), (await panelText()).slice(0, 300));
  await shot(page, `HA-06-trace-${theme}`);
  await panel.getByRole('button', { name: 'Next' }).click();
  await page.waitForTimeout(300);
  check('the last step reads VRRP', /VRRP/.test(await panelText()));
  await shot(page, `HA-07-vrrp-${theme}`);
  await panel.getByRole('button', { name: 'Finish' }).click();
  await page.waitForTimeout(300);
  check('the lesson says it is done', /Lesson done/.test(await panelText()));
  await panel.getByRole('button', { name: 'Sources' }).click();
  check('the sources name RFC 9568 and the F5 manual with read dates', /RFC 9568.*read 2026-12-26/s.test(await panelText()) && /Device Service Clustering/.test(await panelText()), (await panelText()).slice(-600));
  await shot(page, `HA-08-done-sources-${theme}`);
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
