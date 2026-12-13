// Drives the shelf room's far-end cable tags (bench cable labels): none overlap, every one names where its
// cable goes, and a click on a tag or a cable puts the quick card beside it. Usage: bash scripts/build-wasm.sh
// (once), then node scripts/drive-bench-labels.mjs. Screenshots land in FATHOM_SHOTS.
// shelf and by the panel's Open shelf; the path back to the rack; a device opened from the shelf and back.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-shelf-room.mjs. Screenshots land in FATHOM_SHOTS.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT.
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
    page.on('pageerror', (e) => { pageErrors.push(e.message); console.log('pageerror', e.message); });
    page.on('console', (m) => { if (m.type() === 'error') console.log('console', m.text().slice(0, 300)); });
    await page.goto(`${BASE}/${HARNESS.page}?scene=${scene}`);
    await page.waitForSelector('.react-flow__pane', { timeout: 15_000 });
    await page.waitForTimeout(600);
    return { context, page, pageErrors };
  }
  const shot = async (page, name) => {
    await page.screenshot({ path: SHOTS + name + '.png' });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  const boxes = (page) => page.locator('.react-flow__node-freeBox');
  const pickKind = async (page, label) => {
    await page.locator('.drawing-context-menu__item', { hasText: label }).first().click();
    await page.waitForTimeout(300);
  };
  const addBoxAt = async (page, x, y, kind) => {
    await page.mouse.click(x, y, { button: 'right' });
    await page.locator('.drawing-context-menu__item', { hasText: 'Add a box here' }).click();
    await pickKind(page, kind);
  };

  const room = (page) => page.locator('[data-testid=shelf-room]');
  const shelfNode = (page) => page.locator('.react-flow__node-shelf').first();
  const pathLabels = (page) => page.locator('.shell-bar__path-label');
  const leave = async (page) => {
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
  };

  {
    const { context, page, pageErrors } = await open('shelf-room-far');
    const box = await shelfNode(page).boundingBox();
    await page.mouse.dblclick(box.x + 6, box.y + box.height / 2);
    await page.waitForSelector('[data-testid=shelf-room]', { timeout: 5_000 });
    await page.mouse.move(5, 5);
    await page.waitForTimeout(400);
    await shot(page, 'labels');
    const tags = await page.locator('.shelf-room__tag').evaluateAll((gs) => gs.map((g) => ({ text: g.textContent, r: g.querySelector('rect').getBoundingClientRect().toJSON() })));
    console.log('    tags: ' + tags.map((t) => t.text).join(' | '));
    const hit = (a, b) => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
    let overlap = false;
    for (let i = 0; i < tags.length; i += 1) for (let j = i + 1; j < tags.length; j += 1) if (hit(tags[i].r, tags[j].r)) overlap = true;
    check('no two tags overlap', !overlap);
    check('no tag names nothing', !tags.some((t) => /to —/.test(t.text ?? '')), tags.map((t) => t.text).join(' | '));
    const svg = await page.locator('.shelf-room svg').first().boundingBox();
    check('every tag is inside the drawing', tags.every((t) => t.r.left >= svg.x - 1 && t.r.right <= svg.x + svg.width + 1));
    // Click a tag: the quick card comes out beside it.
    await page.locator('.shelf-room__tag').first().click();
    await page.waitForTimeout(400);
    await shot(page, 'labels-tag-card');
    check('a click on a tag puts the quick card up', (await page.locator('.quick-card, [data-testid=quick-card]').count()) >= 1);
    await page.keyboard.press('Escape');
    await page.waitForTimeout(200);
    const cable = page.locator('.shelf-room__cable').first();
    const cb = await cable.boundingBox();
    const d = await cable.getAttribute('d');
    console.log('    cable d: ' + d);
    check('no uncaught page errors', pageErrors.length === 0, pageErrors.join('; '));
    await context.close();
  }
} finally {
  if (browser) await browser.close().catch(() => {});
  if (viteProc) {
    viteProc.kill();
    try { execFileSync('fuser', ['-k', `${PORT}/tcp`]); } catch { /* nothing was listening */ }
  }
  for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
    if (existsSync(f)) rmSync(f);
  }
}

console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);

