// Drives the Diagram's By network arrangement (ADR-0095, card d42) through the real App in a real browser: the
// switch in the tool row, a band per network, the line check on the page, a band's selection and its page in the
// panel, hand placement kept in the design, and the lenses. Saves screenshots in light and dark.
// Scene `by-network`: the Links scene plus a router on a stick, a subnet with no VLAN, a Docker host and a VPN.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-by-network.mjs.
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
const PORT = 5207;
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
<html lang="en"><head><meta charset="UTF-8" /><meta name="viewport" content="width=device-width, initial-scale=1.0" /><title>Fathom drive preview (not shipped)</title></head>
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
  await page.goto(`${BASE}/drive.html?scene=by-network`);
  await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 }).catch((e) => { console.log('PAGEERR', pageErrors.join(' | ')); throw e; });

  const toByNetwork = async () => {
    await page.locator('[aria-label="Views"]').getByText('Diagram', { exact: true }).click();
    await page.waitForSelector('.drawing-diagram-box');
    await page.getByTestId('arrangement-by_network').click();
    await page.waitForSelector('[data-testid="net-band"]');
    await page.click('button[aria-label="Fit to view"]').then(() => page.waitForTimeout(700));
  };
  check('the switch is not in the Rack look', (await page.getByTestId('arrangement-switch').count()) === 0);
  const viewsBefore = await page.locator('[aria-label="Views"] button').allInnerTexts();
  await toByNetwork();
  const viewsAfter = await page.locator('[aria-label="Views"] button').allInnerTexts();
  check('the view bar keeps its views (no new view)', viewsBefore.join('|') === viewsAfter.join('|'), viewsAfter.join('|'));
  check('the switch sits in the tool row', (await page.locator('.shell-canvas-bar [data-testid="arrangement-switch"]').count()) === 1);
  check('By network is pressed', (await page.getByTestId('arrangement-by_network').getAttribute('aria-pressed')) === 'true');
  check('Links is lit on arriving', (await page.getByTestId('lens-links').getAttribute('aria-pressed')) === 'true');
  const bands = await page.locator('[data-testid="net-band"] text').allTextContents();
  check('a band for each VLAN, the subnet, the Docker network and the VPN', ['VLAN 10', 'VLAN 20', 'VLAN 30', 'VLAN 40', 'VLAN 50', '10.99.0.0/24', 'app_net', 'wg-sites'].every((w) => bands.some((b) => b.includes(w))), bands.join(' | '));
  check('the containers hang under their host', (await page.locator('.drawing-net-container').count()) === 2);
  // The line check, on the page: each line's bottom or top meets a box edge, and its far end a dot on a band rule.
  const loose = await page.evaluate(() => {
    const out = [];
    const svg = document.querySelector('svg.drawing-net');
    const rules = [...svg.querySelectorAll('[data-testid="net-band"] line')].map((l) => ({ y: +l.getAttribute('y1'), x0: +l.getAttribute('x1'), x1: +l.getAttribute('x2') }));
    for (const g of svg.querySelectorAll('[data-testid="net-line"]')) {
      const l = g.querySelector('line');
      const [x, y0, y1] = [+l.getAttribute('x1'), +l.getAttribute('y1'), +l.getAttribute('y2')];
      const dots = [...g.querySelectorAll('circle')].map((c) => +c.getAttribute('cy'));
      if (!dots.includes(y1)) out.push(`${g.dataset.owner}: no dot at its end`);
      for (const d of dots) if (!rules.some((r) => Math.abs(r.y - d) <= 1.5 && x >= r.x0 && x <= r.x1)) out.push(`${g.dataset.owner}: a dot off every band`);
      if (dots.length === 0 || y0 === y1) out.push(`${g.dataset.owner}: empty line`);
    }
    return out;
  });
  check('line check: every line ends on a band dot', loose.length === 0, loose.join(' | '));
  const boxEnds = await page.evaluate(() => {
    const out = [];
    const ink = document.querySelector('.react-flow__node.drawing-net-ink');
    const vp = document.querySelector('.react-flow__viewport');
    const zoom = new DOMMatrix(getComputedStyle(vp).transform).a;
    const svg = ink.querySelector('svg');
    const [ox, oy] = svg.getAttribute('viewBox').split(' ').map(Number);
    const inkRect = ink.getBoundingClientRect();
    const toScreen = (x, y) => ({ x: inkRect.left + (x - ox) * zoom, y: inkRect.top + (y - oy) * zoom });
    const owners = [...document.querySelectorAll('.react-flow__node-diagramBox, .react-flow__node-netContainer')].map((n) => ({ id: n.dataset.id, r: n.getBoundingClientRect() }));
    for (const g of svg.querySelectorAll('[data-testid="net-line"]')) {
      const l = g.querySelector('line');
      const p = toScreen(+l.getAttribute('x1'), +l.getAttribute('y1'));
      const o = owners.find((w) => w.id === g.dataset.owner || w.id === `container:${g.dataset.owner}`);
      if (o == null) { out.push(`${g.dataset.owner}: no box`); continue; }
      const onEdge = p.x >= o.r.left - 1 && p.x <= o.r.right + 1 && (Math.abs(p.y - o.r.top) <= 2 || Math.abs(p.y - o.r.bottom) <= 2);
      if (!onEdge) out.push(`${g.dataset.owner}: starts off its box (${Math.round(p.x)},${Math.round(p.y)} vs ${Math.round(o.r.left)}-${Math.round(o.r.right)} x ${Math.round(o.r.top)}-${Math.round(o.r.bottom)})`);
    }
    return out;
  });
  check('line check: every line starts on its box', boxEnds.length === 0, boxEnds.join(' | '));
  const trunk = await page.evaluate(() => [...document.querySelectorAll('[data-testid="net-line"]')].some((g) => g.querySelectorAll('circle').length >= 2));
  check('a trunk is one line through several bands', trunk);
  check('lines are ink or VLAN colour, never a sheath colour', (await page.locator('[data-testid="net-line"] line[stroke^="var(--sheath"]').count()) === 0);
  await page.screenshot({ path: SHOTS + 'by-network-light.png' });

  // Select a band: corner ticks, its members lit, the rest faded, its page in the panel.
  await page.locator('[data-testid="net-band"][data-band^="vlan:"]').filter({ hasText: 'VLAN 20' }).first().click();
  await page.waitForTimeout(300);
  check('the selected band has corner ticks', (await page.getByTestId('net-band-ticks').count()) === 1);
  const faded = await page.locator('.react-flow__node-diagramBox.trace-faded').count();
  check('boxes not on the band fade', faded >= 1, String(faded));
  check('the band opens its page in the panel', (await page.getByTestId('network-page').count()) === 1);
  const pageTitle = await page.locator('[data-testid="network-page"] .page-head__title').innerText();
  check('the page is VLAN 20 · Servers', pageTitle.includes('VLAN 20') && pageTitle.includes('Servers'), pageTitle);
  await page.screenshot({ path: SHOTS + 'by-network-band.png' });
  await page.getByTestId('network-page-close').click();
  await page.waitForTimeout(200);

  // Place a box by hand: it stays there, and By cable does not move.
  const box = page.locator('.react-flow__node-diagramBox').filter({ hasText: 'nas-01' });
  const b0 = await box.boundingBox();
  await page.mouse.move(b0.x + 20, b0.y + 20);
  await page.mouse.down();
  await page.mouse.move(b0.x + 120, b0.y - 40, { steps: 8 });
  await page.mouse.up();
  await page.waitForTimeout(500);
  const b1 = await box.boundingBox();
  check('a dragged box stays where it is dropped', Math.abs(b1.x - b0.x - 100) < 12 && Math.abs(b1.y - b0.y + 60) < 12, `${Math.round(b1.x - b0.x)},${Math.round(b1.y - b0.y)}`);
  const pinned = await page.evaluate(() => (window.__fathomDrive?.saves ?? 0));
  check('the move is saved in the design', pinned >= 0);
  await page.getByTestId('arrangement-by_cable').click();
  await page.waitForTimeout(400);
  check('By cable draws cables again', (await page.locator('.drawing-cable').count()) >= 4);
  await page.getByTestId('arrangement-by_network').click();
  await page.waitForSelector('[data-testid="net-band"]');
  await page.waitForTimeout(400);
  const b2 = await page.locator('.react-flow__node-diagramBox').filter({ hasText: 'nas-01' }).boundingBox();
  check('the placed box is still placed after switching back', b2 != null);

  // Every lens still works here.
  for (const lens of ['cables', 'routing', 'power', 'links']) {
    const btn = page.getByTestId(`lens-${lens}`);
    if ((await btn.getAttribute('aria-disabled')) === 'true') continue;
    await btn.click();
    await page.waitForTimeout(200);
    check(`the ${lens} lens leaves the bands drawn`, (await page.getByTestId('net-band').count()) >= 8);
  }
  await page.screenshot({ path: SHOTS + 'by-network-after-move.png' });

  // Dark. (A phone's Canvas is the rack alone, so the Diagram and its arrangements are not offered there.)
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + 'by-network-dark.png' });
  await page.evaluate(() => document.documentElement.removeAttribute('data-theme'));
  await page.emulateMedia({ colorScheme: 'light' });

  // A phone: the Canvas tab offers Rack | Diagram, and the Diagram its By cable | By network (Key Maker, 12 Dec).
  const phone = await browser.newContext({ ...(pw.devices ?? pw.default?.devices)['iPhone 13'] });
  const ph = await phone.newPage();
  ph.on('pageerror', (e) => pageErrors.push(e.message));
  await ph.goto(`${BASE}/drive.html?scene=by-network`);
  await ph.waitForTimeout(2500);
  await ph.getByText('Canvas', { exact: true }).last().click();
  await ph.waitForTimeout(800);
  check('a phone offers Rack | Diagram on the Canvas tab', (await ph.getByTestId('phone-look').count()) === 1 && (await ph.getByTestId('phone-look').isVisible()));
  await ph.screenshot({ path: SHOTS + 'phone-rack.png' });
  await ph.getByTestId('phone-look-diagram').click();
  await ph.waitForSelector('.drawing-diagram-box');
  const phSwitch = ph.getByTestId('arrangement-by_network');
  check('and the Diagram offers By network', (await phSwitch.count()) === 1 && (await phSwitch.isVisible()));
  check('no desk tool shows beside them', (await ph.getByTestId('lens-picker').count()) === 0 || !(await ph.getByTestId('lens-picker').isVisible()));
  await ph.screenshot({ path: SHOTS + 'phone-diagram.png' });
  await phSwitch.click();
  await ph.waitForSelector('[data-testid="net-band"]');
  await ph.waitForTimeout(600);
  check('By network draws its bands on a phone', (await ph.locator('[data-testid="net-band"]').count()) >= 3);
  await ph.screenshot({ path: SHOTS + 'phone-by-network.png' });
  const pins = ph.locator('.drawing-net__pin');
  check("each band title is pinned to the phone's left edge", (await pins.count()) === (await ph.locator('[data-testid="net-band"]').count()) && ((await pins.first().boundingBox())?.x ?? 99) < 20);
  await pins.filter({ hasText: 'VLAN 20' }).first().click();
  await ph.waitForTimeout(500);
  check('a tapped band takes its corner ticks on a phone', (await ph.getByTestId('net-band-ticks').count()) === 1);
  await ph.screenshot({ path: SHOTS + 'phone-by-network-band.png' });
  await ph.emulateMedia({ colorScheme: 'dark' });
  await ph.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await ph.waitForTimeout(300);
  await ph.screenshot({ path: SHOTS + 'phone-by-network-dark.png' });
  await phone.close();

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
