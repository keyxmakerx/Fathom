// Proves INV-3 (#376, ADR-0096) against the real compiled client: On hand lists In transit; an order is marked
// Shipped with a carrier and tracking number (typed only); a shipment arrives into a store and bin; a switch on
// order arrives as a device to place on the canvas; the level line says what is on order and in transit. A
// spare written off prints its record (step 3). Light, dark and phone. Usage: node scripts/drive-shipments.mjs  (FATHOM_SHOTS picks the screenshot dir)
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { A4_POINTS, printedPages } from './drive-lib/printed.mjs';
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
    <title>Fathom — INV-3 proof preview (throwaway, not shipped)</title>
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
    await page.goto(`${BASE}/${HARNESS.page}?scene=shipments`);
    await page.waitForSelector('.drawing, .inv-table__row, .inventory-place', { timeout: 30_000 });
    if ((await page.locator('.inventory-place').count()) === 0) await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await page.waitForSelector('.inventory-place', { timeout: 15_000 });
    await page.evaluate(() => { window.location.hash = '#inventory?k=parts'; });
    await page.getByRole('button', { name: 'On hand', exact: true }).click();
    await page.waitForSelector('.stock__chips', { timeout: 15_000 });
    return page;
  };
  const shotOf = (page) => async (name) => {
    await page.screenshot({ path: SHOTS + name });
    console.log('    wrote ' + SHOTS + name);
  };
  const chip = (page, label) => page.getByRole('group', { name: 'Show' }).getByRole('button', { name: new RegExp(`^${label}`) });
  const chipCount = async (page, label) => Number((await chip(page, label).locator('.stock__count').innerText()).trim());
  const row = (page, words) => page.locator('.stock__row', { hasText: words }).first();

  for (const scheme of ['light', 'dark']) {
    const page = await open({ viewport: { width: 1280, height: 900 }, colorScheme: scheme });
    const shot = shotOf(page);
    const tag = scheme === 'dark' ? '-dark' : '';

    const banner = (await page.locator('.stock__notice, .inventory-place__main').first().innerText()).replace(/\s+/g, ' ');
    check(`${scheme}: the shortfall says what is on order and in transit`, /SFP-10G-LR 1 of 4, 1 on order, 1 in transit/.test(banner), banner.slice(0, 300));
    // In transit is a state of its own, with its carrier and tracking number as plain text.
    check(`${scheme}: On hand offers In transit`, (await chip(page, 'In transit').count()) === 1);
    await chip(page, 'In transit').click();
    const transit = page.locator('.stock__row');
    check(`${scheme}: one item is in transit`, (await transit.count()) === 1);
    const tText = await transit.first().innerText();
    check(`${scheme}: it shows DHL and its tracking number, as text`, /DHL JD014600006281234567/.test(tText) && (await transit.first().locator('a').count()) === 0, tText.replace(/\n/g, ' | '));
    await shot(`inv3-01-in-transit${tag}.png`);

    // On order → Shipped: carrier and tracking, both optional.
    await chip(page, 'On order').click();
    check(`${scheme}: two items are on order`, (await page.locator('.stock__row').count()) === 2);
    await row(page, 'LR optic').locator('.stock__row-head').click();
    await page.getByRole('group', { name: 'Its shipment' }).getByRole('button', { name: 'Shipped', exact: true }).click();
    const shipForm = page.getByRole('form', { name: 'Shipped' });
    await shipForm.getByLabel('Carrier').fill('UPS');
    await shipForm.getByLabel('Tracking number').fill('1Z999AA10123456784');
    check(`${scheme}: the form says it is typed only`, /does not look the number up or send it to an AI/.test(await shipForm.innerText()));
    await shot(`inv3-02-ship-form${tag}.png`);
    await shipForm.getByRole('button', { name: 'Mark shipped' }).click();
    await page.waitForTimeout(300);
    check(`${scheme}: it moved to In transit`, (await chipCount(page, 'In transit')) === 2 && (await chipCount(page, 'On order')) === 1);

    // Shipped → Arrived: into a store and bin, a spare.
    await chip(page, 'In transit').click();
    await row(page, 'DHL').locator('.stock__row-head').click();
    await page.getByRole('group', { name: 'Its shipment' }).getByRole('button', { name: 'It arrived', exact: true }).click();
    const arriveForm = page.getByRole('form', { name: 'It arrived' });
    await arriveForm.getByLabel('Into store').selectOption({ label: 'Comms cupboard' });
    await arriveForm.getByLabel('Bin').fill('bin 3');
    await shot(`inv3-03-arrive-form${tag}.png`);
    await arriveForm.getByRole('button', { name: 'Put it in stock' }).click();
    await page.waitForTimeout(300);
    await chip(page, 'On hand').click();
    const onHand = await page.locator('.stock__row').allInnerTexts();
    check(`${scheme}: it is a spare in Comms cupboard, bin 3, with no tracking left`, onHand.some((t) => /Comms cupboard · bin 3/.test(t) && !/DHL/.test(t)), onHand.join(' || ').replace(/\n/g, ' | '));

    // The level line: spares against the level, and what is on order and in transit beside it.
    const levels = page.locator('.stock__table');
    const levelText = (await levels.innerText()).replace(/\s+/g, ' ');
    check(`${scheme}: the level line says 2 of 4, 1 in transit (the switch is not this model)`, /2 of 4, 1 in transit/.test(levelText) && !/on order/.test(levelText), levelText);
    await levels.scrollIntoViewIfNeeded();
    await shot(`inv3-04-levels${tag}.png`);

    // A switch on order arrives as a device to place: the item ends, the device is on the canvas.
    await chip(page, 'On order').click();
    await row(page, 'Access switch').locator('.stock__row-head').click();
    await shot(`inv3-05-device-order${tag}.png`);
    await page.getByRole('button', { name: 'Arrived: place it later' }).click();
    await page.waitForTimeout(400);
    check(`${scheme}: the switch order has left stock`, (await chipCount(page, 'On order')) === 0);
    await page.evaluate(() => { window.location.hash = '#inventory?k=devices&q=serial%3ANX0123456789'; });
    await page.waitForTimeout(600);
    const devices = await page.locator('.inv-table__row').allInnerTexts();
    check(`${scheme}: the switch is in Devices with its serial`, devices.length === 1, devices.join(' || ').replace(/\n/g, ' | '));
    await shot(`inv3-06-device-arrived${tag}.png`);
    await page.getByRole('tab', { name: 'Canvas', exact: true }).click();
    await page.waitForTimeout(1500);
    await shot(`inv3-07-on-canvas${tag}.png`);
    await page.context().close();
  }

  // A phone: In transit, with its tracking number.
  {
    const page = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    await chip(page, 'In transit').click();
    check('phone: In transit lists the DHL shipment', /DHL/.test(await page.locator('.stock__row').first().innerText()));
    await shotOf(page)('inv3-08-phone.png');
    await page.context().close();
  }

  // A spare written off, and its record printed.
  {
    const page = await open({ viewport: { width: 1280, height: 900 } });
    const spare = page.locator('.stock__row[data-state=spare] .stock__row-head').first();
    const spareWords = (await spare.locator('.stock__row-name').innerText()).split(/\s*×|\n/)[0].trim();
    await spare.click();
    check('a spare has no write-off record to print', (await page.getByRole('button', { name: 'Print the write-off record' }).count()) === 0);
    await page.getByTestId('stock-item-detail').getByRole('button', { name: /^Write off/ }).click();
    const dialog = page.getByTestId('write-off');
    await dialog.getByRole('button', { name: 'Broken', exact: true }).click();
    await dialog.getByLabel('Note, if you want one').fill('Made-up note: <dropped> & cracked');
    await dialog.getByRole('button', { name: 'Yes', exact: true }).click();
    const count = dialog.getByLabel('How many');
    if ((await count.count()) === 1) await count.fill('1');
    await dialog.getByRole('button', { name: 'Write it off' }).click();
    await chip(page, 'Written off').click();
    const written = page.locator('.stock__row-head').first();
    await written.waitFor();
    // It may still be open from before it was written off.
    if ((await written.getAttribute('aria-expanded')) !== 'true') await written.click();
    const press = page.getByRole('button', { name: 'Print the write-off record' });
    for (const scheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: scheme });
      for (const [suffix, size] of [[scheme, { width: 1280, height: 900 }], [`phone-${scheme}`, { width: 390, height: 844 }]]) {
        await page.setViewportSize(size);
        await press.scrollIntoViewIfNeeded();
        await shotOf(page)(`3-print-write-off-button-${suffix}.png`);
        await press.click();
        await page.getByTestId('print-preview').getByTestId('print-page').waitFor();
        await page.waitForTimeout(400);
        await shotOf(page)(`3-print-write-off-${suffix}.png`);
        await page.getByTestId('print-preview-close').click();
      }
    }
    await page.emulateMedia({ colorScheme: 'light' });
    await press.click();
    const out = await printedPages(page, tmpdir(), 'write-off');
    check('the record is one A4 sheet with the item, reason, note, wiping, who and when',
      out.sheets === 1 && out.paper === A4_POINTS && out.pages[0].cut === 0 && out.text.includes(spareWords) &&
        [/Write-off record/, /Serial/, /Reason Broken/, /Data wiped Yes/, /Written off \d{1,2} \w{3} \d{4}/, /By \S/, /<dropped> & cracked/, /Page 1 of 1/].every((w) => w.test(out.text)),
      `${out.sheets} ${out.paper} ${out.text}`);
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
