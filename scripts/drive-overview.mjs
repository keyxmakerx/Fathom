// Drives the Every site stop as the overview (ADR-0095, card d44) through the real App in a real browser: sites
// placed by hand (a steward's move kept, anyone else's for now), bundles counted between sites with their carrier and
// circuit, customer sites folded behind the hub that serves them, the filter chips, and the Connection points list
// with Open our side / Open their side. Saves screenshots in light, dark and on a phone.
// Scene `overview` (drive-lib/harness.tsx): HQ, DC-1, POP-North, Branch-Leeds and eleven customer sites.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-overview.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const CLIENT = ROOT + '/client';
const DRIVE_LIB = ROOT + '/scripts/drive-lib';
const PORT = 5211;
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots')}/`;
mkdirSync(SHOTS, { recursive: true });

const PREVIEW_HTML = CLIENT + '/drive.html';
const PREVIEW_TSX = CLIENT + '/src/drive.tsx';
const PREVIEW_SEED = CLIENT + '/src/drive-seed.ts';
const PREVIEW_CATALOGUE = CLIENT + '/public/drive-catalogue.json';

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
<body><div id="root"></div><script type="module" src="/src/drive.tsx"></script></body></html>
`);
copyFileSync(DRIVE_LIB + '/harness.tsx', PREVIEW_TSX);
copyFileSync(DRIVE_LIB + '/seed.ts', PREVIEW_SEED);
copyFileSync(DRIVE_LIB + '/catalogue.json', PREVIEW_CATALOGUE);

let viteProc = null;
let browser = null;
try {
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });
  const up = await waitForServer(`${BASE}/drive.html`, 30_000);
  check('client dev server answers /drive.html', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));
  await page.goto(`${BASE}/drive.html?scene=overview`);
  // Several designs, so Home comes up: open the one in HQ's MDF closet.
  const openMdf = async (p) => {
    await p.locator('.home__design-row', { hasText: 'Untitled design' }).first().locator('.home__design-name').click({ timeout: 15_000 });
    await p.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 });
  };
  await openMdf(page).catch((e) => { console.log('PAGEERR', pageErrors.join(' | ')); throw e; });

  const toOverview = async (p) => {
    await p.getByTestId('shell-pill').waitFor({ timeout: 15_000 });
    await p.locator('.shell-pill__value').click();
    await p.locator('.shell-pill__stop', { hasText: 'Every site' }).click();
    await p.getByTestId('estate-overview').waitFor({ timeout: 10_000 });
    await p.getByTestId('overview-bundle').first().waitFor({ timeout: 10_000 });
  };
  await toOverview(page);
  const sites = await page.getByTestId('overview-site').evaluateAll((els) => els.map((e) => e.dataset.site));
  check('our sites are on the board, the folded customers are not', ['site-hq', 'site-dc1', 'site-pop', 'site-leeds'].every((s) => sites.includes(s)) && !sites.includes('cust-0'), sites.join(' '));
  const stacks = await page.getByTestId('places-stack').allInnerTexts();
  check('customer sites fold behind the hub that serves them, counted', stacks.some((t) => /9\s+On POP-North/i.test(t)) && stacks.some((t) => /2\s+On HQ/i.test(t)), stacks.join(' | '));
  const words = await page.locator('.estate-overview__words').evaluateAll((ts) => ts.map((t) => [...t.querySelectorAll('tspan')].map((s) => s.textContent).join(' / ') || t.textContent));
  check('the HQ to DC-1 bundle is counted once per link, with carrier and circuits', words.includes('×2 · FibreCo / NW-4471, NW-4472'), words.join(' | '));
  check('a stack line counts what is behind it', words.includes('×9') && words.includes('×2'), words.join(' | '));
  // Line check on the page: each bundle's two ends sit on the edges of its two site boxes, with a diamond on each.
  const loose = await page.evaluate(() => {
    const out = [];
    const board = document.querySelector('.estate-overview__board').getBoundingClientRect();
    const svg = document.querySelector('.estate-overview__ink');
    const [ox, oy] = svg.getAttribute('viewBox').split(' ').map(Number);
    const rect = (id) => document.querySelector(`[data-testid="overview-site"][data-site="${id}"]`)?.getBoundingClientRect();
    const onEdge = (r, x, y) => r != null && x >= r.left - 1 && x <= r.right + 1 && y >= r.top - 1 && y <= r.bottom + 1 && (Math.abs(x - r.left) < 1.5 || Math.abs(x - r.right) < 1.5 || Math.abs(y - r.top) < 1.5 || Math.abs(y - r.bottom) < 1.5);
    const boxes = [...document.querySelectorAll('[data-testid="overview-site"], .estate-overview__spot')].map((e) => ({ id: e.dataset.site, r: e.getBoundingClientRect() }));
    for (const g of svg.querySelectorAll('[data-testid="overview-bundle"]')) {
      const pts = g.querySelector('polyline').getAttribute('points').trim().split(/\s+/).map((xy) => xy.split(',').map(Number));
      const [x1, y1] = pts[0];
      const [x2, y2] = pts[pts.length - 1];
      const p1 = { x: board.left + x1 - ox, y: board.top + y1 - oy };
      const p2 = { x: board.left + x2 - ox, y: board.top + y2 - oy };
      if (!onEdge(rect(g.dataset.a), p1.x, p1.y)) out.push(`${g.dataset.a}-${g.dataset.b}: misses ${g.dataset.a}`);
      if (!onEdge(rect(g.dataset.b), p2.x, p2.y)) out.push(`${g.dataset.a}-${g.dataset.b}: misses ${g.dataset.b}`);
      const diamonds = [...g.querySelectorAll('[data-testid="overview-diamond"]')].map((d) => d.getAttribute('d'));
      if (!diamonds.some((d) => d.startsWith(`M${x1} `)) || !diamonds.some((d) => d.startsWith(`M${x2} `))) out.push(`${g.dataset.a}-${g.dataset.b}: a diamond off its end`);
      // No run passes through a box other than its two ends (sampled along each run).
      for (let i = 1; i < pts.length; i += 1) {
        for (let t = 0.05; t < 1; t += 0.05) {
          const x = board.left + pts[i - 1][0] + (pts[i][0] - pts[i - 1][0]) * t - ox;
          const y = board.top + pts[i - 1][1] + (pts[i][1] - pts[i - 1][1]) * t - oy;
          const hit = boxes.find((b) => b.id !== g.dataset.a && b.id !== g.dataset.b && x > b.r.left + 2 && x < b.r.right - 2 && y > b.r.top + 2 && y < b.r.bottom - 2);
          if (hit != null) { out.push(`${g.dataset.a}-${g.dataset.b}: crosses ${hit.id ?? 'a stack'}`); break; }
        }
      }
    }
    return out;
  });
  check('line check: every bundle meets both site boxes and their diamonds', loose.length === 0, loose.join(' | '));
  await page.screenshot({ path: SHOTS + 'overview-light.png' });

  // A steward's move is kept in the folder; a reader's lasts until they leave.
  const drag = async (id, dx, dy) => {
    const b = await page.locator(`[data-testid="overview-site"][data-site="${id}"]`).boundingBox();
    await page.mouse.move(b.x + 30, b.y + 30);
    await page.mouse.down();
    await page.mouse.move(b.x + 30 + dx, b.y + 30 + dy, { steps: 8 });
    await page.mouse.up();
    await page.waitForTimeout(400);
  };
  await drag('site-leeds', 0, 0);
  await page.waitForTimeout(300);
  const opened = (await page.getByTestId('places-map').getAttribute('data-stop')) === 'site';
  check('a press without a drag still opens the site', opened);
  if (opened) await page.locator('.places-map__crumb', { hasText: 'Every site' }).click();
  await page.getByTestId('estate-overview').waitFor();
  await drag('site-dc1', 320, 40);
  check('a steward’s move is sent to the folder', (await page.evaluate(() => window.__overviewSaves__ ?? 0)) === 1);
  check('and the site says it is kept there', (await page.locator('[data-site="site-dc1"]').getAttribute('data-placed')) === 'kept');
  await drag('site-pop', 0, 120);
  check('a reader’s move is not sent', (await page.evaluate(() => window.__overviewSaves__ ?? 0)) === 1);
  check('and it says so', /moved for now/.test(await page.locator('.estate-overview__note').first().innerText()));
  check('their site stays where they put it for now', (await page.locator('[data-site="site-pop"]').getAttribute('data-placed')) === 'session');
  const loose2 = await page.evaluate(() => document.querySelectorAll('[data-testid="overview-bundle"]').length);
  check('bundles still drawn after the moves', loose2 >= 3, String(loose2));
  await page.screenshot({ path: SHOTS + 'overview-moved.png' });

  // Filters.
  await page.getByTestId('overview-filter-ours').click();
  check('Our sites hides the customer stacks', (await page.getByTestId('places-stack').count()) === 0);
  await page.getByTestId('overview-filter-customers').click();
  const custSites = await page.getByTestId('overview-site').evaluateAll((els) => els.map((e) => e.dataset.site));
  check('Customers keeps the hubs that serve them', custSites.sort().join(' ') === 'site-hq site-pop', custSites.join(' '));
  await page.screenshot({ path: SHOTS + 'overview-customers.png' });
  await page.getByTestId('overview-filter-all').click();

  // Unfold a stack.
  await page.getByTestId('places-stack').filter({ hasText: 'POP-North' }).click();
  check('a stack unfolds into its customer sites', (await page.getByTestId('overview-unfolded').locator('.places-box').count()) === 9);
  await page.getByTestId('places-stack').filter({ hasText: 'POP-North' }).click();

  // The Connection points list.
  const btn = await page.getByTestId('connection-points-button').innerText();
  check('the button counts the connection points', /Connection points 16/i.test(btn), btn);
  await page.getByTestId('connection-points-button').click();
  await page.getByTestId('connection-points').waitFor();
  await page.screenshot({ path: SHOTS + 'connection-points.png' });
  await page.getByTestId('connection-points-search').fill('lantern');
  const rows = await page.getByTestId('connection-point-row').allInnerTexts();
  check('search by customer finds the one handoff', rows.length === 1 && /Lantern Studio/.test(rows[0]), rows.join(' | '));
  await page.getByTestId('connection-point-row').first().click();
  check('their side, in a design you cannot read, shows only its name and cannot be opened', (await page.getByTestId('open-their-side').isDisabled()) && !/design-closed/.test(await page.getByTestId('connection-point-detail').innerText()));
  await page.screenshot({ path: SHOTS + 'connection-point-closed.png' });
  await page.getByTestId('connection-points-search').fill('CUST-0193');
  await page.getByTestId('connection-point-row').first().click();
  check('a readable far end can be opened', !(await page.getByTestId('open-their-side').isDisabled()));
  await page.screenshot({ path: SHOTS + 'connection-point-open.png' });
  await page.getByTestId('connection-points-search').fill('');
  await page.getByTestId('connection-points-back').click();
  await page.getByTestId('estate-overview').waitFor();

  // Dark, and a phone.
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + 'overview-dark.png' });
  await page.evaluate(() => document.documentElement.removeAttribute('data-theme'));
  // A narrow window: the board scrolls inside the stop, the list folds its detail under it. (On a phone the stops above
  // the closet are not offered at all, as before ADR-0095.)
  await page.evaluate(() => document.documentElement.removeAttribute('data-theme'));
  await page.emulateMedia({ colorScheme: 'light' });
  await page.setViewportSize({ width: 700, height: 900 });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + 'overview-narrow.png' });
  await page.getByTestId('connection-points-button').click();
  await page.getByTestId('connection-point-row').first().click();
  await page.waitForTimeout(200);
  await page.screenshot({ path: SHOTS + 'connection-points-narrow.png' });

  check('no page errors', pageErrors.length === 0, pageErrors.join(' | '));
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
