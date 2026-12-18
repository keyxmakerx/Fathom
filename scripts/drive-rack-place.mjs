// Proves a rack dragged by hand keeps its place (sign-off card r37-estate, "rows plus saved drag"):
// dropping a rack writes its LayoutPin in one undo step, the engine loads the saved document, and
// undo and redo move the rack between its row slot and where it was dropped.
// Run: bash scripts/build-wasm.sh (if stale), then node scripts/drive-rack-place.mjs.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { applyDriveCpuThrottle } from './drive-lib/cpuThrottle.mjs';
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
const shot = async (page, name) => { await page.screenshot({ path: SHOTS + name + '.png' }); console.log('    wrote ' + SHOTS + name + '.png'); };
const PREVIEW_HTML = HARNESS.html;
const PREVIEW_TSX = HARNESS.tsx;
const PREVIEW_SEED = HARNESS.seed;
const PREVIEW_CATALOGUE = HARNESS.catalogue;

// Step 0: the wasm artefact. `Engine.init()` boots it on a chassis
// selection (`RacksPlace.tsx`) even though this drive never pastes.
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

// Step 2: the client dev server, this run's own port — never the shared
// 5173 default, so it never collides with `drive-hand-entry.mjs`'s 5330.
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
  // Step 3: drive it.
  // -------------------------------------------------------------------------
  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  const page = await context.newPage();
  await applyDriveCpuThrottle(page);
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));

  await page.goto(`${BASE}/${HARNESS.page}?scene=look`);
  await page.waitForSelector('.react-flow__node-rack', { timeout: 15_000 });
  await page.click('button[aria-label="Fit to view"]');
  await page.waitForTimeout(700);
  const r2 = page.locator('.react-flow__node-rack', { hasText: 'R2' });
  const where = () => r2.evaluate((el) => el.style.transform);
  const before = await where();
  const savesBefore = await page.evaluate(() => window.__saveCount__);
  const box = await r2.boundingBox();
  // #486 item 3: the Pan tool, which the canvas opens with, moves the view on a drag from a rack, and says so once.
  {
    const note = page.getByTestId('pan-rack-note');
    check('the Pan-tool note is not shown before a drag', (await note.count()) === 0);
    await page.mouse.move(box.x + 30, box.y + 6);
    await page.mouse.down();
    await page.mouse.move(box.x + 90, box.y + 26, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(300);
    check('a rack dragged with Pan says why the view moved', (await note.count()) === 1 && /choose Select/.test(await note.innerText()));
    await shot(page, 'pan-note-1440');
    await page.getByTestId('pan-rack-note-ok').click();
    check('Got it puts the note away', (await note.count()) === 0);
    const again = await r2.boundingBox();
    await page.mouse.move(again.x + 30, again.y + 6);
    await page.mouse.down();
    await page.mouse.move(again.x + 90, again.y + 26, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(300);
    check('and it does not come back', (await note.count()) === 0);
    await page.click('button[aria-label="Fit to view"]');
    await page.waitForTimeout(500);
  }
  const box2 = await r2.boundingBox();
  box.x = box2.x; box.y = box2.y; box.width = box2.width; box.height = box2.height;
  // Drag by the rack's header strip, clear of any device. With the Select tool: under the Pan tool, which the
  // canvas opens with, a drag that starts on a rack moves the view (sign-off r167).
  await page.keyboard.press('v');
  await page.mouse.move(box.x + 30, box.y + 6);
  await page.mouse.down();
  await page.mouse.move(box.x + 180, box.y + 6, { steps: 12 });
  await page.mouse.move(box.x + 330, box.y + 6, { steps: 12 });
  await page.mouse.up();
  await page.waitForTimeout(1200);
  const after = await where();
  check('the rack moved where it was dropped', after !== before, `${before} -> ${after}`);
  check('dropping it saved the document', (await page.evaluate(() => window.__saveCount__)) > savesBefore);
  check('the engine loads the saved document with the rack pinned', (await page.evaluate(() => window.__saveLoadFailures__.length)) === 0,
    (await page.evaluate(() => window.__saveLoadFailures__.join(' | '))));
  check('the saved document carries a layout pin', await page.evaluate(() => window.__requests__.some((r) => r.method === 'POST' && /versions/.test(r.url) && /LayoutPin/.test(r.bodyLatin1))));
  // Another edit re-reads the document; the rack stays where it was put.
  await page.locator('.react-flow__node-chassis', { hasText: 'fw-01' }).click();
  await page.keyboard.press('Control+z');
  await page.waitForTimeout(900);
  check('undo puts the rack back in its row', (await where()) === before, await where());
  await page.keyboard.press('Control+Shift+z');
  await page.waitForTimeout(900);
  check('redo puts it back where it was dropped', (await where()) !== before, await where());
  // #486: with Space held a drag that starts on a rack moves the view and picks the rack up no more, even with Select.
  {
    const view = () => page.locator('.react-flow__viewport').evaluate((el) => el.style.transform);
    const rackAt = await where();
    const viewAt = await view();
    const b = await r2.boundingBox();
    await page.mouse.move(b.x + 30, b.y + 6);
    await page.keyboard.down('Space');
    await page.mouse.down();
    await page.mouse.move(b.x + 120, b.y + 46, { steps: 8 });
    await page.mouse.move(b.x + 200, b.y + 86, { steps: 8 });
    await page.mouse.up();
    await page.keyboard.up('Space');
    await page.waitForTimeout(500);
    check('Space-drag on a rack moves the view', (await view()) !== viewAt, `${viewAt} -> ${await view()}`);
    check('Space-drag on a rack leaves the rack where it was', (await where()) === rackAt, `${rackAt} -> ${await where()}`);
    // The Pan tool: a drag that starts on a shelf moves the view too.
    // On the shelf scene.
    await page.goto(`${BASE}/${HARNESS.page}?scene=shelf`);
    await page.waitForSelector('.react-flow__node-rack', { timeout: 15_000 });
    await page.waitForTimeout(800);
    const shelf = page.locator('.drawing-shelf').first();
    if ((await shelf.count()) > 0) {
      await page.keyboard.press('h');
      const sb = await shelf.boundingBox();
      const v0 = await view();
      await page.mouse.move(sb.x + 10, sb.y + sb.height / 2);
      await page.mouse.down();
      await page.mouse.move(sb.x + 90, sb.y + sb.height / 2 + 40, { steps: 8 });
      await page.mouse.up();
      await page.waitForTimeout(400);
      check('a Pan-tool drag that starts on a shelf moves the view', (await view()) !== v0, `${v0} -> ${await view()}`);
    } else console.log('    (this scene has no shelf; the shelf drag is not driven here)');
  }
  check('no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));

  // The note on a phone's width (a fresh browser profile, so it has not been seen).
  {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2 });
    const ph = await ctx.newPage();
    await ph.goto(`${BASE}/${HARNESS.page}?scene=look`);
    await ph.getByRole('button', { name: /canvas/i }).last().click().catch(() => {});
    await ph.waitForSelector('.react-flow__node-rack', { timeout: 15_000 });
    await ph.waitForTimeout(800);
    const rb = await ph.locator('.react-flow__node-rack').first().boundingBox();
    await ph.mouse.move(rb.x + 20, rb.y + 6);
    await ph.mouse.down();
    await ph.mouse.move(rb.x + 60, rb.y + 30, { steps: 6 });
    await ph.mouse.up();
    await ph.waitForTimeout(300);
    check('[phone] the Pan-tool note shows', (await ph.getByTestId('pan-rack-note').count()) === 1);
    await shot(ph, 'pan-note-390');
    await ctx.close();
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
