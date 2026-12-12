// Drives the Power lens and the device panel's Power section (MOD-7, sign-off r-model-gaps) through the
// real App in a real browser, fetch answered by the shared harness, and saves screenshots (light and dark).
// Scene `power`: ups-01 feeds pdu-a and nas-01; pdu-a feeds fw-01 and core-sw1 PSU1 (PSU2 bare); nvr-01 on nothing.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-power-lens.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { copyHarness, freePort, harnessFiles } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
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

if (!existsSync(CLIENT + '/public/engine/fathom_wasm.wasm')) {
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
  if (existsSync(f)) {
    console.error(`refusing to run: ${f} already exists (left from an earlier run?); remove it first`);
    process.exit(2);
  }
}
writeFileSync(PREVIEW_HTML, `<!doctype html>
<html lang="en"><head><meta charset="UTF-8" /><title>Fathom drive preview (not shipped)</title></head>
<body><div id="root"></div><script type="module" src="${HARNESS.script}"></script></body></html>
`);
copyHarness(DRIVE_LIB + '/harness.tsx', PREVIEW_TSX, HARNESS);
copyFileSync(DRIVE_LIB + '/seed.ts', PREVIEW_SEED);
copyFileSync(DRIVE_LIB + '/catalogue.json', PREVIEW_CATALOGUE);

let viteProc = null;
let browser = null;
try {
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });
  const up = await waitForServer(`${BASE}/${HARNESS.page}`, 30_000);
  check('client dev server answers /drive.html', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));
  await page.goto(`${BASE}/${HARNESS.page}?scene=power`);
  await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 }).catch((e) => { console.log('PAGEERR', pageErrors.join(' | ')); throw e; });
  await page.click('button[aria-label="Fit to view"]').then(() => page.waitForTimeout(700));
  const chassis = (host) => page.locator('.react-flow__node-chassis', { hasText: host }).first();
  const panel = () => page.locator('.drawing-editor__panel--device');

  // A switch: what feeds it, from the UPS down, and single-fed.
  const open = async (host) => {
    await chassis(host).click();
    await page.waitForTimeout(300);
    const details = page.getByRole('button', { name: 'Details', exact: true });
    if ((await details.count()) > 0) await details.first().click();
    await page.waitForTimeout(400);
  };
  await open('core-sw1');
  await page.waitForSelector('section.power-section', { timeout: 10_000, state: 'attached' });
  const swText = await page.locator('section.power-section').textContent();
  check('core-sw1 is on ups-01, single-fed', swText.includes('On ups-01 · single-fed'), swText);
  check('PSU1 is fed from ups-01 through pdu-a outlet 3', /ups-01\s*→\s*pdu-a outlet 3/.test(swText), swText);
  check('PSU2 says it is not cabled', swText.includes('not cabled to power'), swText);
  await page.locator('section.power-section').scrollIntoViewIfNeeded();
  await panel().screenshot({ path: SHOTS + 'power-panel-switch.png' });

  // The UPS: what it feeds, through the PDU.
  await open('ups-01');
  const upsText = await page.locator('section.power-section').textContent();
  check('ups-01 feeds four devices', upsText.includes('Feeds 4 devices'), upsText);
  check('the list names core-sw1 through pdu-a', /core-sw1\s*through pdu-a/.test(upsText), upsText);
  await page.locator('section.power-section').scrollIntoViewIfNeeded();
  await panel().screenshot({ path: SHOTS + 'power-panel-ups.png' });

  // The Power lens: what ups-01 does not feed greys out; nvr-01 is the one box on nothing.
  await page.getByRole('button', { name: 'Power', exact: true }).click();
  await page.waitForTimeout(600);
  const faded = await page.locator('.react-flow__node.checks-faded').allInnerTexts();
  check('the NVR, on no UPS, is greyed', faded.some((t) => t.includes('nvr-01')), faded.join(' | '));
  check('nothing ups-01 feeds is greyed', !faded.some((t) => /core-sw1|nas-01|fw-01|pdu-a/.test(t)), faded.join(' | '));
  await page.screenshot({ path: SHOTS + 'power-lens-ups.png' });
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + 'power-lens-ups-dark.png' });
  await page.emulateMedia({ colorScheme: 'light' });

  // A device under the lens: the boxes feeding it stay lit, nas-01 (another branch) greys.
  await chassis('fw-01').click();
  await page.waitForTimeout(600);
  const fadedFw = await page.locator('.react-flow__node.checks-faded').allInnerTexts();
  check('selecting fw-01 keeps pdu-a and ups-01 lit and greys nas-01', fadedFw.some((t) => t.includes('nas-01')) && !fadedFw.some((t) => /pdu-a|ups-01/.test(t)), fadedFw.join(' | '));
  await page.screenshot({ path: SHOTS + 'power-lens-device.png' });

  check('no page errors', pageErrors.length === 0, pageErrors.join(' | '));
  console.log('    wrote ' + SHOTS + 'power-*.png');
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
