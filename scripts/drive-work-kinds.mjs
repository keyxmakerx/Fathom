// Proves INV-2 (#375) against the real compiled client: Inventory lists the design's Docs and Maintenance plans
// as tables. They filter (`on:rack`, `state:open window>2026-12-01`), sort, follow the Where bar (a doc about a
// rack elsewhere is hidden), and a row opens where the thing lives: a doc in the Docs panel beside the list, a plan
// in its panel on the canvas, and Back comes to the same list. Light, dark and phone.
// Usage: node scripts/drive-work-kinds.mjs  (FATHOM_SHOTS picks the screenshot dir)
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
    <title>Fathom — INV-2 proof preview (throwaway, not shipped)</title>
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
  const open = async (opts, hash = '') => {
    const context = await browser.newContext({ deviceScaleFactor: 2, ...opts });
    const page = await context.newPage();
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=work${hash}`);
    await page.waitForSelector('.drawing, .inv-table__row, .inventory-place', { timeout: 30_000 });
    return page;
  };
  const shotOf = (page) => async (name) => {
    await page.screenshot({ path: SHOTS + name });
    console.log('    wrote ' + SHOTS + name);
  };
  const rail = (page) => page.locator('.inventory-place__rail');
  const titles = async (page) => (await page.locator('.inv-table__row').allInnerTexts()).map((t) => t.split('\n')[0].trim());
  const rowsHave = async (page, words) => {
    const text = await page.locator('.inv-table__row').allInnerTexts();
    return words.every((w) => text.some((t) => t.includes(w)));
  };
  const toKind = async (page, label) => {
    if ((await page.locator('.inventory-place').count()) === 0) await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await rail(page).getByRole('button', { name: new RegExp(`^${label}`) }).first().click();
    await page.waitForSelector('.inv-table__row', { timeout: 15_000 });
  };
  const setQ = async (page, kindWord, q) => {
    const line = await openFilter(page, `Filter ${kindWord}`);
    await line.fill(q);
    await page.waitForTimeout(400);
  };

  for (const scheme of ['light', 'dark']) {
    const page = await open({ viewport: { width: 1280, height: 800 }, colorScheme: scheme });
    const shot = shotOf(page);
    const tag = scheme === 'dark' ? '-dark' : '';

    // Docs: every doc, what it is about, newest change first.
    await toKind(page, 'Docs');
    const docTitles = await titles(page);
    check(`${scheme}: Docs lists the five docs`, docTitles.length === 5, docTitles.join(' | '));
    check(`${scheme}: each says what it is about`, await rowsHave(page, ['The design', 'Model SRX340', 'fw-01', 'R7']));
    const heads = (await page.locator('.inv-table__head [role="columnheader"], .inv-table__head .inv-table__th').allInnerTexts()).join('|');
    check(`${scheme}: Docs columns are Doc, About, Files and Last changed`, /doc/i.test(heads) && /about/i.test(heads) && /files/i.test(heads) && /last changed/i.test(heads), heads);
    await shot(`inv2-01-docs${tag}.png`);

    await setQ(page, 'docs', 'on:rack');
    check(`${scheme}: on:rack keeps the doc about R7`, (await titles(page)).join('|') === 'R7 power feeds', (await titles(page)).join('|'));
    await setQ(page, 'docs', '');

    // Where: rack R7 hides the doc about fw-01 (in A-04); the cable doc stays (one end is in R7).
    const site = page.getByLabel('Site', { exact: true });
    await site.selectOption({ index: 1 });
    await page.getByLabel('Rack', { exact: true }).selectOption('R7');
    await page.waitForTimeout(500);
    const inR7 = await titles(page);
    check(`${scheme}: Where R7 hides the fw-01 doc and keeps R7's, the cable's, the model's and the design's`,
      inR7.length === 4 && !inR7.some((t) => t.startsWith('fw-01')) && inR7.includes('The long run to R7'), inR7.join(' | '));
    await shot(`inv2-02-docs-where${tag}.png`);
    await page.getByRole('button', { name: 'Clear ✕' }).click();
    await page.waitForTimeout(500);
    check(`${scheme}: an unlabelled cable's doc names the cable by its ends`, await rowsHave(page, ['fw-01 · ']));

    // A row opens the doc in the Docs panel, as the panel's own list does.
    await page.locator('.inv-table__row', { hasText: 'fw-01 uplinks and zones' }).first().click();
    const docPanel = page.locator('.docs-overlay');
    await docPanel.waitFor({ timeout: 10_000 });
    check(`${scheme}: the doc opens in the Docs panel`, /fw-01 uplinks and zones/.test(await docPanel.innerText()));
    check(`${scheme}: the list stays beside it`, (await page.locator('.inv-table__row').count()) === 5);
    await shot(`inv2-03-doc-open${tag}.png`);
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);

    // Maintenance: the plans, their state, window, steps, who and clashes.
    await toKind(page, 'Maintenance');
    const planTitles = await titles(page);
    check(`${scheme}: Maintenance lists the five plans`, planTitles.length === 5, planTitles.join(' | '));
    const upgrade = page.locator('.inv-table__row', { hasText: 'Upgrade fw-01 to 22.4' }).first();
    await page.waitForFunction(() => [...document.querySelectorAll('.inv-table__row')].some((r) => r.textContent.includes('Sam Rivera')), null, { timeout: 10_000 }).catch(() => {});
    const upText = await upgrade.innerText();
    check(`${scheme}: the upgrade says Planned, 0 of 3 and Sam Rivera`, /planned/i.test(upText) && /0 of 3/.test(upText) && /Sam Rivera/.test(upText), upText.replace(/\n/g, ' | '));
    await page.waitForFunction(() => {
      const r = [...document.querySelectorAll('.inv-table__row')].find((x) => x.textContent.includes('Upgrade fw-01'));
      return r && /\t?1\s*$|\b1\b/.test(r.lastElementChild?.textContent ?? '');
    }, null, { timeout: 30_000 }).catch(() => {});
    const clashCell = (await upgrade.innerText()).split('\n').map((s) => s.trim()).filter(Boolean).pop();
    check(`${scheme}: the upgrade clashes with the re-patch the same night`, clashCell === '1', `last cell=${clashCell}`);
    check(`${scheme}: the move under way says Doing and 1 of 2`, /doing/i.test(await page.locator('.inv-table__row', { hasText: 'Move sw-09' }).first().innerText()));
    await shot(`inv2-04-maintenance${tag}.png`);

    await setQ(page, 'maintenance', 'state:open window>2026-12-01');
    const stillToRun = (await titles(page)).sort();
    check(`${scheme}: state:open window>2026-12-01 keeps the three plans still to run`, stillToRun.join('|') === ['Move sw-09 into R3', 'Re-patch the fw-01 uplink', 'Upgrade fw-01 to 22.4'].join('|'), stillToRun.join(' | '));
    await page.locator('.inv-table__head').getByText('Window', { exact: true }).first().click();
    await page.waitForTimeout(300);
    const sorted = await titles(page);
    check(`${scheme}: sorting by Window puts the 3 December move first`, sorted[0] === 'Move sw-09 into R3', sorted.join(' | '));
    await shot(`inv2-05-filtered${tag}.png`);
    const hashBefore = await page.evaluate(() => window.location.hash);

    // A row opens the plan in its panel on the canvas; Exit and the Inventory tab come back to the same list.
    await page.locator('.inv-table__row', { hasText: 'Upgrade fw-01 to 22.4' }).first().click();
    await page.waitForFunction(() => document.querySelector('.inventory-place') == null, null, { timeout: 30_000 }).catch(() => {});
    await page.waitForTimeout(800);
    const onCanvas = (await page.locator('.inventory-place').count()) === 0;
    const body = await page.locator('body').innerText();
    check(`${scheme}: the plan opens on the canvas`, onCanvas && /Upgrade fw-01 to 22\.4/.test(body), onCanvas ? '' : 'still on Inventory');
    await shot(`inv2-06-plan-open${tag}.png`);
    // Plan mode shows the canvas only; Exit, as from a plan the Work tab opened, then the Inventory tab.
    await page.getByTestId('shell-task-exit').click();
    await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await page.waitForSelector('.inv-table__row', { timeout: 30_000 }).catch(() => {});
    await page.waitForTimeout(500);
    const hashAfter = await page.evaluate(() => window.location.hash);
    check(`${scheme}: the Inventory tab comes back to the same filtered, sorted list`, hashAfter === hashBefore && (await titles(page))[0] === 'Move sw-09 into R3', `${hashBefore} → ${hashAfter}`);
    check(`${scheme}: the plan opened is marked in the list`, (await page.locator('.inv-table__row--open, .inv-table__row[aria-current]', { hasText: 'Upgrade fw-01' }).count()) >= 1);
    await shot(`inv2-07-back${tag}.png`);
    await page.context().close();
  }

  // A phone: the Maintenance list, reached by its link.
  {
    const page = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    if ((await page.locator('.inventory-place').count()) === 0) await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await page.waitForSelector('.inventory-place', { timeout: 15_000 });
    await page.evaluate(() => { window.location.hash = '#inventory?k=maintenance'; });
    await page.waitForSelector('.inv-table__row', { timeout: 15_000 }).catch(() => {});
    check('phone: the Maintenance list shows its five plans', (await page.locator('.inv-table__row').count()) === 5);
    await shotOf(page)('inv2-08-phone-maintenance.png');
    await page.evaluate(() => { window.location.hash = '#inventory?k=docs'; });
    await page.waitForTimeout(500);
    check('phone: the Docs list shows its five docs', (await page.locator('.inv-table__row').count()) === 5);
    await shotOf(page)('inv2-09-phone-docs.png');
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
