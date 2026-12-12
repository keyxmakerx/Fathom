// Drives the bench (ADR-0102) on the real App over the `bench` scene: Pull out a rack from its right-click menu,
// Bring in a box by search, cable between them (the line ends on the ports it names), Turn round, push a plate
// back with a lead in hand (it springs back, nothing recorded) and Back. Usage: bash scripts/build-wasm.sh (once),
// then node scripts/drive-bench.mjs. Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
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
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT
  || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM
  || '/opt/pw-browsers/chromium';
const CLIENT = ROOT + '/client';
const DRIVE_LIB = ROOT + '/scripts/drive-lib';
const PORT = await freePort();
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots', 'bench')}/`;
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

// Step 1: copy the shared throwaway harness into `client/`. Refuses to run
// if any of these already exists, so it never overwrites another run's files.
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
    <title>Fathom — proof preview (throwaway, not shipped)</title>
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
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });
  const up = await waitForServer(`${BASE}/${HARNESS.page}`, 30_000);
  check('client dev server answers', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const T = (page, id) => page.locator(`[data-testid=${id}]`);
  const settle = (page, ms = 500) => page.waitForTimeout(ms);
  async function open({ w = 1440, h = 900, dark = false, scale = 2, waitFor = '.react-flow__node-rack' } = {}) {
    const context = await browser.newContext({ viewport: { width: w, height: h }, colorScheme: dark ? 'dark' : 'light', deviceScaleFactor: scale });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=bench`);
    await page.waitForSelector(waitFor, { timeout: 20_000 }).catch(async (e) => {
      await page.screenshot({ path: SHOTS + 'failed-to-open.png' });
      throw new Error(`the bench scene did not draw a rack: ${pageErrors.join(' | ')} (${e.message.split('\n')[0]})`);
    });
    await settle(page, 1200);
    return { context, page, pageErrors };
  }
  const shot = async (page, name) => {
    await page.screenshot({ path: SHOTS + name + '.png' });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  // Right-click the rack on its frame, not on a device in it.
  async function pullOutRack(page) {
    const rack = page.locator('.react-flow__node-rack').first();
    const box = await rack.boundingBox();
    await page.mouse.click(box.x + 6, box.y + 6, { button: 'right' });
    await page.getByRole('menuitem', { name: 'Pull out' }).click();
    await page.waitForSelector('[data-testid=bench]');
    await settle(page);
  }
  // A port on the bench by its device's name and its label, read off its title.
  const port = (page, host, label) => page.locator(`[data-testid^=bench] [data-jot-port]`).filter({ has: page.locator('xpath=.') }).and(page.locator(`[title^="${label} \u00b7"]`)).and(page.locator(`xpath=//*[@data-jot-port][ancestor::*[contains(@class,'jot-plate')][.//span[contains(@class,'jot-plate__name')][starts-with(normalize-space(.), '${host}')]]]`));
  const centre = async (loc) => {
    const b = await loc.boundingBox();
    return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
  };
  async function drag(page, from, to, { hold } = {}) {
    const a = await centre(from);
    const b = await centre(to);
    await page.mouse.move(a.x, a.y);
    await page.mouse.down();
    await page.mouse.move((a.x + b.x) / 2, (a.y + b.y) / 2 + 40, { steps: 6 });
    await page.mouse.move(b.x, b.y, { steps: 6 });
    if (hold) await hold();
    await page.mouse.up();
    await settle(page);
  }

  {
    const { context, page, pageErrors } = await open();
    await shot(page, 'bench-00-canvas');
    await pullOutRack(page);
    const racked = await T(page, 'bench-racked').count();
    check('[pull out] the rack opens on the bench with its devices', racked >= 5, `${racked} racked plates`);
    const loose = await T(page, 'bench-plate').allInnerTexts();
    check('[pull out] what sits on its shelf stands beside it', loose.some((t) => t.startsWith('nuc-01')) && loose.some((t) => t.startsWith('nas-02')), loose.join(' | '));
    const summary = await T(page, 'bench-summary').innerText();
    check('[header] says what is out and that nothing moves', /pulled out/.test(summary) && /nothing here moves them/.test(summary), summary);
    await shot(page, 'bench-01-pulled-out');

    await T(page, 'bench-bring-in').click();
    await page.keyboard.type('switch-8');
    await shot(page, 'bench-02-bring-in');
    await page.keyboard.press('Enter');
    await settle(page);
    const after = await T(page, 'bench-plate').allInnerTexts();
    check('[bring in] switch-8 is on the bench', after.some((t) => t.startsWith('switch-8')), after.join(' | '));

    const cablesBefore = await T(page, 'bench-cable').count();
    await drag(page, port(page, 'core-sw1', '3'), port(page, 'switch-8', '1'));
    const cablesAfter = await T(page, 'bench-cable').count();
    check('[cable] a cable drawn on the bench is recorded', cablesAfter === cablesBefore + 1, `${cablesBefore} -> ${cablesAfter}`);
    // The line check: every cable drawn starts and ends on the centres of the ports it names.
    const ends = await page.evaluate(() => {
      const out = [];
      const svg = document.querySelector('.jot__cables');
      for (const g of document.querySelectorAll('[data-testid=bench-cable] .jot__cable-line')) {
        const len = g.getTotalLength();
        const m = g.getScreenCTM();
        const at = (d) => { const p = g.getPointAtLength(d); return { x: p.x * m.a + p.y * m.c + m.e, y: p.x * m.b + p.y * m.d + m.f }; };
        out.push([at(0), at(len)]);
      }
      const ports = [...document.querySelectorAll('[data-jot-port]')].map((el) => { const r = el.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; });
      void svg;
      return out.map(([a, b]) => [a, b].map((p) => { const d = ports.map((q) => ({ q, d: Math.hypot(q.x - p.x, q.y - p.y) })).sort((x, y) => x.d - y.d)[0]; return d.d; }));
    });
    const worst = Math.max(0, ...ends.flat());
    check('[line check] every cable on the bench ends on a port centre', ends.length > 0 && worst < 1.5, `${ends.length} cables, ends off by ${ends.flat().map((d) => d.toFixed(2)).join(', ')}px`);
    await page.mouse.click(5, 880);
    await shot(page, 'bench-03-cabled');
    await page.keyboard.press('Control+z');
    await settle(page);
    check('[undo] Ctrl Z takes the bench cable back, once', (await T(page, 'bench-cable').count()) === cablesBefore, `${await T(page, 'bench-cable').count()}`);
    await page.keyboard.press('Control+Shift+z');
    await settle(page);
    check('[redo] Ctrl Shift Z puts it back', (await T(page, 'bench-cable').count()) === cablesBefore + 1);

    const wrongBefore = await T(page, 'bench-cable').count();
    await drag(page, port(page, 'switch-8', '2'), port(page, 'core-sw1', '3'));
    check('[wrong drop] a port already cabled refuses; nothing recorded', (await T(page, 'bench-cable').count()) === wrongBefore);

    await T(page, 'bench-turn').click();
    await settle(page);
    const rear = await page.locator('.bench-rack__title').first().innerText();
    check('[turn round] the rack shows its rear, mirrored', /rear, mirrored/.test(rear), rear);
    const inlets = await page.locator('[data-testid=bench-racked] [data-jot-port][title*="C14"]').count();
    check('[turn round] inlets draw as ports', inlets >= 3, `${inlets} C14 inlets`);
    const sides = await page.locator('[data-testid=bench-plate] [data-jot-port][title*="left side"]').count();
    await shot(page, 'bench-04-turned');
    await T(page, 'bench-turn').click();
    await settle(page);

    // Push back with a lead in hand: select switch-8, press one of its ports, drag, press Delete.
    await page.locator('[data-testid=bench-plate] .jot-plate__name', { hasText: 'switch-8' }).click();
    const leadBefore = await T(page, 'bench-cable').count();
    await drag(page, port(page, 'switch-8', '4'), port(page, 'core-sw1', '4'), {
      hold: async () => {
        check('[lead] a lead is in hand', (await T(page, 'bench-lead').count()) === 1);
        await page.keyboard.press('Delete');
        await page.waitForTimeout(260);
        check('[push back] switch-8 leaves the bench', !(await T(page, 'bench-plate').allInnerTexts()).some((t) => t.startsWith('switch-8')));
        check('[push back] and is not removed from the design', (await page.getByText('Removed switch-8').count()) === 0);
        check('[push back] the lead has sprung back', (await T(page, 'bench-lead').count()) === 0);
      },
    });
    const sw4 = await port(page, 'core-sw1', '4').getAttribute('title');
    check('[push back] nothing was recorded: core-sw1 port 4 is still free', /free$/.test(sw4 ?? ''), sw4);
    void leadBefore;

    // Pull a device out of its rack frame beside it: the design does not move it.
    const fwName = page.locator('[data-testid=bench-racked] .jot-plate__name', { hasText: 'fw-01' });
    const n = await centre(fwName);
    await page.mouse.move(n.x, n.y);
    await page.mouse.down();
    const frame = await page.locator('[data-testid=bench-rack]').boundingBox();
    await page.mouse.move(frame.x + frame.width + 260, n.y + 200, { steps: 8 });
    await page.mouse.up();
    await settle(page);
    const out = await page.locator('.bench-rack__row--out').allInnerTexts();
    check('[beside] fw-01 stands out beside the rack, its units marked', out.some((t) => /fw-01/.test(t)), out.join(' | '));
    await shot(page, 'bench-05-beside');

    await T(page, 'bench-back').click();
    await settle(page);
    check('[back] the bench closes', (await T(page, 'bench').count()) === 0);
    check('[back] fw-01 is still drawn on the canvas, in its rack', (await page.locator('.react-flow__node', { hasText: 'fw-01' }).count()) > 0);
    void sides;
    check('no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }

  // Dark, and a phone.
  {
    const { context, page } = await open({ dark: true });
    await pullOutRack(page);
    await T(page, 'bench-bring-in').click();
    await page.keyboard.type('ont');
    await page.keyboard.press('Enter');
    await settle(page);
    await shot(page, 'bench-06-dark');
    await T(page, 'bench-turn').click();
    await settle(page);
    const sides = await page.locator('[data-testid=bench-plate] [data-jot-port][title*="left side"]').count();
    check('[turn round] a free-standing box shows its sides', sides >= 1, `${sides} side ports`);
    await shot(page, 'bench-07-dark-turned');
    await context.close();
  }
  {
    const { context, page } = await open({ w: 390, h: 844, scale: 3, waitFor: '#root *' });
    await shot(page, 'bench-08-phone-start');
    await page.getByRole('button', { name: /canvas/i }).last().click();
    await page.waitForSelector('.react-flow__node-rack', { timeout: 15_000 });
    await settle(page, 800);
    await pullOutRack(page);
    check('[phone] the bench opens on a phone', (await T(page, 'bench').count()) === 1);
    await shot(page, 'bench-08-phone');
    await context.close();
  }

  await browser.close();
  browser = null;
} finally {
  // Cleanup, even on failure — nothing the harness needs may stay in `client/`.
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
