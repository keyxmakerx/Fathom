// INV-6: the polish pass. Opens every Inventory kind, and the first page in each, at desktop (1440), tablet
// (768) and phone (390), in light and dark, and checks four things a person would see as unfinished: the
// Inventory runs off the side, a control has no name, a label is cut without an ellipsis, or two controls lie
// over each other. Every screen is saved, so the look can be judged by eye as well.
// Usage: node scripts/drive-inventory-polish.mjs  (FATHOM_SHOTS picks the screenshot dir;
// FATHOM_POLISH_SIZES=phone,tablet narrows the sizes; FATHOM_POLISH_KINDS=networks,vlans the kinds;
// FATHOM_POLISH_SCENE=ipam seeds another harness scene (default estate); FATHOM_POLISH_REPORT=1 reports without failing)
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { execFileSync, spawn } from 'node:child_process';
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
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots')}/polish/`;
mkdirSync(SHOTS, { recursive: true });
const REPORT_ONLY = !!process.env.FATHOM_POLISH_REPORT;

// The kinds as the side list names them (kinds.ts KIND_GROUPS).
const KINDS = ['devices', 'ports', 'parts', 'racks', 'cables', 'models', 'tags', 'networks', 'prefixes', 'vlans',
  'addresses', 'firmware', 'passwords', 'issues', 'counts', 'everywhere'];
const ONLY = process.env.FATHOM_POLISH_KINDS?.split(',');
const SCENE = process.env.FATHOM_POLISH_SCENE ?? 'estate';
const TAG = SCENE === 'estate' ? '' : `${SCENE}-`;
const SIZES = {
  desktop: { viewport: { width: 1440, height: 900 } },
  tablet: { viewport: { width: 768, height: 1024 }, hasTouch: true },
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true },
};
const wanted = (process.env.FATHOM_POLISH_SIZES ?? 'desktop,tablet,phone').split(',');

const HARNESS = harnessFiles(CLIENT);
if (!existsSync(CLIENT + '/public/engine/fathom_wasm.wasm')) {
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
for (const f of [HARNESS.html, HARNESS.tsx, HARNESS.seed, HARNESS.catalogue]) {
  if (existsSync(f)) {
    console.error(`refusing to run: ${f} already exists; remove it first`);
    process.exit(2);
  }
}
writeFileSync(HARNESS.html, `<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>Fathom — Inventory polish (throwaway, not shipped)</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="${HARNESS.script}"></script>
  </body>
</html>
`);
copyHarness(DRIVE_LIB + '/harness.tsx', HARNESS.tsx, HARNESS);
copyFileSync(DRIVE_LIB + '/seed.ts', HARNESS.seed);
copyFileSync(DRIVE_LIB + '/catalogue.json', HARNESS.catalogue);

/** What is unfinished on the screen now, inside the Inventory only (the shell's bars are their own business). */
function survey() {
  const root = document.querySelector('.inventory-place');
  if (!root) return { missing: true };
  const edge = root.getBoundingClientRect().right;
  const seen = (el) => {
    const r = el.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) return false;
    // checkVisibility also says no inside a closed fold (<details>), whose contents still have boxes.
    return el.checkVisibility({ opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true });
  };
  const say = (el) => {
    const c = typeof el.className === 'string' && el.className ? '.' + el.className.split(' ')[0] : el.tagName.toLowerCase();
    const t = (el.getAttribute('aria-label') || el.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 30);
    return t ? `${c} "${t}"` : c;
  };
  // A box that scrolls sideways may hold things past its edge: a wide table scrolls by design.
  const scrollerOf = (el) => {
    for (let p = el.parentElement; p && p !== root; p = p.parentElement) {
      const o = getComputedStyle(p).overflowX;
      if (o === 'auto' || o === 'scroll') return p;
    }
    return null;
  };
  const inScroller = (el) => scrollerOf(el) != null;
  const all = [...root.querySelectorAll('*')].filter((el) => seen(el));
  const wide = all.filter((el) => !inScroller(el) && el.getBoundingClientRect().right > edge + 1).map(say);
  // But a sentence is read, not scrolled to: one that starts in view and runs past its box's edge is cut.
  const sentences = all.filter((el) => !el.matches('td, th') && el.matches('p, [class*=empty], [class*=__none], [class*=__muted], [class*=__footnote]'))
    .filter((el) => {
      const box = scrollerOf(el)?.getBoundingClientRect() ?? root.getBoundingClientRect();
      const r = el.getBoundingClientRect();
      return r.left < box.right && r.right > Math.min(box.right, edge) + 1;
    })
    .map(say);

  const controls = all.filter((el) => el.matches('button, [role=button], [role=tab], a[href], input:not([type=hidden]), select, textarea'));
  const nameOf = (el) => {
    const lab = el.getAttribute('aria-label') || el.getAttribute('title');
    if (lab && lab.trim()) return lab.trim();
    const by = el.getAttribute('aria-labelledby');
    if (by) return by.split(' ').map((id) => document.getElementById(id)?.textContent ?? '').join(' ').trim();
    if (el.matches('input, select, textarea')) {
      if (el.labels && el.labels.length) return [...el.labels].map((l) => l.textContent).join(' ').trim();
      return (el.getAttribute('placeholder') || '').trim();
    }
    return (el.textContent || '').trim();
  };
  const unnamed = controls.filter((el) => !nameOf(el)).map(say);

  // A label cut short: text wider than its box, clipped, with no ellipsis to say so.
  const cut = all
    .filter((el) => el.matches('button, [role=tab], [role=columnheader], label, h1, h2, h3, h4, legend, .inv-page__title, .inv-chip, th'))
    .filter((el) => !el.closest('.inv-table__body, [role=rowgroup]:not(:first-child)'))
    .filter((el) => {
      const s = getComputedStyle(el);
      const clips = s.overflowX !== 'visible' || s.overflow !== 'visible';
      return el.scrollWidth > el.clientWidth + 1 && clips && s.textOverflow !== 'ellipsis' && el.clientWidth > 0;
    })
    .map((el) => `${say(el)} ${el.scrollWidth}>${el.clientWidth}`);

  // Two controls lying over each other, outside the table (whose cells are a grid of their own).
  const boxes = controls.filter((el) => !inScroller(el) && !el.closest('[role=grid], [role=menu], [role=dialog], .inv-find__panel'))
    .map((el) => ({ el, r: el.getBoundingClientRect() }));
  const over = [];
  for (let i = 0; i < boxes.length; i += 1) {
    for (let j = i + 1; j < boxes.length; j += 1) {
      const a = boxes[i];
      const b = boxes[j];
      if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
      const x = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left);
      const y = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
      if (x > 2 && y > 2) {
        if (!over.length) a.el.setAttribute('data-polish-over', '');
        over.push(`${say(a.el)} / ${say(b.el)}`);
      }
    }
  }
  return { scrollW: root.scrollWidth, w: root.clientWidth, wide: wide.slice(0, 4), sentences: [...new Set(sentences)].slice(0, 4), unnamed: [...new Set(unnamed)].slice(0, 6), cut: [...new Set(cut)].slice(0, 6), over: over.slice(0, 4) };
}

let vite = null;
let browser = null;
const findings = [];
try {
  vite = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let viteLog = '';
  vite.stdout.on('data', (d) => { viteLog += d; });
  vite.stderr.on('data', (d) => { viteLog += d; });
  const up = await waitForServer(`${BASE}/${HARNESS.page}`, 30_000);
  check('client dev server answers', up, up ? '' : viteLog.slice(-1500));
  if (!up) throw new Error('dev server did not come up');
  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const pageErrors = [];

  for (const size of wanted) {
    for (const scheme of ['light', 'dark']) {
      const ctx = await browser.newContext({ ...SIZES[size], colorScheme: scheme });
      const page = await ctx.newPage();
      page.on('pageerror', (e) => pageErrors.push(`${size}/${scheme}: ${e.message}`));
      await page.goto(`${BASE}/${HARNESS.page}?scene=${SCENE}&scale=1#inventory?k=devices`);
      await page.waitForSelector('.drawing, .inventory-place, .react-flow__pane', { timeout: 90_000 }).catch(async (e) => {
        await page.screenshot({ path: `${SHOTS}${TAG}${size}-${scheme}-stopped-here.png` });
        console.log('    page errors so far: ' + pageErrors.join(' | ').slice(0, 600));
        throw e;
      });
      if (!(await page.locator('.inventory-place').count())) {
        // A tablet folds the views into one menu naming the view you are on.
        const menu = page.getByTestId('views-menu');
        const reach = (await menu.count())
          ? menu.click().then(() => page.getByTestId('view-inventory').click())
          : page.getByRole('tab', { name: 'Inventory', exact: true }).click({ timeout: 120_000 });
        await reach.catch(async (e) => {
          await page.screenshot({ path: `${SHOTS}${size}-${scheme}-stopped-here.png` });
          throw e;
        });
      }
      await page.waitForSelector('.inventory-place', { timeout: 60_000 });
      const go = (kind) => page.evaluate((k) => {
        history.pushState(null, '', `#inventory?k=${k}`);
        window.dispatchEvent(new PopStateEvent('popstate'));
      }, kind);
      const judge = async (where) => {
        await page.waitForTimeout(250);
        const s = await page.evaluate(survey);
        await page.screenshot({ path: `${SHOTS}${TAG}${size}-${scheme}-${where}.png` });
        const bad = [];
        if (s.missing) bad.push('no Inventory on the screen');
        else {
          if (s.scrollW > s.w + 1 || s.wide.length) bad.push(`runs off the side ${s.scrollW}>${s.w} ${s.wide.join(', ')}`);
          if (s.sentences.length) bad.push(`sentence out of view: ${s.sentences.join(', ')}`);
          if (s.unnamed.length) bad.push(`unnamed: ${s.unnamed.join(', ')}`);
          if (s.cut.length) bad.push(`cut: ${s.cut.join(', ')}`);
          if (s.over.length) {
            bad.push(`overlap: ${s.over.join(', ')}`);
            const at = page.locator('[data-polish-over]').first();
            await at.scrollIntoViewIfNeeded().catch(() => {});
            await page.screenshot({ path: `${SHOTS}${TAG}${size}-${scheme}-${where}-overlap.png` });
            await page.evaluate(() => document.querySelectorAll('[data-polish-over]').forEach((e) => e.removeAttribute('data-polish-over')));
          }
        }
        if (bad.length) findings.push(`${TAG}${size}/${scheme}/${where}: ${bad.join(' | ')}`);
        return bad;
      };
      for (const kind of KINDS.filter((k) => !ONLY || ONLY.includes(k))) {
        await go(kind);
        await page.waitForTimeout(400);
        const bad = await judge(kind);
        if (!REPORT_ONLY) check(`${size} ${scheme}: ${kind} list is finished`, bad.length === 0, bad.join(' | '));
        // The first thing's own page, where the kind has pages.
        const row = page.locator('.inv-table__row').first();
        if (await row.count()) {
          await row.locator('[role=gridcell]').nth(1).click().catch(() => {});
          const opened = await page.waitForSelector('.inv-page', { timeout: 4_000 }).then(() => true, () => false);
          if (opened) {
            const badPage = await judge(`${kind}-page`);
            if (!REPORT_ONLY) check(`${size} ${scheme}: a ${kind} page is finished`, badPage.length === 0, badPage.join(' | '));
          }
        }
      }
      await ctx.close();
    }
  }
  console.log(`\n${findings.length} screens with findings:\n  ` + findings.join('\n  '));
  check('no uncaught page errors', pageErrors.length === 0, pageErrors.slice(0, 3).join(' | '));
} finally {
  if (browser) await browser.close().catch(() => {});
  if (vite) {
    vite.kill();
    try { execFileSync('fuser', ['-k', `${PORT}/tcp`]); } catch { /* nothing was listening */ }
  }
  for (const f of [HARNESS.html, HARNESS.tsx, HARNESS.seed, HARNESS.catalogue]) if (existsSync(f)) rmSync(f);
  check('harness files removed', ![HARNESS.html, HARNESS.tsx, HARNESS.seed, HARNESS.catalogue].some(existsSync));
}
console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
