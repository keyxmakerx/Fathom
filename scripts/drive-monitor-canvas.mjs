// Drives what Prometheus and Alertmanager say (ADR-0115) through the real App in a real browser, fetch answered by the
// shared harness and the monitor route by a Playwright stub in the shape `design_api/monitor_routes.rs` answers.
// Saves screenshots (light, dark and a phone): the canvas with its dots (down, partly down, up, silenced), the device
// panel's status lines, the "It's down" panel's first block, and the same canvas once the read is old (grey, never up).
// Scene `power`: ups-01, pdu-a, nas-01, fw-01, core-sw1, nvr-01.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-monitor-canvas.mjs.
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
const ORG = '/organisations/org-drive';
const DESIGN = `${ORG}/designs/design-drive`;
const json = (route, body) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(body) + '\n' });

let readAt = Date.now() - 60_000;
const target = (job, host, health, error = null) => ({ job, instance: `${host}:9100`, host, health, error, scrapedAt: null });
const monitor = () => ({
  sources: [
    {
      id: 'P1', name: 'Lab Prometheus', system: 'prometheus', outcome: 'read', incomplete: false, drops: 0,
      reading: {
        targets: [
          target('blackbox', 'fw-01', 'down', 'context deadline exceeded'),
          target('node', 'fw-01', 'down', 'connection refused'),
          target('blackbox', 'core-sw1', 'up'),
          target('node', 'core-sw1', 'up'),
          target('blackbox', 'nas-01', 'up'),
          target('node', 'nas-01', 'down', 'connection refused'),
        ],
      },
    },
    {
      id: 'A1', name: 'Lab Alertmanager', system: 'alertmanager', outcome: 'read', incomplete: false, drops: 0,
      reading: {
        alerts: [
          { name: 'HostDown', severity: 'page', instance: 'fw-01:9100', hostname: null, device: null, since: new Date(Date.now() - 14 * 60_000).toISOString(), state: 'suppressed', silencedBy: ['a1b2c3d4-0000-4000-8000-000000000001'] },
          { name: 'DiskAlmostFull', severity: 'ticket', instance: 'nas-01:9100', hostname: null, device: null, since: new Date(Date.now() - 3 * 3_600_000).toISOString(), state: 'active' },
        ],
        silences: [{ id: 'a1b2c3d4-0000-4000-8000-000000000001', state: 'active', startsAt: null, endsAt: null, by: 'ann', matchers: [{ name: 'instance', value: 'fw-01:9100', regex: false, equal: true }] }],
      },
    },
  ],
  readAt,
  freshForMs: 120_000,
});

const SETTINGS = { server: true, reader: true, on: true, usable: true, ranges: [{ cidr: '10.20.0.0/16', snmpPort: 161, sshPort: 22 }], setBy: 'me', setAt: Date.now() };
const FOUND = { readings: [], hosts: null, agents: [], sources: [], choices: { source: null, groups: [], decisions: {} } };

let viteProc = null;
let browser = null;
const stubs = async (page) => {
  await page.route(`${BASE}${ORG}/device-read`, (r) => json(r, SETTINGS));
  await page.route(`${BASE}${DESIGN}/found`, (r) => json(r, FOUND));
  await page.route(`${BASE}${DESIGN}/monitor`, (r) => json(r, monitor()));
};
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
    readAt = Date.now() - 60_000;
    const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2, colorScheme: scheme });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    if (process.env.DEBUG_DRIVE) { page.on('console', (m) => console.log('[console]', m.text().slice(0, 200))); page.on('request', (r) => /monitor|device-read|found/.test(r.url()) && console.log('[req]', r.url())); }
    await stubs(page);
    await page.goto(`${BASE}/${HARNESS.page}?scene=power`);
    await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 }).catch((e) => { console.log('PAGEERR', pageErrors.join(' | ')); throw e; });
    await page.click('button[aria-label="Fit to view"]').then(() => page.waitForTimeout(700));
    await page.waitForSelector('.react-flow__node.status-dot', { timeout: 10_000 }).catch(() => {});
    check(`${scheme}: fw-01, every counted target down, is down`, (await page.locator('.react-flow__node.status-dot--down', { hasText: 'fw-01' }).count()) === 1);
    check(`${scheme}: core-sw1, all targets up, is up`, (await page.locator('.react-flow__node.status-dot--up', { hasText: 'core-sw1' }).count()) === 1);
    check(`${scheme}: nas-01, one target of two down, is partly down`, (await page.locator('.react-flow__node.status-dot--down', { hasText: 'nas-01' }).count()) === 1);
    check(`${scheme}: nvr-01, which no monitor knows, wears nothing`, (await page.locator('.react-flow__node.status-dot', { hasText: 'nvr-01' }).count()) === 0);
    await page.screenshot({ path: `${SHOTS}monitor-canvas-${scheme}.png` });

    await page.locator('.react-flow__node-chassis', { hasText: 'fw-01' }).first().click();
    await page.waitForTimeout(500);
    const quick = await page.locator('.quick-card [data-testid="status-line"]').first().textContent().catch(() => '');
    check(`${scheme}: the quick card says down at the last read, from Prometheus`, /down at the last read, 1 min ago, from Prometheus \(Lab Prometheus\)/.test(quick ?? ''), quick ?? '');
    check(`${scheme}: it says the silence has no plan here, and Alertmanager's alert`, /silenced in Alertmanager, no plan here/.test(quick ?? '') && /HostDown is suppressed since/.test(quick ?? ''), quick ?? '');
    await page.screenshot({ path: `${SHOTS}monitor-quick-${scheme}.png` });
    await page.getByRole('button', { name: 'Details', exact: true }).first().click();
    await page.waitForTimeout(500);
    const line = await page.locator('.drawing-editor__panel--device [data-testid="status-line"]').first().textContent().catch(() => '');
    check(`${scheme}: the device page says it too`, /down at the last read/.test(line ?? ''), line ?? '');
    await page.screenshot({ path: `${SHOTS}monitor-device-${scheme}.png` });
    if (scheme === 'light') {
      await page.keyboard.press('Escape');
      await page.locator('.react-flow__node-chassis', { hasText: 'fw-01' }).first().click({ button: 'right' });
      const item = page.getByRole('menuitem', { name: /It.s down/ }).first();
      await item.waitFor({ timeout: 5000 }).catch(() => {});
      if ((await item.count()) > 0) {
        await item.click();
        await page.waitForSelector('[data-testid="trouble-monitor"]', { timeout: 10_000 }).catch(() => {});
        const said = await page.locator('[data-testid="trouble-monitor"]').first().textContent().catch(() => '');
        check("It's down starts with what the monitor says", /The monitor says down at the last read/.test(said ?? ''), said ?? '');
        await page.screenshot({ path: `${SHOTS}monitor-its-down-${scheme}.png` });
      } else {
        check("It's down is offered from the device's menu", false);
      }
    }
    await page.keyboard.press('Escape');
    check(`${scheme}: no page errors`, pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }
  // The phone.
  {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2 });
    const page = await context.newPage();
    await stubs(page);
    await page.goto(`${BASE}/${HARNESS.page}?scene=power`);
    await page.waitForSelector('.react-flow__node', { timeout: 15_000 }).catch(() => {});
    await page.waitForTimeout(1500);
    await page.click('button[aria-label="Fit to view"]', { timeout: 3000 }).then(() => page.waitForTimeout(700)).catch(() => {});
    await page.screenshot({ path: `${SHOTS}monitor-canvas-phone.png` });
    await context.close();
  }
  // An old read greys every dot and never says up.
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  readAt = Date.now() - 20 * 60_000;
  await stubs(page);
  await page.goto(`${BASE}/${HARNESS.page}?scene=power`);
  await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 });
  await page.click('button[aria-label="Fit to view"]').then(() => page.waitForTimeout(700));
  await page.waitForSelector('.react-flow__node.status-dot', { timeout: 10_000 }).catch(() => {});
  check('an old read greys every dot', (await page.locator('.react-flow__node.status-dot--up, .react-flow__node.status-dot--down').count()) === 0);
  await page.screenshot({ path: `${SHOTS}monitor-stale-light.png` });
  await context.close();
} finally {
  if (browser) await browser.close();
  if (viteProc) viteProc.kill('SIGTERM');
  for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) rmSync(f, { force: true });
}
console.log(fails.length === 0 ? 'drive-monitor-canvas: all checks passed' : `drive-monitor-canvas: ${fails.length} check(s) failed`);
process.exit(fails.length === 0 ? 0 : 1);
