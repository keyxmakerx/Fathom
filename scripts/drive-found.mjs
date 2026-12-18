// Drives Found and the monitor's up or down (sign-off research-discovery-status; #56, #58) through the real App in
// a real browser, fetch answered by the shared harness and, for the reading routes, by Playwright route stubs in the
// shapes `design_api/discovery_routes.rs` answers. Saves screenshots (light and dark): the canvas with its dots, the
// device panel's status line, the Found tab, and the same canvas once the read is old (grey, never "up").
// Scene `power`: ups-01, pdu-a, nas-01, fw-01, core-sw1, nvr-01.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-found.mjs.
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

// ---------------------------------------------------------------------------------------------------------------
// The stubbed reading routes.
const ORG = '/organisations/org-drive';
const DESIGN = `${ORG}/designs/design-drive`;
const SOURCE = '01K9SRC0000000000000000001';
const json = (route, body) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(body) + '\n' });

let statusReadAt = Date.now() - 60_000;
const decisions = {};
const status = () => ({
  hosts: [
    { hostid: '10101', host: 'core-sw1', name: 'Core switch', monitored: true, interfaces: [{ ip: '10.20.0.2', dns: null, available: 1, since: null, error: null }] },
    { hostid: '10102', host: 'fw-01', name: 'Firewall', monitored: true, interfaces: [{ ip: '10.20.0.1', dns: null, available: 2, since: Math.floor(Date.now() / 1000) - 840, error: 'Timeout while connecting to "10.20.0.1:161"' }] },
    { hostid: '10103', host: 'nas-01', name: 'NAS', monitored: true, interfaces: [{ ip: '10.20.0.20', dns: null, available: 1, since: null, error: null }] },
    { hostid: '10104', host: 'nvr-01', name: 'NVR', monitored: true, interfaces: [{ ip: '10.20.0.30', dns: null, available: 0, since: null, error: null }] },
  ],
  source: SOURCE,
  sourceName: 'Zabbix, head office',
  system: 'zabbix',
  freshForMs: 120_000,
  readAt: statusReadAt,
});
const found = () => ({
  readings: [],
  hosts: {
    reading: {
      version: '7.0.5',
      hosts: [
        { hostid: '10201', host: 'web-01', name: 'Web 01', monitored: true, interfaces: [{ ip: '10.20.20.41', main: 1, type: 1 }], groups: ['Servers'], inventory: { vendor: 'Dell', model: 'PowerEdge R650', os: 'Ubuntu 24.04' } },
        { hostid: '10202', host: 'ap-lobby', name: 'Lobby AP', monitored: true, interfaces: [{ ip: '10.20.30.11', main: 1, type: 2 }], groups: ['Wireless'], inventory: {} },
        { hostid: '10203', host: 'printer-2f', name: 'Printer, second floor', monitored: false, interfaces: [{ ip: '10.20.30.7', main: 1, type: 2 }], groups: ['Printers'], inventory: { vendor: 'HP', model: 'LaserJet M507' } },
        { hostid: '10101', host: 'core-sw1', name: 'Core switch', monitored: true, interfaces: [{ ip: '10.20.0.2', main: 1, type: 2 }], groups: ['Network'], inventory: {} },
      ],
    },
    readAt: Date.now() - 5 * 60_000,
    source: SOURCE,
  },
  agents: [
    { address: '10.20.40.2', engineId: '80001f8880c3f1', state: 'seen', seenAt: Date.now() - 600_000 },
    { address: '10.20.30.11', engineId: '80001f8880aa01', state: 'approved', seenAt: Date.now() - 600_000 },
  ],
  sources: [{ id: SOURCE, name: 'Zabbix, head office', system: 'zabbix' }],
  choices: { source: SOURCE, groups: [], decisions },
});

let viteProc = null;
let browser = null;
try {
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });
  const up = await waitForServer(`${BASE}/${HARNESS.page}`, 30_000);
  check('client dev server answers the harness page', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  for (const scheme of ['light', 'dark']) {
    statusReadAt = Date.now() - 60_000;
    for (const k of Object.keys(decisions)) delete decisions[k];
    const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2, colorScheme: scheme });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.route(`${BASE}${ORG}/device-read`, (r) => json(r, { server: true, reader: true, on: true, usable: true, ranges: [{ cidr: '10.20.0.0/16', snmpPort: 161, sshPort: 22 }], setBy: 'me', setAt: Date.now() }));
    await page.route(`${BASE}${DESIGN}/found`, (r) => json(r, found()));
    await page.route(`${BASE}${DESIGN}/found/choices`, async (r) => {
      const sent = JSON.parse(r.request().postData() ?? '{}');
      if (sent.key) {
        if (sent.decision) decisions[sent.key] = sent.decision;
        else delete decisions[sent.key];
      }
      return json(r, { saved: true });
    });
    await page.route(`${BASE}${DESIGN}/status`, (r) => json(r, status()));
    await page.goto(`${BASE}/${HARNESS.page}?scene=power`);
    await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 }).catch((e) => { console.log('PAGEERR', pageErrors.join(' | ')); throw e; });
    await page.click('button[aria-label="Fit to view"]').then(() => page.waitForTimeout(700));
    await page.waitForSelector('.react-flow__node.status-dot', { timeout: 10_000 }).catch(() => {});
    const dots = await page.locator('.react-flow__node.status-dot').count();
    check(`${scheme}: boxes the monitor knows wear a dot`, dots >= 3, String(dots));
    check(`${scheme}: fw-01 is down`, (await page.locator('.react-flow__node.status-dot--down', { hasText: 'fw-01' }).count()) === 1);
    check(`${scheme}: nvr-01, which the monitor does not know, is grey`, (await page.locator('.react-flow__node.status-dot--grey', { hasText: 'nvr-01' }).count()) === 1);
    await page.screenshot({ path: `${SHOTS}found-canvas-${scheme}.png` });

    // The device panel says it in words.
    await page.locator('.react-flow__node-chassis', { hasText: 'fw-01' }).first().click();
    await page.waitForTimeout(500);
    const quick = await page.locator('.quick-card [data-testid="status-line"]').first().textContent().catch(() => '');
    check(`${scheme}: the quick card says down, its age and where from`, /down, 1 min ago, from Zabbix/.test(quick ?? ''), quick ?? '');
    await page.screenshot({ path: `${SHOTS}found-quick-${scheme}.png` });
    await page.getByRole('button', { name: 'Details', exact: true }).first().click();
    await page.waitForTimeout(500);
    const line = await page.locator('.drawing-editor__panel--device [data-testid="status-line"]').first().textContent().catch(() => '');
    check(`${scheme}: the panel says down, its age and where from`, /down, 1 min ago, from Zabbix/.test(line ?? ''), line ?? '');
    await page.screenshot({ path: `${SHOTS}found-panel-${scheme}.png` });
    await page.keyboard.press('Escape');

    // The Found tab.
    await page.locator('[data-side-tab="found"]').click();
    await page.waitForSelector('[data-testid="found-panel"]', { timeout: 10_000 });
    const rows = await page.locator('[data-testid="found-row"]').count();
    check(`${scheme}: Found lists what the design lacks (web-01, ap-lobby, printer-2f, the swept agent)`, rows === 4, String(rows));
    await page.screenshot({ path: `${SHOTS}found-tab-${scheme}.png` });

    if (scheme === 'light') {
      // Hide one, then add the rest: one undo step, and they are no longer found.
      await page.locator('[data-testid="found-row"]', { hasText: 'printer-2f' }).getByRole('button', { name: 'Hide' }).click();
      await page.waitForTimeout(600);
      check('hiding folds a find away', (await page.locator('[data-testid="found-row"]').count()) === 3);
      await page.click('[data-testid="found-add"]');
      await page.waitForTimeout(1200);
      check('Add puts them on the canvas', (await page.locator('.react-flow__node', { hasText: 'web-01' }).count()) >= 1);
      check('added finds are no longer found', (await page.locator('[data-testid="found-row"]').count()) === 0);
      await page.screenshot({ path: `${SHOTS}found-added-${scheme}.png` });
      // An old read greys every dot and never says up.
      statusReadAt = Date.now() - 20 * 60_000;
    }
    check(`${scheme}: no page errors`, pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }
  // The stale canvas, from a fresh page whose first status answer is twenty minutes old.
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  statusReadAt = Date.now() - 20 * 60_000;
  await page.route(`${BASE}${ORG}/device-read`, (r) => json(r, { server: true, reader: true, on: true, usable: true, ranges: [{ cidr: '10.20.0.0/16', snmpPort: 161, sshPort: 22 }], setBy: 'me', setAt: Date.now() }));
  await page.route(`${BASE}${DESIGN}/found`, (r) => json(r, found()));
  await page.route(`${BASE}${DESIGN}/status`, (r) => json(r, status()));
  await page.goto(`${BASE}/${HARNESS.page}?scene=power`);
  await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 });
  await page.click('button[aria-label="Fit to view"]').then(() => page.waitForTimeout(700));
  await page.waitForSelector('.react-flow__node.status-dot', { timeout: 10_000 }).catch(() => {});
  check('an old read greys every dot', (await page.locator('.react-flow__node.status-dot--up, .react-flow__node.status-dot--down').count()) === 0);
  await page.screenshot({ path: `${SHOTS}found-stale-light.png` });
  await context.close();
} finally {
  if (browser) await browser.close();
  if (viteProc) viteProc.kill('SIGTERM');
  for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) rmSync(f, { force: true });
}
console.log(fails.length === 0 ? 'drive-found: all checks passed' : `drive-found: ${fails.length} check(s) failed`);
process.exit(fails.length === 0 ? 0 : 1);
