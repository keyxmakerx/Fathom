// Proves INV-1 against the real compiled client: a saved view can be kept for "Just me" or shared
// with "Everyone in the organisation"; a colleague's shared view is listed with no menu; a view of
// mine is shared later from its ⋯ menu and moves to Shared; a shared view of mine is renamed in place.
// The server is the harness's mock (the real one is proved by crates/fathom-server/tests). Light,
// dark and phone. Usage: node scripts/drive-shared-views.mjs  (FATHOM_SHOTS picks the screenshot dir)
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
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Fathom — INV-1 proof preview (throwaway, not shipped)</title>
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
    await page.goto(`${BASE}/${HARNESS.page}?scene=inventory`);
    await page.waitForSelector('.drawing, .inv-table__row', { timeout: 30_000 });
    if (!(await page.locator('.inv-table__row').count())) await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await page.waitForSelector('.inv-table__row', { timeout: 15_000 });
    return page;
  };
  const shotOf = (page) => async (name) => {
    await page.screenshot({ path: SHOTS + name });
    console.log('    wrote ' + SHOTS + name);
  };
  const rail = (page) => page.locator('.inventory-place__rail');
  const saveView = async (page, q, name, everyone) => {
    const line = await openFilter(page, 'Filter devices');
    await line.fill(q);
    await page.waitForTimeout(300);
    await page.getByRole('button', { name: 'Save as a view', exact: true }).click();
    await page.getByLabel('View name').fill(name);
    if (everyone) await page.getByLabel('Everyone in the organisation').check();
  };


  for (const scheme of ['light', 'dark']) {
    const page = await open({ viewport: { width: 1280, height: 800 }, colorScheme: scheme });
    const shot = shotOf(page);
    const tag = scheme === 'dark' ? '-dark' : '';

    // A colleague's shared view is listed under its kind, marked Shared, with no menu.
    const theirs = rail(page).locator('.inventory-place__view-row', { hasText: 'Servers' });
    await theirs.waitFor({ timeout: 10_000 });
    check(`${scheme}: a colleague's shared view is listed and marked Shared`, /shared/i.test(await theirs.innerText()));
    check(`${scheme}: it has no ⋯ for someone who may not change it`, (await theirs.getByRole('button', { name: /^More for the view/ }).count()) === 0);

    // Save as a view: the choice of who sees it.
    await saveView(page, 'name~bulk-00', 'Switches', true);
    check(`${scheme}: Save as a view offers Just me and Everyone`, (await page.getByLabel('Just me').count()) === 1 && (await page.getByLabel('Everyone in the organisation').isChecked()));
    check(`${scheme}: the hint says everyone sees it`, /Everyone in the organisation sees it under Devices/.test(await page.locator('.inv-head__hint').innerText()));
    await shot(`inv1-01-save-choice${tag}.png`);
    await page.getByRole('button', { name: 'Save view', exact: true }).click();
    const mineShared = rail(page).locator('.inventory-place__view-row', { hasText: 'Switches' });
    await mineShared.waitFor({ timeout: 10_000 });
    check(`${scheme}: a view shared by me is listed as Shared, with a ⋯`, /shared/i.test(await mineShared.innerText()) && (await mineShared.getByRole('button', { name: /^More for the view/ }).count()) === 1);
    check(`${scheme}: the notice says it was shared`, /Shared “Switches” with everyone in the organisation/.test(await page.locator('.inventory-place').innerText()));
    const posted = await page.evaluate(() => window.__requests__.filter((r) => r.method === 'POST' && r.url.includes('/shared-views')).length);
    check(`${scheme}: it went to the server`, posted >= 1, `posts=${posted}`);

    // A view kept for just me, shared later from its ⋯ menu.
    await saveView(page, 'name~bulk-01', 'Firewalls', false);
    await page.getByRole('button', { name: 'Save view', exact: true }).click();
    const mineOnly = rail(page).locator('.inventory-place__view-row', { hasText: 'Firewalls' });
    await mineOnly.waitFor({ timeout: 10_000 });
    check(`${scheme}: a Just me view is marked Mine`, /mine/i.test(await mineOnly.innerText()));
    await mineOnly.getByRole('button', { name: /^More for the view/ }).click();
    const menu = page.locator('.drawing-context-menu');
    await menu.waitFor();
    const items = await menu.getByRole('menuitem').allInnerTexts();
    check(`${scheme}: mine's ⋯ offers Share, Rename, Remove`, items.join('|') === 'Share with everyone|Rename|Remove', items.join('|'));
    await shot(`inv1-02-mine-menu${tag}.png`);
    await menu.getByRole('menuitem', { name: 'Share with everyone' }).click();
    await page.waitForTimeout(400);
    const moved = rail(page).locator('.inventory-place__view-row', { hasText: 'Firewalls' });
    check(`${scheme}: sharing moves it to Shared, listed once`, (await moved.count()) === 1 && /shared/i.test(await moved.innerText()));

    // Rename a shared view of mine in place.
    await mineShared.getByRole('button', { name: /^More for the view/ }).click();
    await page.locator('.drawing-context-menu').getByRole('menuitem', { name: 'Rename' }).click();
    const box = page.getByLabel('New name for Switches');
    await box.fill('Core switches');
    await shot(`inv1-03-rename${tag}.png`);
    await box.press('Enter');
    await page.waitForTimeout(400);
    check(`${scheme}: the renamed view keeps its place under Devices`, (await rail(page).locator('.inventory-place__view-row', { hasText: 'Core switches' }).count()) === 1);
    await page.getByRole('button', { name: /Core switches/ }).first().click();
    await page.waitForTimeout(300);
    check(`${scheme}: opening it runs its line`, /Devices › Core switches/.test(await page.locator('.inv-head__title').innerText()));
    await shot(`inv1-04-side-list${tag}.png`);
    await page.context().close();
  }

  // A phone: the views are in the second select, Shared ones among them.
  {
    const page = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    const opts = await page.getByLabel('Saved view').locator('option').allInnerTexts();
    check('phone: a shared view is offered in the view select', opts.some((o) => o.startsWith('Servers')), opts.join(' | '));
    await shotOf(page)('inv1-05-phone.png');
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
