// Proves the phone field view (ADR-0075) against the real compiled client at a phone viewport.
// Usage: node scripts/drive-phone.mjs (FATHOM_SHOTS picks the screenshot dir)
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, lieOver, waitForServer } from './drive-lib/kit.mjs';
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
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>Fathom — ADR-0062 proof preview (throwaway, not shipped)</title>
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
  const PHONE = { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true };
  const context = await browser.newContext(PHONE);
  const page = await context.newPage();
  page.on('pageerror', (e) => pageErrors.push(e.message));
  page.on('console', (m) => { if (m.type() === 'error') console.log('    console error: ' + m.text().slice(0, 300)); });
  const shot = async (name) => { await page.screenshot({ path: SHOTS + name }); console.log('    wrote ' + SHOTS + name); };
  const shown = (sel) => page.evaluate((q) => [...document.querySelectorAll(q)].some((e) => e.getClientRects().length > 0 && getComputedStyle(e).display !== 'none'), sel);

  // ---- A design opens on Find, with the four tabs (ADR-0088 §8, sign-off ui-r1-narrow) ----
  await page.goto(`${BASE}/${HARNESS.page}?scene=estate&scale=0.15&corrections=1&capability=steward`);
  await page.waitForSelector('.phone-tabs', { timeout: 240_000 });
  await page.waitForSelector('.inv-table__row', { timeout: 60_000 });
  const tabs = await page.locator('.phone-tabs button').allInnerTexts();
  check('phone: four tabs along the bottom, Work the fourth', tabs.map((t) => t.toLowerCase()).join('|') === 'scan|find|canvas|work', tabs.join('|'));
  check('phone: the design opened on Find (the Inventory)', (await page.locator('.phone-tabs__tab--on').innerText()).toLowerCase() === 'find');
  check('phone: the view tabs in the bar are folded away', !(await shown('.shell-bar__tabs--views')));
  check('phone: the side panel strip is folded away', !(await shown('.dock-strip')));
  check('phone: Import, Paste, Columns and + Device are folded away', (await page.getByRole('button', { name: /Import file|Paste rows|Columns|\+ Device/i }).filter({ visible: true }).count()) === 0);
  check('phone: no tick boxes in the list', !(await shown('.inv-table__check')));
  // Sign-off ui-r1-narrow: the name and Where, side by side, the name no longer lying over the next column.
  const heads = (await page.locator('.inv-table__head [role=columnheader]').filter({ visible: true }).allInnerTexts()).map((t) => t.replace(/[▾▲▼\d\s]+$/g, '').trim().toLowerCase());
  check('phone Find: Name and Where, nothing else', heads.join('|') === 'name|where', heads.join('|'));
  const cols = await page.evaluate(() => [...document.querySelectorAll('.inv-table__head [role=columnheader]')].filter((e) => e.getClientRects().length > 0).map((e) => { const r = e.getBoundingClientRect(); return [Math.round(r.left), Math.round(r.right)]; }));
  check('phone Find: the name starts at the left edge and ends where Where begins', cols.length === 2 && cols[0][0] <= 1 && Math.abs(cols[0][1] - cols[1][0]) <= 1, JSON.stringify(cols));
  const tabBox = await page.locator('.phone-tabs').boundingBox();
  const rootBox = await page.locator('#root').boundingBox();
  check('phone: the page stops above the tabs', rootBox.y + rootBox.height <= tabBox.y + 1, `${rootBox.y + rootBox.height} vs ${tabBox.y}`);
  check('phone: nothing scrolls sideways', await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1));
  await shot('phone-01-find.png');

  // ---- Scan: the sheet, a label for this design, a serial, a stranger's link ----
  const cableIds = await page.evaluate(() => window.__cableIds__);
  const scanType = async (text) => {
    await page.locator('.phone-tabs button', { hasText: /scan/i }).click();
    await page.waitForSelector('.phone-scan', { timeout: 5_000 });
    await page.getByLabel('Or type the label or serial').fill(text);
    await page.getByRole('button', { name: 'Go', exact: true }).click();
  };
  await page.locator('.phone-tabs button', { hasText: /scan/i }).click();
  await page.waitForSelector('.phone-scan', { timeout: 5_000 });
  await page.waitForFunction(() => !/Starting the camera/.test(document.querySelector('.phone-scan__say')?.textContent ?? ''), null, { timeout: 10_000 });
  const say = await page.locator('.phone-scan__say').innerText();
  check('scan: with no camera or reader the sheet says so in words', /can't read barcodes|No camera|not allowed/.test(say), say);
  await shot('phone-02-scan.png');
  await page.getByRole('button', { name: 'Close' }).click();
  // The sheet itself: closed, it leaves a still copy that fades for a moment (`shell/ghost.ts`).
  check('scan: Close takes the sheet away', (await page.locator('.phone-scan:not([data-ghost])').count()) === 0);

  const origin = new URL(BASE).origin;
  await scanType(`${origin}/scan#design-drive/${cableIds[0]}`);
  await page.waitForSelector('.inv-page', { timeout: 10_000 });
  check('scan: a label for this design opens its cable page', (await page.locator('.phone-scan:not([data-ghost])').count()) === 0 && /THE RUN|the run/i.test(await page.locator('.inv-page').innerText()));
  check('scan: the address is the ordinary Inventory address', await page.evaluate((id) => decodeURIComponent(location.hash).includes(`o=cable:${id}`), cableIds[0]));
  check('scan: the cable page lists the corrections waiting, with Accept', /corrections waiting/i.test(await page.locator('.inv-corr').first().innerText()) && (await page.getByRole('button', { name: 'Accept' }).count()) > 0);
  check('scan: nothing scrolls sideways on the cable page', await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1));
  await shot('phone-03-scanned-cable.png');

  await scanType('lon1-core1');
  await page.waitForFunction(() => decodeURIComponent(location.hash).includes('f=lon1-core1'), null, { timeout: 10_000 });
  check('scan: anything that is not a label is looked up in Find', true);
  await shot('phone-04-find-typed.png');

  await scanType(`https://elsewhere.example/scan#design-drive/${cableIds[0]}`);
  await page.waitForSelector('.phone-scan__message', { timeout: 5_000 });
  check('scan: a link that is not this Fathom is not followed', /not a label from this Fathom/.test(await page.locator('.phone-scan__message').innerText()));
  await page.getByRole('button', { name: 'Close' }).click();

  // ---- Canvas: to look at ----
  await page.locator('.phone-tabs button', { hasText: /canvas/i }).click();
  await page.waitForSelector('.drawing', { timeout: 60_000 });
  await page.waitForTimeout(800);
  // Key Maker picked B on card d42-d44-build (2026-12-12): a phone keeps Rack | Diagram and the arrangement switch in the
  // tool row and folds the rest, so the row is there but holds only the look.
  check('canvas: the tool row holds only the look (Rack | Diagram); the drawing tools are folded away', (await shown('.shell-canvas-bar__group .shell-bar__lenses')) && !(await shown('.shell-canvas-bar__group .canvas-tools')) && !(await shown('.shell-canvas-bar__group > :not([data-slot="canvas-tools"]):not(:has(.shell-bar__lenses))')));
  // r116: Undo is in the bar on every view (the bottom pill is the camera only); a narrow bar folds it into More.
  // Greyed, it says why: in the bar as its tip, in More beside its name.
  const undoOff = async () => {
    const inBar = page.locator('[data-testid="bar-undo"]');
    if ((await inBar.count()) > 0) return { off: await inBar.isDisabled(), why: await inBar.getAttribute('data-hint-more') };
    await page.locator('[data-testid="shell-more"]').click();
    const row = page.locator('[data-testid="more-undo"]');
    const found = { off: await row.isDisabled(), why: (await row.innerText()).replace(/\s+/g, ' ').replace(/^Undo\s*/, '').trim() };
    await page.keyboard.press('Escape');
    return found;
  };
  const undoNow = await undoOff();
  check('canvas: the bar says View only and Undo is off', (await page.getByText('View only').count()) > 0 && undoNow.off);
  check('canvas: the greyed Undo says the Canvas is to look at on a phone', /Canvas is to look at/.test(undoNow.why ?? ''), JSON.stringify(undoNow));
  check('canvas: the minimap is folded away', !(await shown('.canvas-minimap')));
  await shot('phone-05-canvas.png');
  await context.close();

  // ---- An AI idea waiting shows as a fourth tab, opening full screen ----
  {
    const ctx = await browser.newContext(PHONE);
    const p3 = await ctx.newPage();
    p3.on('pageerror', (e) => pageErrors.push(e.message));
    await p3.addInitScript(() => {
      window.__aiIdeas__ = [{ id: 'idea-1', key: 'key-1', owner: 'o', ownerName: 'Drive User', title: 'Label both ends of the uplink', why: 'One end has no label.', steps: [{ action: 'note', target: null, text: 'Print two labels.' }], createdAt: 1, state: 'open', decidedBy: null, decidedAt: null, version: 1 }];
    });
    await p3.goto(`${BASE}/${HARNESS.page}?scene=estate&scale=0.15&capability=steward`);
    await p3.waitForSelector('.phone-tabs', { timeout: 240_000 });
    const ideasTab = p3.locator('.phone-tabs button', { hasText: /ideas 1/i });
    await ideasTab.waitFor({ timeout: 20_000 }).catch(() => {});
    check('ideas: a waiting AI idea adds an Ideas tab', (await ideasTab.count()) === 1, (await p3.locator('.phone-tabs button').allInnerTexts()).join('|'));
    if ((await ideasTab.count()) === 1) {
      // From the Canvas, where the tool row lies under the sheet.
      await p3.locator('.phone-tabs button', { hasText: /^canvas/i }).first().click();
      await p3.waitForSelector('.shell-canvas-bar', { timeout: 20_000 }).catch(() => {});
      await ideasTab.click();
      const sheet = p3.getByRole('dialog', { name: 'AI ideas' });
      await sheet.waitFor({ timeout: 10_000 });
      check('ideas: the sheet shows the idea', (await sheet.innerText()).includes('Label both ends of the uplink'));
      // The canvas's tool row (Rack | Diagram) once lay over this full-screen sheet and covered its first line, because the
      // row stacked higher than the sheet. Both are fixed or absolute in the page, so the stacking is one comparison.
      const lay = await p3.evaluate(() => {
        const sheetEl = document.querySelector('[role="dialog"][aria-label="AI ideas"]');
        const bar = document.querySelector('.shell-canvas-bar');
        if (!sheetEl || !bar) return { why: sheetEl ? 'no canvas tool row to test against' : 'no sheet' };
        const z = (el) => Number(getComputedStyle(el).zIndex);
        return { why: z(sheetEl) > z(bar) ? '' : 'the canvas tool row stacks over the sheet', sheet: z(sheetEl), bar: z(bar) };
      });
      check('ideas: the sheet stacks over the canvas tool row', lay.why === '', JSON.stringify(lay));
      await p3.screenshot({ path: SHOTS + 'phone-06-ideas.png' });
      await sheet.getByRole('button', { name: 'Close' }).first().click();
      check('ideas: Close takes the sheet away', (await sheet.count()) === 0);
    }
    await ctx.close();
  }

  // ---- The owner, 2026-11-01: after a plan, the tabs had gone and the bar ran off the right ----
  // A long plan name widened the page; the phone then zoomed out and stretched its layout viewport, so
  // the fixed tabs sat below the bottom of the screen. The bar's Doing, Share and Admin were clipped.
  {
    const ctx = await browser.newContext({ ...PHONE, viewport: { width: 1280, height: 844 } });
    const p4 = await ctx.newPage();
    p4.on('pageerror', (e) => pageErrors.push(e.message));
    const click = (sel, text) => p4.evaluate(([q, t]) => { const el = [...document.querySelectorAll(q)].find((e) => !t || new RegExp(t, 'i').test(e.textContent)); el?.click(); return el != null; }, [sel, text]);
    await p4.goto(`${BASE}/${HARNESS.page}?scene=canvas&capability=steward`);
    await p4.waitForSelector('.drawing', { timeout: 240_000 });
    // At 1280 wide the bar has folded Doing into More (UI-SPEC "The bar"); a wide bar still has its own Doing.
    await click((await p4.locator('[data-testid=shell-doing]').count()) > 0 ? '[data-testid=shell-doing]' : '[data-testid=shell-more]');
    await click('[data-testid=doing-plan]');
    await click('.btn', 'New plan');
    await p4.locator('.plans-new input').first().fill('Swap the core switch in rack A-04 for the new Juniper EX4400 before Friday');
    await p4.locator('.plans-new input').first().press('Enter');
    await p4.waitForSelector('[data-testid=shell-task]', { timeout: 10_000 });
    await p4.setViewportSize({ width: 390, height: 844 });
    await p4.waitForSelector('.phone-tabs', { timeout: 10_000 });
    await p4.waitForTimeout(500);
    const fits = () => p4.evaluate(() => {
      const bar = document.querySelector('.shell-bar');
      const tabs = document.querySelector('.phone-tabs').getBoundingClientRect();
      return { page: document.documentElement.scrollWidth, bar: bar.scrollWidth, tabsBottom: Math.round(tabs.bottom), scale: window.visualViewport.scale };
    });
    // Against the phone's own size: a page that widens also stretches innerWidth and innerHeight with it.
    const PHONE_SIZE = { width: 390, height: 844 };
    let f = { ...(await fits()), ...PHONE_SIZE };
    check('plan open on a phone: nothing scrolls sideways', f.page <= f.width + 1, JSON.stringify(f));
    check('plan open on a phone: the bar fits, with Exit in reach', f.bar <= f.width + 1 && (await p4.locator('[data-testid=shell-task-exit]').isVisible()), JSON.stringify(f));
    check('plan open on a phone: the tabs are on the screen', f.tabsBottom <= f.height + 1, JSON.stringify(f));
    await p4.screenshot({ path: SHOTS + 'phone-07-plan-open.png' });
    await p4.locator('[data-testid=shell-task-exit]').click();
    await p4.waitForTimeout(500);
    f = { ...(await fits()), ...PHONE_SIZE };
    check('after the plan: the tabs are still on the screen', f.tabsBottom <= f.height + 1 && f.page <= f.width + 1, JSON.stringify(f));
    check('after the plan: the bar fits', f.bar <= f.width + 1, JSON.stringify(f));
    await p4.locator('[data-testid=shell-more]').click();
    const rows = (await p4.locator('.shell-popover__row').allInnerTexts()).join('|');
    check('after the plan: Doing and Share are in More', /Plan a change/.test(rows) && /Share/.test(rows), rows);
    await p4.locator('[data-testid=doing-plan]').click();
    await p4.waitForSelector('[data-testid=plans-band-close]', { timeout: 5_000 });
    await p4.locator('[data-testid=plans-band-close]').click();
    check('the plans band with no plan open has a Close that puts it away', (await p4.locator('[data-testid=plans-band]').count()) === 0);
    await p4.screenshot({ path: SHOTS + 'phone-08-after-plan.png' });
    await ctx.close();
  }

  // ---- Owner audit 2026-11-11: the bar was 721px wide on a 390px phone (Home), and past 760px it clipped ----
  {
    const fitsBar = (pg) => pg.evaluate(() => {
      const bar = document.querySelector('.shell-bar');
      return { page: document.documentElement.scrollWidth, bar: bar.scrollWidth, width: window.innerWidth };
    });
    const ctx = await browser.newContext(PHONE);
    const ph = await ctx.newPage();
    ph.on('pageerror', (e) => pageErrors.push(e.message));
    await ph.goto(`${BASE}/${HARNESS.page}?scene=home&capability=steward`);
    await ph.waitForSelector('.shell-bar', { timeout: 240_000 });
    await ph.waitForTimeout(800);
    let f = await fitsBar(ph);
    check('phone Home: the bar fits the screen', f.bar <= f.width + 1 && f.page <= f.width + 1, JSON.stringify(f));
    check('phone Home: the account is on the screen', await ph.evaluate(() => document.querySelector('.shell-account').getBoundingClientRect().right <= window.innerWidth));
    await ph.screenshot({ path: SHOTS + 'phone-09-home-bar.png' });
    await ctx.close();

    for (const width of [768, 1024]) {
      const c2 = await browser.newContext({ viewport: { width, height: 844 }, deviceScaleFactor: 2 });
      const tp = await c2.newPage();
      tp.on('pageerror', (e) => pageErrors.push(e.message));
      // The sample, which Checks finds things in ("Checks 8"). The estate scene this once used opens with no Checks
      // since the i72 scene fix, so there was nothing to wait on.
      await tp.goto(`${BASE}/${HARNESS.page}?scene=home&capability=steward`);
      await tp.waitForSelector('.home-sample', { timeout: 240_000 });
      await tp.locator('.home-sample button', { hasText: /Open sample/i }).click();
      await tp.waitForSelector('.drawing', { timeout: 240_000 });
      await tp.waitForTimeout(800);
      f = await fitsBar(tp);
      check(`${width}px: the bar fits the screen`, f.bar <= f.width + 1 && f.page <= f.width + 1, JSON.stringify(f));
      // The director's INV-6 drive, 2026-12-12: at 768 Checks opened by itself beside the canvas and left the
      // drawing 500px wide. At a tablet's width Checks waits on its tab, count showing, and the canvas fills its pane.
      await tp.waitForFunction(() => /Checks\s*\d/.test(document.querySelector('.dock-strip')?.textContent ?? ''), null, { timeout: 30_000 }).catch(() => {});
      await tp.waitForTimeout(500);
      const pane = await tp.evaluate(() => {
        const w = (q) => Math.round(document.querySelector(q)?.getBoundingClientRect().width ?? -1);
        return { tab: (document.querySelector('.dock-strip')?.textContent ?? '').replace(/\s+/g, ' ').trim(), body: w('.shell__body'), strip: w('.dock-strip'), drawing: w('.drawing .react-flow'), panel: document.querySelector('.dock-right .dock-slot')?.getBoundingClientRect().width ?? 0 };
      });
      check(`${width}px: Checks has findings and waits on its tab`, /Checks\s*[1-9]/.test(pane.tab) && pane.panel === 0, JSON.stringify(pane));
      check(`${width}px: the canvas fills its pane, beside only the tab strip`, pane.drawing >= pane.body - pane.strip - 1, JSON.stringify(pane));
      if (width === 768) await tp.screenshot({ path: SHOTS + 'tablet-03-canvas-fills.png' });
      check(`${width}px: the account is on the screen`, await tp.evaluate(() => document.querySelector('.shell-account').getBoundingClientRect().right <= window.innerWidth));
      if (width === 768) {
        const menu = tp.locator('[data-testid=views-menu]');
        check('768px: the views are one menu naming the current view', (await menu.count()) === 1 && /canvas/i.test(await menu.innerText()));
        await menu.click();
        const rows = (await tp.locator('.shell-popover__row').allInnerTexts()).join('|');
        check('768px: the menu lists the four views and Work', /Diagram/.test(rows) && /Canvas/.test(rows) && /Inventory/.test(rows) && /Sheet/.test(rows) && /Work/.test(rows), rows);
        await tp.screenshot({ path: SHOTS + 'tablet-01-views-menu.png' });
        await tp.keyboard.press('Escape');
      }
      await c2.close();
    }

    // The Find list draws the columns that fit; the table does not scroll sideways on a phone.
    const c3 = await browser.newContext(PHONE);
    const fp = await c3.newPage();
    fp.on('pageerror', (e) => pageErrors.push(e.message));
    await fp.goto(`${BASE}/${HARNESS.page}?scene=estate&scale=0.15&capability=steward`);
    await fp.waitForSelector('.inv-table__row', { timeout: 240_000 });
    const t = await fp.evaluate(() => {
      const s = document.querySelector('.inv-table__scroll');
      return { scroll: s.scrollWidth, client: s.clientWidth };
    });
    check('phone Find: the table fits its pane, no sideways scroll', t.scroll <= t.client + 1, JSON.stringify(t));
    await c3.close();

    // Sign-off ui-r1-narrow: one tab bar on a phone. With the Sheet chosen at a desk, Find is still the Inventory
    // face, its kinds in the picker at the top, and no Sheet tabs stacked above the phone's own.
    const c4 = await browser.newContext(PHONE);
    await c4.addInitScript(() => { try { localStorage.setItem('fathom.inventory.sheet', '1'); } catch { /* none */ } });
    const sp = await c4.newPage();
    sp.on('pageerror', (e) => pageErrors.push(e.message));
    await sp.goto(`${BASE}/${HARNESS.page}?scene=estate&scale=0.15&capability=steward`);
    await sp.waitForSelector('.inv-table__row', { timeout: 240_000 });
    check('phone Find with the Sheet chosen: no Sheet tabs, one tab bar', (await sp.locator('.inv-sheet-tabs').count()) === 0 && (await sp.locator('nav.phone-tabs').count()) === 1);
    const kindPicker = sp.getByLabel('Kind', { exact: true });
    check('phone Find with the Sheet chosen: the kinds are a picker at the top', (await kindPicker.isVisible()) && /Ports/.test((await kindPicker.locator('option').allInnerTexts()).join('|')));
    await kindPicker.selectOption('ports');
    await sp.waitForTimeout(300);
    check('phone Find: the picker changes the list', /Ports/.test(await sp.locator('.inv-head').first().innerText()));
    check('phone Find: the Sheet stays chosen for the desk', (await sp.evaluate(() => localStorage.getItem('fathom.inventory.sheet'))) === '1');
    await c4.close();
  }

  // ---- Sign-off ui-r1-narrow: Home at 768 and 1024 (the owner's walk, 2026-12-11: three columns, one word a line) ----
  for (const width of [390, 768, 1024, 1280]) {
    for (const scheme of width === 768 ? ['light', 'dark'] : ['light']) {
      const hc = await browser.newContext(width < 761 ? { ...PHONE, colorScheme: scheme } : { viewport: { width, height: 844 }, deviceScaleFactor: 2, colorScheme: scheme });
      const hp = await hc.newPage();
      hp.on('pageerror', (e) => pageErrors.push(e.message));
      await hp.goto(`${BASE}/${HARNESS.page}?scene=home&capability=steward&orgs=many`);
      await hp.waitForSelector('.home-sample', { timeout: 240_000 });
      await hp.waitForTimeout(600);
      const geo = await hp.evaluate(() => {
        const box = (q) => { const e = document.querySelector(q); if (e == null || e.getClientRects().length === 0 || getComputedStyle(e).display === 'none') return null; const r = e.getBoundingClientRect(); return { l: Math.round(r.left), r: Math.round(r.right), t: Math.round(r.top), b: Math.round(r.bottom), w: Math.round(r.width) }; };
        const shownAny = (q) => [...document.querySelectorAll(q)].some((e) => e.getClientRects().length > 0 && getComputedStyle(e).display !== 'none');
        return { page: document.documentElement.scrollWidth, centre: box('.home__centre'), panel: box('.home__panel'), picker: shownAny('.home__org-picker'), list: shownAny('.home__org-list') };
      });
      const tag = `${width}px${scheme === 'dark' ? ' dark' : ''}`;
      check(`Home ${tag}: nothing scrolls sideways`, geo.page <= width + 1, JSON.stringify(geo));
      if (width < 1200) {
        check(`Home ${tag}: Getting started, You and Help sit under the page, not beside it`, geo.panel != null && geo.panel.t >= geo.centre.b - 1 && geo.panel.l === geo.centre.l, JSON.stringify(geo));
      } else {
        check(`Home ${tag}: Getting started keeps its column beside the page`, geo.panel != null && geo.panel.l >= geo.centre.r - 1, JSON.stringify(geo));
      }
      if (width < 1000) {
        check(`Home ${tag}: the organisations are one picker above the page`, geo.picker && !geo.list, JSON.stringify(geo));
        check(`Home ${tag}: the page takes the whole width`, geo.centre.w >= width - 2, JSON.stringify(geo));
      } else {
        check(`Home ${tag}: the organisations are a list beside the page`, geo.list && !geo.picker, JSON.stringify(geo));
      }
      const over = await lieOver(hp, '.home-sample__picture', '.home-sample button');
      check(`Home ${tag}: the sample's drawing does not lie over Open sample`, over == null || !over.over, over?.said);
      await hp.screenshot({ path: SHOTS + `home-${width}${scheme === 'dark' ? '-dark' : ''}.png` });
      if (width < 1000) {
        const picker = hp.getByTestId('home-org-picker');
        await picker.selectOption({ label: 'Riverside clinic' });
        await hp.waitForTimeout(300);
        check(`Home ${tag}: picking an organisation opens it`, /Riverside clinic/.test(await hp.locator('.home__title').innerText()));
      }
      if (width < 1200 && scheme === 'light') {
        await hp.getByRole('tablist', { name: 'Home' }).getByRole('tab', { name: 'Work' }).click();
        await hp.waitForTimeout(300);
        check(`Home ${tag}: on another tab Getting started, You and Help are gone`, await hp.evaluate(() => { const e = document.querySelector('.home__panel'); return e == null || getComputedStyle(e).display === 'none'; }));
      }
      await hc.close();
    }
  }

  // ---- Sign-off ui-r1-narrow: the drawing fits when it opens on a phone and at a tablet's width ----
  for (const width of [390, 768, 820, 1024]) {
    const cc = await browser.newContext(width < 761 ? PHONE : { viewport: { width, height: 844 }, deviceScaleFactor: 2 });
    const cp = await cc.newPage();
    cp.on('pageerror', (e) => pageErrors.push(e.message));
    await cp.goto(`${BASE}/${HARNESS.page}?scene=home&capability=steward`);
    await cp.waitForSelector('.home-sample', { timeout: 240_000 });
    await cp.locator('.home-sample button', { hasText: /Open sample/i }).click();
    if (width < 761) {
      await cp.waitForSelector('.phone-tabs', { timeout: 60_000 });
      await cp.locator('.phone-tabs button', { hasText: /canvas/i }).click();
    }
    await cp.waitForSelector('.drawing .react-flow__node', { timeout: 60_000 });
    await cp.waitForTimeout(1500);
    // The opening camera, read twice: as it opens, and again once the offline strip has pushed the pane down.
    const assertOpen = async (when) => {
      const fit = await cp.evaluate(() => {
        const pane = document.querySelector('.drawing .react-flow').getBoundingClientRect();
        const nodes = [...document.querySelectorAll('.drawing .react-flow__node')].filter((n) => /^(rack|surface):/.test(n.dataset.id ?? ''));
        const out = nodes.filter((n) => { const r = n.getBoundingClientRect(); return r.left < pane.left - 1 || r.right > pane.right + 1 || r.top < pane.top - 1 || r.bottom > pane.bottom + 1; }).map((n) => n.dataset.id);
        return { count: nodes.length, out };
      });
      if (width < 761) {
        // Sign-off batch 5 (A): a phone opens at a readable zoom on the first rack, clear of the zoom bar and the docked card.
        const open = await cp.evaluate(() => {
          const pane = document.querySelector('.drawing .react-flow').getBoundingClientRect();
          const rack = document.querySelector('.drawing .react-flow__node[data-id^="rack:"]')?.getBoundingClientRect();
          const bar = document.querySelector('[aria-label="Zoom"], .zoom-buttons, [data-testid="zoom-buttons"]')?.getBoundingClientRect();
          const card = document.querySelector('[data-testid="ready-questions"]')?.getBoundingClientRect();
          const inPane = rack != null && rack.left >= pane.left - 1 && rack.right <= pane.right + 1 && rack.top >= pane.top - 1 && rack.bottom <= pane.bottom + 1;
          const clear = (b) => b == null || rack == null || b.top >= rack.bottom || b.bottom <= rack.top;
          return { inPane, width: rack?.width, clearOfBar: clear(bar), clearOfCard: clear(card), card: card != null };
        });
        check(`390px, ${when}: the first rack is on screen at a readable size, clear of the zoom bar and the question card`, open.inPane && open.width > 200 && open.clearOfBar && open.clearOfCard, JSON.stringify(open));
      } else check(`${width}px, ${when}: every rack, wall and desk box is inside the viewport`, fit.count >= 4 && fit.out.length === 0, JSON.stringify(fit));
    };
    await assertOpen('as it opens');
    await cp.screenshot({ path: SHOTS + (width < 761 ? 'phone-10-canvas-fits.png' : `tablet-02-canvas-fits-${width}.png`) });
    if (width === 390 || width === 820) {
      await cc.setOffline(true);
      await cp.waitForSelector('[data-testid="live-down"]', { timeout: 20_000 }).catch(() => {});
      await cp.waitForTimeout(1500);
      await assertOpen('with the offline notice up');
    }
    await cc.close();
  }

  // ---- Verify (ADR-0094, VER-2 and VER-3): count a rack on a phone, then accept the count at a desk ----
  // The backend here is the harness's in-memory stand-in for the server's counts routes (drive-lib/harness.tsx), so this
  // proves the client end to end; the server's own side is proved by crates/fathom-server's counts tests.
  {
    const vctx = await browser.newContext(PHONE);
    const vp = await vctx.newPage();
    vp.on('pageerror', (e) => pageErrors.push(e.message));
    const vshot = async (name) => { await vp.screenshot({ path: SHOTS + name }); console.log('    wrote ' + SHOTS + name); };
    await vp.goto(`${BASE}/${HARNESS.page}?scene=verify&capability=steward`);
    await vp.waitForSelector('.phone-tabs', { timeout: 240_000 });
    await vp.waitForSelector('.inv-table__row', { timeout: 60_000 });
    const ids = await vp.evaluate(() => window.__verifyIds__);
    const vorigin = new URL(BASE).origin;
    const label = (id) => `${vorigin}/scan#design-drive/${id}`;
    check('verify: the seeded closet has its racks, boxes, shelf and store', Boolean(ids.r1 && ids.r2 && ids.a && ids.b && ids.c && ids.shelf && ids.store), JSON.stringify(ids));

    // Scan a rack label: the rack's page opens and Verify is offered beside it.
    await vp.locator('.phone-tabs button', { hasText: /scan/i }).click();
    await vp.waitForSelector('.phone-scan', { timeout: 5_000 });
    await vp.getByLabel('Or type the label or serial').fill(label(ids.r1));
    await vp.getByRole('button', { name: 'Go', exact: true }).click();
    await vp.waitForSelector('[data-testid=verify-offer]', { timeout: 10_000 });
    check('verify: scanning a rack label opens the rack and offers Verify this rack', (await vp.locator('.inv-page').count()) > 0 && (await vp.getByRole('button', { name: 'Verify this rack' }).count()) > 0);
    check('verify: with no count open there is no "Count it in"', (await vp.getByRole('button', { name: /Count it in/ }).count()) === 0);
    await vshot('verify-01-offer.png');

    // Count mode: the Scan sheet stays open.
    await vp.locator('[data-testid=verify-offer]').getByRole('button', { name: 'Verify this rack' }).click();
    const sheet = vp.getByRole('dialog', { name: 'Counting R1' });
    await sheet.waitFor({ timeout: 10_000 });
    check('verify: the count of the rack starts, and the server holds it open', (await vp.evaluate(() => window.__counts__.map((c) => [c.scopeKind, c.state].join(':')))).join() === 'rack:open');
    check('verify: the tally starts at 0 of 3 (two devices and a shelf are expected)', /0 of 3 seen/.test(await vp.locator('[data-testid=verify-tally]').innerText()));
    const rowsNow = () => vp.locator('[data-testid=verify-rows] li').count();
    const read = async (text, wantRows) => {
      await vp.getByLabel('Or type the label or serial').fill(text);
      await vp.getByRole('button', { name: 'Go', exact: true }).click();
      await vp.waitForFunction((n) => document.querySelectorAll('[data-testid=verify-rows] li').length === n, wantRows, { timeout: 5_000 }).catch(() => {});
    };
    await read(label(ids.a), 1);
    await read('SN-CCC-3', 2);
    await read('MYSTERY-9', 3);
    await read(label(ids.a), 4);
    const rowTexts = await vp.locator('[data-testid=verify-rows] li').allInnerTexts();
    const said = (bucket) => rowTexts.some((t) => t.toUpperCase().includes(bucket.toUpperCase()));
    check('verify: one read in each bucket, in plain words', said('Found') && said('Somewhere else') && said('Not in Fathom') && said('Already counted'), rowTexts.join(' || '));
    check('verify: the misplaced box says where the records put it', rowTexts.some((t) => /fw-c is down as .* R2 .* U30/.test(t)), rowTexts.join(' || '));
    check('verify: the stranger is shown as read', rowTexts.some((t) => t.includes('MYSTERY-9')));
    check('verify: the running tally says 1 of 3 seen, 1 somewhere else, 1 not in Fathom', /1 of 3 seen · 1 somewhere else · 1 not in Fathom/.test(await vp.locator('[data-testid=verify-tally]').innerText()), await vp.locator('[data-testid=verify-tally]').innerText());
    check('verify: every read but the repeat of a stranger reached the server with its bucket', (await vp.evaluate(() => window.__counts__[0].scans.map((s) => s.bucket).join())) === 'found,elsewhere,unknown,repeat');
    check('verify: nothing scrolls sideways in count mode', await vp.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1));
    await vshot('verify-02-counting.png');
    await vp.emulateMedia({ colorScheme: 'dark' });
    await vshot('verify-02-counting-dark.png');
    await vp.emulateMedia({ colorScheme: 'light' });

    // No signal: said plainly, and nothing kept.
    await vp.evaluate(() => { window.__noSignal__ = true; });
    await vp.getByLabel('Or type the label or serial').fill('SN-BBB-2');
    await vp.getByRole('button', { name: 'Go', exact: true }).click();
    await vp.waitForSelector('.phone-scan__message', { timeout: 5_000 });
    check('verify: with no signal the sheet says so, and keeps nothing on the phone', /could not be reached.*Nothing was kept on this phone/.test(await vp.locator('.phone-scan__message').innerText()) && (await rowsNow()) === 4);
    check('verify: the failed read is not on the server either', (await vp.evaluate(() => window.__counts__[0].scans.length)) === 4);
    await vshot('verify-03-no-signal.png');
    await vp.evaluate(() => { window.__noSignal__ = false; });

    // Finish: Not seen is what was expected and not met.
    await vp.getByRole('button', { name: 'Finish the count' }).click();
    await vp.waitForSelector('[data-testid=verify-finished]', { timeout: 10_000 });
    check('verify: Finish says 1 of 3 seen', /R1: 1 of 3 seen/.test(await vp.locator('[data-testid=verify-finished]').innerText()));
    const notSeen = await vp.locator('[data-testid=verify-not-seen] li').allInnerTexts();
    check('verify: Not seen lists sw-b and the shelf, each as "Mark missing?"', notSeen.length === 2 && notSeen.every((t) => /Mark missing\?/i.test(t)) && notSeen.some((t) => t.includes('sw-b')) && notSeen.some((t) => t.includes('Shelf 1')), notSeen.join(' || '));
    check('verify: the count reached the server finished, with four scans', (await vp.evaluate(() => window.__counts__[0].state + ':' + window.__counts__[0].scans.length)) === 'finished:4');
    await vshot('verify-04-finished.png');
    await vp.getByRole('button', { name: 'Done' }).click();
    check('verify: Done leaves the sheet; the design is untouched', (await vp.locator('.phone-scan').count()) === 0 && (await vp.evaluate(() => window.__saveCount__)) === 0);

    // At a desk: review and accept.
    await vp.setViewportSize({ width: 1440, height: 900 });
    await vp.waitForTimeout(400);
    check('desk: the side list has Counts with 1 waiting', /Counts\s*1/.test((await vp.locator('.inventory-place__rail').innerText()).replace(/\n/g, '')));
    await vp.locator('.inventory-place__rail button', { hasText: /^Counts/ }).click();
    await vp.waitForSelector('[data-testid=count-row]', { timeout: 10_000 });
    check('desk: Counts lists the count waiting for review', /Counts waiting for review \(1\)/i.test(await vp.locator('.verify-list').innerText()));
    await vp.locator('[data-testid=count-row] button', { hasText: /Count of rack R1/ }).click();
    await vp.waitForSelector('[data-testid=count-page]', { timeout: 10_000 });
    const pageText = await vp.locator('[data-testid=count-page]').innerText();
    check('desk: the count says who and what', /Count of rack R1/i.test(pageText) && /Counted by You/.test(pageText), pageText.slice(0, 160));
    check('desk: rows by bucket: Found, Somewhere else, Not in Fathom, Not seen', ['Found (1)', 'Somewhere else (1)', 'Not in Fathom (1)', 'Not seen (2)'].every((h) => pageText.toLowerCase().includes(h.toLowerCase())), pageText.slice(0, 400));
    check('desk: Somewhere else says where the records put it, and the stranger stays listed', /The records put it at .* R2 .* U30/.test(pageText) && pageText.includes('MYSTERY-9'));
    await vp.screenshot({ path: SHOTS + 'verify-05-desk-count.png' });
    await vp.emulateMedia({ colorScheme: 'dark' });
    await vp.screenshot({ path: SHOTS + 'verify-05-desk-count-dark.png' });
    await vp.emulateMedia({ colorScheme: 'light' });

    const batchesBefore = await vp.evaluate(() => window.__savedBatches__());
    await vp.getByLabel('Note that fw-c was seen in R1').check();
    await vp.getByLabel('Mark sw-b missing').check();
    await vp.getByLabel('Mark Shelf 1 missing').check();
    check('desk: Accept ticked counts the ticks', (await vp.getByRole('button', { name: /Accept ticked \(3\)/ }).count()) === 1);
    await vp.getByRole('button', { name: /Accept ticked/ }).click();
    await vp.waitForSelector('[data-testid=count-done]', { timeout: 15_000 });
    const after = await vp.evaluate(() => ({
      batches: window.__savedBatches__(),
      c: window.__savedNotes__('fw-c'),
      b: window.__savedNotes__('sw-b'),
      shelf: window.__savedNotes__('R1'),
      missing: window.__savedMissing__(),
      state: window.__counts__[0].state,
      saves: window.__saveCount__,
    }));
    check('desk: accepting saved ONE undo step', after.batches === batchesBefore + 1 && after.saves === 1, JSON.stringify(after));
    check('desk: the misplaced box carries "Seen in R1 on <date> by <name>"', after.c.length === 1 && /^Seen in R1 on \d{4}-\d\d-\d\d by Drive User$/.test(after.c[0]), JSON.stringify(after.c));
    check('desk: the missing box and shelf are marked not found, with the day of the count', after.missing.length === 2 && ['sw-b', 'Shelf 1'].every((n) => after.missing.some((m) => m.startsWith(`${n} `) && /^\d{4}-\d\d-\d\d$/.test(m.slice(n.length + 1)))), JSON.stringify(after.missing));
    check('desk: a thing that was marked gets no "Not seen" note', after.b.length === 0 && after.shelf.length === 0, JSON.stringify([after.b, after.shelf]));
    check('desk: the server then marks the count accepted', after.state === 'accepted');
    check('desk: the page says it was accepted, and no decisions are left', /Accepted/i.test(await vp.locator('[data-testid=count-done]').innerText()) && (await vp.getByRole('button', { name: /Accept all/ }).count()) === 0);
    await vp.screenshot({ path: SHOTS + 'verify-06-desk-accepted.png' });

    // One Undo takes the note and both marks back.
    await vp.locator('[data-testid=bar-undo]').click();
    await vp.waitForFunction(() => window.__savedBatches__() >= 0, null, { timeout: 5_000 });
    await vp.waitForTimeout(1500);
    const undone = await vp.evaluate(() => ({ c: window.__savedNotes__('fw-c'), b: window.__savedNotes__('sw-b'), r: window.__savedNotes__('R1'), m: window.__savedMissing__() }));
    check('desk: one Undo takes the note and both marks back', undone.c.length === 0 && undone.b.length === 0 && undone.r.length === 0 && undone.m.length === 0, JSON.stringify(undone));
    await vctx.close();

    // A reader sees their own count read-only.
    const rctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const rp = await rctx.newPage();
    rp.on('pageerror', (e) => pageErrors.push(e.message));
    await rp.goto(`${BASE}/${HARNESS.page}?scene=verify&capability=read`);
    await rp.waitForSelector('.drawing', { timeout: 240_000 });
    await rp.locator('.shell-bar__tab', { hasText: /^Inventory$/i }).first().click();
    await rp.waitForSelector('.inv-table__row', { timeout: 60_000 });
    await rp.evaluate(() => {
      const ids = window.__verifyIds__;
      window.__counts__.push({ id: '01JCOUNT0000000000000000R1', scope: ids.r1, scopeKind: 'rack', note: '', startedBy: window.__driveActors__.me, createdAt: Date.now(), state: 'finished', finishedAt: Date.now(), decidedBy: null, decidedAt: null, version: 2, scans: [{ id: '01JSCAN00000000000000000R1', countId: '01JCOUNT0000000000000000R1', bucket: 'found', node: ids.a, read: 'x', scannedBy: window.__driveActors__.me, scannedByName: 'Drive User', createdAt: Date.now() }] });
      window.location.hash = 'inventory?k=counts&o=01JCOUNT0000000000000000R1';
    });
    await rp.waitForSelector('[data-testid=count-page]', { timeout: 10_000 });
    check('reader: their own count is read-only: no tick boxes, no Accept, no Dismiss', (await rp.locator('[data-testid=count-page] input[type=checkbox]').count()) === 0 && (await rp.getByRole('button', { name: /Accept|Dismiss/ }).count()) === 0 && /Someone who can draw will review this/.test(await rp.locator('[data-testid=count-page]').innerText()));
    await rctx.close();
  }

  // ---- A computer is unchanged ----
  {
    const desk = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const p2 = await desk.newPage();
    p2.on('pageerror', (e) => pageErrors.push(e.message));
    await p2.goto(`${BASE}/${HARNESS.page}?scene=estate&scale=0.15&capability=steward`);
    await p2.waitForSelector('.drawing', { timeout: 240_000 });
    check('desk: a design still opens on the canvas', (await p2.locator('.drawing').count()) > 0);
    check('desk: no phone tabs', (await p2.locator('.phone-tabs').count()) === 0);

    // Print labels from ticked rows: cables get one label per end.
    await p2.locator('.shell-bar__tab', { hasText: /^Inventory$/i }).first().click();
    await p2.waitForSelector('.inv-table__row', { timeout: 60_000 });
    await p2.evaluate(() => { window.location.hash = 'inventory?k=cables'; });
    await p2.waitForTimeout(800);
    const boxes = p2.locator('.inv-table__row .inv-table__check input[type=checkbox]');
    await boxes.nth(0).check();
    await boxes.nth(1).check();
    await p2.getByRole('button', { name: 'Print labels' }).click();
    await p2.waitForSelector('.labels-preview', { timeout: 5_000 });
    check('labels: two cables give four labels', (await p2.locator('.labels-preview .label').count()) === 4, String(await p2.locator('.labels-preview .label').count()));
    check('labels: cables default to a wrap, one a page, with the name and no code', (await p2.locator('.labels-page').count()) === 4 && (await p2.locator('.labels-preview .label--wrap').count()) === 4 && (await p2.locator('.labels-preview .label svg').count()) === 0);
    await p2.screenshot({ path: SHOTS + 'labels-00-wrap.png' });
    await p2.locator('.labels-preview select').first().selectOption('wrap-18');
    check('labels: an 18 mm wrap is offered for cables, one a page', (await p2.locator('.labels-preview .label--wrap').count()) === 4);
    await p2.screenshot({ path: SHOTS + 'labels-00-wrap-18.png' });
    {
      const [download] = await Promise.all([
        p2.waitForEvent('download', { timeout: 5_000 }),
        p2.getByRole('button', { name: 'Download for Brother app (.csv)' }).click(),
      ]);
      const csvPath = await download.path();
      const { readFileSync } = await import('node:fs');
      const lines = readFileSync(csvPath, 'utf8').trim().split('\r\n');
      check('labels: the Brother .csv has a header and one row per cable', download.suggestedFilename() === 'cable-labels.csv' && lines[0] === 'Label,From,To,Cable,Link' && lines.length === 3, lines.join(' | '));
      check('labels: the Brother .csv writes the ends as "A-1 > B-2"', / > /.test(lines[1] ?? '') && !(lines[1] ?? '').includes(' · '), lines[1]);
    }
    // On a phone: the bar's controls fit the screen, nothing scrolls sideways, and each control is big
    // enough to tap.
    await p2.setViewportSize({ width: 390, height: 844 });
    await p2.waitForTimeout(200);
    {
      const fit = await p2.evaluate(() => {
        const root = document.querySelector('.labels-preview');
        const bar = [...document.querySelectorAll('.labels-preview__bar button, .labels-preview__bar select')];
        return {
          sideways: root.scrollWidth - root.clientWidth,
          outside: bar.filter((el) => { const r = el.getBoundingClientRect(); return r.left < 0 || r.right > window.innerWidth; }).length,
          small: bar.filter((el) => el.getBoundingClientRect().height < 40).length,
        };
      });
      check('labels on a phone: nothing scrolls sideways and every control fits and is tappable', fit.sideways <= 0 && fit.outside === 0 && fit.small === 0, JSON.stringify(fit));
    }
    await p2.screenshot({ path: SHOTS + 'labels-00-phone.png' });
    await p2.setViewportSize({ width: 1440, height: 900 });
    await p2.locator('.labels-preview select').first().selectOption('flag-24');
    check('labels: a flag carries the code on both faces', (await p2.locator('.labels-preview .label--flag svg path').count()) === 8);
    await p2.screenshot({ path: SHOTS + 'labels-00-flag.png' });
    await p2.locator('.labels-preview select').first().selectOption('tze-24');
    check('labels: each tape label carries a drawn code', (await p2.locator('.labels-preview .label svg path').count()) === 4);
    check('labels: 24 mm P-touch tape is one label a page', (await p2.locator('.labels-page').count()) === 4);
    await p2.screenshot({ path: SHOTS + 'labels-01-tape.png' });
    await p2.locator('.labels-preview select').first().selectOption('a4');
    check('labels: A4 puts all four on one sheet', (await p2.locator('.labels-page').count()) === 1);
    await p2.screenshot({ path: SHOTS + 'labels-02-a4.png' });
    await p2.emulateMedia({ media: 'print' });
    check('labels: printing shows only the labels', !(await p2.evaluate(() => { const r = document.getElementById('root'); return r && getComputedStyle(r).display !== 'none'; })) && (await p2.locator('.labels-preview__bar').isHidden()));
    await p2.screenshot({ path: SHOTS + 'labels-03-print.png' });
    await p2.emulateMedia({ media: 'screen' });
    await p2.getByRole('button', { name: 'Close' }).click();
    check('labels: Close takes the preview away', (await p2.locator('.labels-preview').count()) === 0);
    await desk.close();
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
