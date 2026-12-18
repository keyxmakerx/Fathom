// Drives the History panel (round 11) through the real `App` with the mocked backend of
// `scripts/drive-lib/harness.tsx` (scene `history`: four versions): open the panel, pick a past
// save (read-only, dashed outline, banner), Back to now, Restore. Screenshots land in FATHOM_SHOTS.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-history.mjs.
// Environment: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { barAction } from './drive-lib/bar.mjs';
import { check, fails, lieOver, waitForServer } from './drive-lib/kit.mjs';
import { openTheTrail } from './drive-lib/trail.mjs';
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

// ---------------------------------------------------------------------------
const WASM_ARTIFACT = CLIENT + '/public/engine/fathom_wasm.wasm';
if (!existsSync(WASM_ARTIFACT)) {
  console.log('==> building the wasm artefact (missing): bash scripts/build-wasm.sh');
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
check('the wasm artefact exists', existsSync(WASM_ARTIFACT), WASM_ARTIFACT);

// Never overwrite a file someone already has there.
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
    <title>Fathom — History proof preview (throwaway, not shipped)</title>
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

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));
  await page.goto(`${BASE}/${HARNESS.page}?scene=history`);
  await page.waitForSelector('[data-testid="dock-history"]', { timeout: 20_000 });
  await page.waitForTimeout(1500);

  await barAction(page, 'history');
  await page.waitForSelector('.history__row', { timeout: 10_000 });
  const summariesDone = () => document.querySelectorAll('.history__what').length > 0 && ![...document.querySelectorAll('.history__what')].some((e) => e.textContent === '…');
  await page.waitForFunction(summariesDone, null, { timeout: 15_000 });
  check('the check reads in words', (await page.locator('[data-testid="history-verify"]').innerText()) .includes('Checked: every save is intact'));
  const whats = await page.locator('.history__what').allTextContents();
  console.log('    summaries: ' + JSON.stringify(whats));
  check('newest first, readable summaries', whats.length === 4 && whats[0].includes('renamed core-01') && whats[3].includes('added core-01'), whats.join(' | '));
  await page.screenshot({ path: SHOTS + 'history-1-panel.png' });

  // Pick the save that added the second device (version 2).
  await page.locator('.history__row').nth(2).click();
  await page.waitForSelector('[data-testid="history-banner"]', { timeout: 10_000 });
  await page.waitForTimeout(800);
  check('a past save shows the banner', (await page.locator('[data-testid="history-banner"]').innerText()).startsWith('Showing the design just after'));
  // The banner is what says a save is on show. The canvas tools lay over half of it: it shares their line where
  // both fit, and takes the line under them in a narrower window.
  for (const width of [1440, 1100]) {
    await page.setViewportSize({ width, height: 900 });
    await page.waitForTimeout(400);
    const clear = await lieOver(page, '[data-testid="history-banner"]', '.shell-canvas-bar__group');
    check(`the banner is clear of the canvas tools in a window ${width} wide`, clear != null && !clear.over, clear?.said ?? 'the banner or the tools are not on the page');
    const inDrawing = await page.evaluate(() => {
      const b = document.querySelector('[data-testid="history-banner"]')?.getBoundingClientRect();
      const d = document.querySelector('.shell__drawing')?.getBoundingClientRect();
      return b != null && d != null && b.left >= d.left && b.right <= d.right && b.top >= d.top;
    });
    check(`and it is whole inside the drawing in a window ${width} wide`, inDrawing);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.waitForTimeout(400);
  check('what changed is outlined', (await page.locator('.history-changed').count()) >= 1, String(await page.locator('.history-changed').count()));
  check('the picked row is marked', (await page.locator('.history__row--on').count()) === 1);
  check('Restore is offered on an older save', (await page.getByRole('button', { name: 'Restore this version' }).count()) === 1);
  await page.screenshot({ path: SHOTS + 'history-2-picked.png' });

  // The banner has its own way back. The other one is under the list of saves, a panel away.
  const bannerBack = page.locator('[data-testid="history-banner"]').getByRole('button', { name: 'Back to now' });
  const underPointer = await page.evaluate(() => {
    const mid = (e) => {
      const q = e.getBoundingClientRect();
      return [q.left + q.width / 2, q.top + q.height / 2];
    };
    const banner = document.querySelector('[data-testid="history-banner"]');
    const words = banner?.querySelector('[role="status"]');
    const button = banner?.querySelector('button');
    if (banner == null || words == null || button == null) return null;
    const overWords = document.elementFromPoint(...mid(words));
    return { wordsLetAPressThrough: overWords != null && !banner.contains(overWords), buttonTakesOne: document.elementFromPoint(...mid(button)) === button };
  });
  check(
    'the banner has its own Back to now, and a press on its words still reaches the drawing',
    (await bannerBack.count()) === 1 && underPointer?.wordsLetAPressThrough === true && underPointer.buttonTakesOne === true,
    `buttons: ${await bannerBack.count()}, ${JSON.stringify(underPointer)}`,
  );
  if ((await bannerBack.count()) === 1) await bannerBack.click();
  await page.waitForTimeout(500);
  const afterBannerBack = {
    banners: await page.locator('[data-testid="history-banner"]').count(),
    marked: await page.locator('.history__row--on').count(),
    outlined: await page.locator('.history-changed').count(),
    panels: await page.locator('[data-testid="history-panel"]').count(),
  };
  check(
    "the banner's Back to now goes back to now: no banner, no save marked, nothing outlined, and History stays open",
    afterBannerBack.banners === 0 && afterBannerBack.marked === 0 && afterBannerBack.outlined === 0 && afterBannerBack.panels === 1,
    JSON.stringify(afterBannerBack),
  );

  // The same save again, left by the button under the list of saves.
  if (afterBannerBack.banners === 0) await page.locator('.history__row').nth(2).click();
  await page.waitForSelector('[data-testid="history-banner"]', { timeout: 10_000 });
  await page.locator('.history__actions').getByRole('button', { name: 'Back to now' }).click();
  await page.waitForTimeout(500);
  check('Back to now clears the banner', (await page.locator('[data-testid="history-banner"]').count()) === 0);

  // Restore version 1 (the oldest): one confirm, then a new save.
  await page.locator('.history__row').nth(3).click();
  await page.waitForSelector('[data-testid="history-banner"]');
  await page.getByRole('button', { name: 'Restore this version' }).click();
  await page.waitForSelector('.history__confirm');
  const confirmText = await page.locator('.history__confirm').innerText();
  check('the confirm names what will change', /Compared with now/.test(confirmText), confirmText);
  await page.screenshot({ path: SHOTS + 'history-3-restore-confirm.png' });
  await page.getByRole('button', { name: 'Restore', exact: true }).click();
  await page.waitForTimeout(2500);
  const saves = await page.evaluate(() => window.__saveCount__);
  check('restoring made one new save', saves === 1, String(saves));

  await barAction(page, 'history');
  await page.waitForFunction(() => document.querySelectorAll('.history__row').length === 5, null, { timeout: 10_000 });
  await page.waitForFunction(summariesDone, null, { timeout: 15_000 });
  const after = await page.locator('.history__what').allTextContents();
  console.log('    after restore: ' + JSON.stringify(after));
  check('the restore is listed as a new save', after.length === 5 && /Restored the save/.test(after[0]), after[0]);
  await page.screenshot({ path: SHOTS + 'history-4-after-restore.png' });
  check('no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));

  await browser.close();
  browser = null;
} finally {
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
