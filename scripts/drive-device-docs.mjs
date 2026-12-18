// Proves device docs and runbooks (#59, sign-off d59) against the real compiled client: a device's Docs tab draws
// its page with live facts, a device with none offers "Start this device's page", the [[ picker writes a link by
// id, a rename keeps the link and its "Mentioned in", Inventory > Docs filters by kind, a doc's History compares two
// versions and Restore adds one, and a doc prints alone. Light, dark and phone.
// Usage: node scripts/drive-device-docs.mjs  (FATHOM_SHOTS picks the screenshot dir)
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
    <title>Fathom — device docs proof preview (throwaway, not shipped)</title>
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
  const open = async (opts, ready = '.react-flow__node-chassis') => {
    const context = await browser.newContext({ deviceScaleFactor: 2, ...opts });
    const page = await context.newPage();
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=docs`);
    await page.waitForSelector(ready, { timeout: 30_000 });
    return page;
  };
  const shotOf = (page) => async (name, locator) => {
    await (locator ?? page).screenshot({ path: SHOTS + name });
    console.log('    wrote ' + SHOTS + name);
  };
  const chassis = (page, host) => page.locator('.react-flow__node-chassis', { hasText: host }).first();
  const panel = (page) => page.locator('.drawing-editor__panel--device');
  const docsPanel = (page) => page.locator('.docs-overlay');
  const openDevice = async (page, host) => {
    await chassis(page, host).click();
    await page.waitForTimeout(300);
    const details = page.getByRole('button', { name: 'Details', exact: true });
    if ((await details.count()) > 0) await details.first().click();
    await page.waitForTimeout(300);
    await panel(page).getByRole('tab', { name: /^Docs/ }).click();
    await page.waitForTimeout(300);
  };

  for (const scheme of ['light', 'dark']) {
    const page = await open({ viewport: { width: 1440, height: 900 }, colorScheme: scheme });
    const shot = shotOf(page);
    const tag = scheme === 'dark' ? '-dark' : '';
    await page.click('button[aria-label="Fit to view"]').then(() => page.waitForTimeout(700));

    // core-sw1's Docs tab: its page, facts read from the design, and the docs that mention it.
    await openDevice(page, 'core-sw1');
    const tabText = await panel(page).innerText();
    check(`${scheme}: the Docs tab counts the page, and the three docs that mention it`, /docs\s*4/i.test(await panel(page).getByRole('tab', { name: /^Docs/ }).innerText()), tabText.slice(0, 200));
    check(`${scheme}: the page says where core-sw1 is, its address and power, from the design`, /U9/.test(tabText) && tabText.includes('10.0.10.2') && /PSU1 ups-01 → pdu-a outlet 3/.test(tabText), tabText);
    check(`${scheme}: ports in use name the far ends`, /1 → fw-01/.test(tabText) && /2 → nas-01/.test(tabText), tabText);
    check(`${scheme}: logins are said to be in the vault, never shown`, /Logins/.test(tabText) && /vault/.test(tabText));
    check(`${scheme}: Mentioned in lists the runbook, the incident and the overview`, /Runbook · Core switch swap/i.test(tabText) && /Incident · 3 Dec power cut/i.test(tabText) && /Overview · The house network/i.test(tabText), tabText);
    check(`${scheme}: no emoji in the tab`, !/[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u.test(tabText));
    await shot(`d59-01-device-page${tag}.png`);

    // A chip opens the doc it names.
    await panel(page).getByRole('button', { name: 'Runbook · Core switch swap' }).first().click();
    await docsPanel(page).waitFor({ timeout: 10_000 });
    const rb = await docsPanel(page).innerText();
    check(`${scheme}: the runbook opens with its links read as names`, /Core switch swap/i.test(rb) && /core-sw1/i.test(rb) && !/\[\[device:/.test(rb), rb.slice(0, 300));
    await shot(`d59-02-runbook${tag}.png`);

    // History: version 2 against now, struck and bold; Restore adds a version.
    await docsPanel(page).getByTestId('doc-history-tab').click();
    await page.waitForTimeout(300);
    const hist = docsPanel(page).getByTestId('doc-history');
    check(`${scheme}: History lists three versions with who saved them`, (await hist.locator('tbody tr').count()) === 3 && /Sam Rivera/.test(await hist.innerText()) && /Key Maker/.test(await hist.innerText()), await hist.innerText());
    check(`${scheme}: the new line shows bold`, (await hist.locator('ins').allInnerTexts()).some((t) => t.includes('Tell the house')));
    await shot(`d59-03-history${tag}.png`);
    if (scheme === 'light') {
      await hist.getByLabel('Compare this version').selectOption('1');
      await page.waitForTimeout(200);
      check('light: version 1 against now strikes the reboot line', (await hist.locator('del').allInnerTexts()).some((t) => t.includes('Reboot')));
      await docsPanel(page).getByTestId('doc-restore').click();
      await page.waitForTimeout(400);
      check('light: Restore adds a fourth version and erases none', (await hist.locator('tbody tr').count()) === 4);
      await shot('d59-04-restored.png');
    }
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);

    // nas-01 has no page: Start this device's page writes the first draft and opens it.
    await openDevice(page, 'nas-01');
    check(`${scheme}: nas-01 offers Start this device's page`, (await panel(page).getByTestId('start-device-page').count()) === 1);
    await shot(`d59-05-start-page${tag}.png`);
    if (scheme === 'light') {
      await panel(page).getByTestId('start-device-page').click();
      await docsPanel(page).waitFor({ timeout: 10_000 });
      const draft = await docsPanel(page).innerText();
      check('light: the draft holds the facts and the two empty headings', /What it does/.test(draft) && /If it goes down/.test(draft) && /from the design · stays current/i.test(draft), draft.slice(0, 400));
      check('light: the draft is a Device page', /Device page/.test(draft));
      await shot('d59-06-draft.png');

      // Edit: type [[ and pick fw-01; the stored text is the id, the page reads the name.
      await docsPanel(page).getByRole('button', { name: 'Edit', exact: true }).click();
      const box = docsPanel(page).getByRole('combobox', { name: 'Text (Markdown)' });
      await box.click();
      await box.press('Control+End');
      await box.type('The NAS sits behind [[fw');
      await page.waitForTimeout(300);
      check('light: the picker lists fw-01', /fw-01/.test(await docsPanel(page).locator('.docs-picker').innerText()));
      await shot('d59-07-picker.png');
      await box.press('Enter');
      await page.waitForTimeout(200);
      const typed = await box.inputValue();
      await shot('d59-07b-names-in-editor.png');
      // #460: the text box shows the name in one token; the id is what is stored (the saved page below reads it back).
      check('light: the text box shows the link as its name, not its id', /«fw-01»$/.test(typed.trim()) && !/device:[0-9A-HJKMNP-TV-Z]{26}/.test(typed), typed.slice(-60));
      await box.press('Backspace');
      check('light: Backspace takes the whole token', !/«fw-01»/.test(await box.inputValue()), await box.inputValue());
      await box.type('[[fw');
      await page.waitForTimeout(300);
      await box.press('Enter');
      await page.waitForTimeout(200);
      await docsPanel(page).getByRole('button', { name: 'Save', exact: true }).click();
      await page.waitForTimeout(400);
      check('light: the saved page reads fw-01 as a chip', (await docsPanel(page).getByRole('button', { name: 'fw-01', exact: true }).count()) >= 1);

      // Print: the doc alone, facts drawn as they stand.
      await page.evaluate(() => document.body.classList.add('docs-printing'));
      await page.emulateMedia({ media: 'print' });
      await page.waitForTimeout(300);
      await shot('d59-08-print.png');
      await page.emulateMedia({ media: 'screen' });
      await page.evaluate(() => document.body.classList.remove('docs-printing'));
      await page.keyboard.press('Escape');
      await page.waitForTimeout(300);

      // A rename keeps the link and its backlink: fw-01 becomes fw-edge.
      await openDevice(page, 'fw-01');
      const name = panel(page).locator('.dev-panel__name');
      await name.getByText('fw-01', { exact: true }).click();
      if ((await name.locator('input').count()) === 0) await name.getByText('fw-01', { exact: true }).click();
      await name.locator('input').fill('fw-edge');
      await name.locator('input').press('Enter');
      await page.waitForTimeout(400);
      await panel(page).getByRole('tab', { name: /^Docs/ }).click();
      const fwText = await panel(page).innerText();
      check('light: after the rename, fw-edge is still mentioned in the runbook, the incident and nas-01\'s page', /fw-edge/i.test(fwText) && /mentioned in/i.test(fwText) && /Core switch swap/i.test(fwText) && /nas-01/i.test(fwText), fwText);
      await shot('d59-09-renamed-backlinks.png');
    }

    // Inventory › Docs: the library, filtered to runbooks.
    await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await page.waitForSelector('.inventory-place', { timeout: 15_000 });
    await page.locator('.inventory-place__rail').getByRole('button', { name: /^Docs/ }).first().click();
    await page.waitForSelector('.inv-table__row', { timeout: 15_000 });
    const heads = (await page.locator('.inv-table__head').innerText()).toLowerCase();
    check(`${scheme}: the library's columns include Kind and Links to`, heads.includes('kind') && heads.includes('links to'), heads);
    await shot(`d59-10-library${tag}.png`);
    const line = await openFilter(page, 'Filter docs');
    await line.fill('kind:runbook');
    await page.waitForTimeout(400);
    const rows = await page.locator('.inv-table__row').allInnerTexts();
    check(`${scheme}: kind:runbook keeps the one runbook`, rows.length === 1 && rows[0].includes('Core switch swap'), rows.join(' | '));
    await page.locator('.inv-table__row').first().click();
    await docsPanel(page).waitFor({ timeout: 10_000 });
    await shot(`d59-11-library-runbook${tag}.png`);
    await page.context().close();
  }

  // A phone: a doc page with its facts.
  {
    const page = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true }, '.drawing, .inv-table__row, .inventory-place');
    if ((await page.locator('.inventory-place').count()) === 0) await page.getByRole('tab', { name: 'Inventory', exact: true }).click().catch(() => {});
    await page.evaluate(() => { window.location.hash = '#inventory?k=docs'; });
    await page.waitForSelector('.inv-table__row', { timeout: 15_000 }).catch(() => {});
    await page.locator('.inv-table__row', { hasText: 'core-sw1' }).first().click({ timeout: 10_000 }).catch((e) => console.log('phone row: ' + e.message.split('\n')[0]));
    await docsPanel(page).waitFor({ timeout: 10_000 }).catch(() => {});
    check('phone: the device page opens with its facts', (await page.locator('.doc-facts').count()) >= 1);
    await shotOf(page)('d59-12-phone-page.png');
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
