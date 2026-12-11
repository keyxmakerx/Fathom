// Proves the full-screen relational filter (sign-off d48) against the real compiled client, on the home lab
// sample: Filter ⤢ opens it over Inventory; the words build the steps and the result (grouped, with how the
// drawn path runs and hops); Save shares it with this design (the server's route is proved by
// crates/fathom-server/tests); the words work in the Devices filter line; Show on canvas lights the result and
// fades the rest, with a chip that clears it. Light, dark and phone.
// Usage: node scripts/drive-relate.mjs  (FATHOM_SHOTS picks the screenshot dir)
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

// The filter line is folded behind the toolbar's Filter button until it is asked for (r30-small).
async function openFilter(p, label) {
  const line = p.getByLabel(label);
  if ((await line.count()) === 0) await p.getByRole('button', { name: 'Filter', exact: true }).click();
  return line;
}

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

// Step 1: copy the shared throwaway harness into `client/`.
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
    <title>Fathom — d48 proof preview (throwaway, not shipped)</title>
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
  const pageErrors = [];
  const open = async (opts) => {
    const context = await browser.newContext({ deviceScaleFactor: 2, ...opts });
    const page = await context.newPage();
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=relate`);
    await page.waitForSelector('.drawing, .inv-table__row, .react-flow', { timeout: 30_000 });
    if (!(await page.locator('.inv-table__row').count())) await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await page.waitForSelector('.inv-table__row', { timeout: 15_000 });
    return page;
  };
  const shotOf = (page) => async (name) => {
    await page.screenshot({ path: SHOTS + name });
    console.log('    wrote ' + SHOTS + name);
  };
  const WORDS = 'path-to:192.168.30.21 role:switch group:rack';
  const openFull = async (page, words) => {
    await page.getByRole('button', { name: 'Filter, full screen', exact: true }).click();
    const box = page.getByLabel('The same filter as words');
    await box.waitFor({ timeout: 10_000 });
    if (words != null) await box.fill(words);
    await page.waitForTimeout(300);
    return box;
  };
  const resultNames = (page) => page.locator('.ff-table .ff-name').allInnerTexts();

  for (const scheme of ['light', 'dark']) {
    const page = await open({ viewport: { width: 1280, height: 800 }, colorScheme: scheme });
    const shot = shotOf(page);
    const tag = scheme === 'dark' ? '-dark' : '';

    await openFull(page, WORDS);
    const names = await resultNames(page);
    check(`${scheme}: the words build a result of the two switches`, names.slice().sort().join(',') === 'switch-1,switch-2', names.join(','));
    const head = await page.locator('.ff-results__head').innerText();
    check(`${scheme}: the head names the start and the device holding it`, /2 devices with a drawn path to 192\.168\.30\.21 \(camera-1\)/.test(head), head);
    const table = await page.locator('.ff-table').innerText();
    check(`${scheme}: grouped by rack, with how the path runs and hops`, /RACK 1 · 1/i.test(table) && /NO RACK · 1/i.test(table) && table.includes('1 → switch-1 → camera-1'), table);
    check(`${scheme}: the steps read back from the words`, (await page.getByLabel('an address').inputValue()) === '192.168.30.21');
    check(`${scheme}: the drawn-path step says policy is not judged`, /Firewall policy is not judged/.test(await page.locator('.ff-steps').innerText()));
    await shot(`d48-01-full${tag}.png`);

    if (scheme === 'light') {
      // The builder writes the words: add a relation (same rack as those), then group by type.
      await page.getByRole('button', { name: '+ Add a relation', exact: true }).click();
      await page.getByRole('button', { name: 'type', exact: true }).click();
      await page.waitForTimeout(300);
      const words = await page.getByLabel('The same filter as words').inputValue();
      check('the builder writes its steps into the words', words === 'path-to:192.168.30.21 role:switch same-rack:those group:type', words);
      await shot('d48-02-builder-chain.png');
      await page.getByLabel('The same filter as words').fill(WORDS);
      await page.waitForTimeout(200);

      // Save, shared with this design.
      await page.getByRole('button', { name: 'Save as…', exact: true }).click();
      await page.getByLabel('Name this filter').fill('Switches on the camera path');
      await page.getByLabel('Share with this design').check();
      await shot('d48-03-save.png');
      await page.getByRole('button', { name: 'Save', exact: true }).click();
      const row = page.locator('.inventory-place__rail .inventory-place__view-row', { hasText: 'Switches on the camera path' });
      await row.waitFor({ timeout: 10_000 });
      check('a filter shared with the design is listed under Devices, marked This design', /this design/i.test(await row.innerText()));
      const posted = await page.evaluate(() => window.__requests__.filter((r) => r.method === 'POST' && /\/designs\/[^/]+\/shared-views$/.test(r.url)).length);
      check('it went to the design\'s route', posted === 1, `posts=${posted}`);
      // The words in the Devices filter line.
      const reading = await page.locator('.inv-fq__reading').innerText();
      check('the Devices filter line reads the words', /with a drawn path to 192\.168\.30\.21/.test(reading) && /grouped by rack/.test(reading), reading);
      const listed = await page.locator('.inv-table__row').count();
      check('and the list keeps the two switches', listed === 2, `rows=${listed}`);
      await shot('d48-04-filter-line.png');

      // Show on canvas.
      await openFull(page, null);
      await page.getByRole('button', { name: 'Show on canvas', exact: true }).click();
      const chip = page.getByTestId('filter-chip');
      await chip.waitFor({ timeout: 15_000 });
      await page.waitForTimeout(1200);
      check('the canvas chip names the filter and its count', /Filter · path-to:192\.168\.30\.21 role:switch group:rack · 2/.test(await chip.innerText()));
      const faded = await page.locator('.react-flow__node.checks-faded').count();
      const lit = await page.locator('.react-flow__node:not(.checks-faded)').count();
      check('the rest is faded, the result and its path lit', faded > 0 && lit > 0, `faded=${faded} lit=${lit}`);
      await shot('d48-05-canvas.png');
      await chip.getByRole('button', { name: /^Clear the filter/ }).click();
      await page.waitForTimeout(400);
      check('its ✕ clears it', (await page.getByTestId('filter-chip').count()) === 0 && (await page.locator('.react-flow__node.checks-faded').count()) === 0);
    }
    await page.context().close();
  }

  {
    const page = await open({ viewport: { width: 390, height: 844 }, hasTouch: true });
    // A phone has no room for steps beside results: Filter ⤢ stays on wider screens, and the phone's list reads the
    // same words in its filter line.
    await shotOf(page)('d48-06-phone-list.png');
    check('phone: the full filter is not offered', (await page.getByRole('button', { name: 'Filter, full screen', exact: true }).count()) === 0);
    await page.context().close();
  }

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
