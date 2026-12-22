// The estate scene drawn right (#72, the i72 plan, 12 December 2026). The bulk estate (1,992 devices over five
// sites) opened from a production build, and the camera set to the places card i72 and its re-checks looked at:
// LON1 row B at 78 % (the card's view), the core rack LON1-A01 at 35 % and 80 %, and the whole estate. At each:
//
//   * fix 1: no cable drawn whole spans more than four rack pitches: a far-away cable is stubs with tags
//     (ADR-0061 line 83), not a rope across the hall.
//   * fix 4: drawing only what is on screen (on, as shipped, at 800 devices) leaves out nothing drawn on screen:
//     a second page draws everything, both pan across the estate in the same steps, and at each stop every cable
//     with a drawn point on screen, and every tag, on the second is in the first.
//   * fix 3: no two tags on screen overlap, and no tag names a rack its own stub sits beside (a cable inside one
//     rack is never stubbed; an end off screen has no tag). Below 25 % there are no tags at all.
//   * #72's budgets, on one data hall (LON1 as one design, fix 6): select, a one-device rename and wheel ticks,
//     timed by bench-drawing.mjs, each within its budget (`BUDGETS`). CI runs this drive.
//
// Pictures of each place go to FATHOM_SHOTS (default /tmp/fathom-shots/estate), for the look card.
//
//   node scripts/drive-estate.mjs
// Needs what bench-drawing.mjs needs: bash scripts/build-wasm.sh, `npm ci` in client/.
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { openBuiltHarness } from './drive-lib/builtHarness.mjs';

const SHOTS = process.env.FATHOM_SHOTS ?? '/tmp/fathom-shots/estate';
const HERE = dirname(fileURLToPath(import.meta.url));
/** #72's budgets (its issue body: select 0.2 s, a one-device edit 0.3 s, and a smooth wheel), median of 3, in ms. A
 * smooth wheel is taken as a tick drawn within 150 ms, inside a zoom band or across one. */
const BUDGETS = { 'select a device': 200, 'edit (rename one device)': 300, 'wheel, inside a band': 150, 'wheel, across a band': 150 };
/** A wheel tick's time is its own cost plus whatever else the shared runner was doing (#509: median 155-198 ms on
 * five unrelated branches, 80-276 ms between ticks of one run, every one green on re-run). The noise only adds, so
 * the cost of the tick is its lower quartile (the fastest tick when there are few), judged against the budget; a
 * slowdown in the drawing moves every tick, and so this. A slowdown that hits most ticks hard shows in the median,
 * which has to stay inside `WHEEL_MEDIAN_FACTOR` times the budget. */
const WHEEL_MEDIAN_FACTOR = 1.5;
const WHEELS = new Set(['wheel, inside a band', 'wheel, across a band']);
const lowerQuartile = (xs) => [...xs].sort((a, b) => a - b)[Math.floor((xs.length - 1) / 4)];
mkdirSync(SHOTS, { recursive: true });
let failed = 0;
const check = (name, ok, detail = '') => {
  if (!ok) failed += 1;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  [${detail}]` : ''}`);
};

const h = await openBuiltHarness();
const errors = [];

/** The pointer where it is over no part of the drawing, the top left of the page, in the bar. Parked inside the
 * pane (as the drive did, in its corner), it lay over whatever band a pan left there: a hovered band draws as its
 * separate cables, on the page that has caught up with the hover and not on the one that has not, so under load two
 * pages with one camera held different cables (#533, lon2-a17-tor1 to lon2-srv0151). */
const park = async (page) => {
  await page.mouse.move(4, 4);
  const over = await page.evaluate(() => document.elementFromPoint(4, 4)?.closest('.react-flow__pane, .react-flow__node, .react-flow__edge') != null);
  if (over) console.log('    the parked pointer is over the drawing, at 4,4');
};

/** The estate on a page of its own, and the camera on it. `params` go on the harness URL. */
async function openEstate(params = {}) {
  const page = await h.browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.on('pageerror', (e) => errors.push(e.message));
  await h.open(page, 'scale', { count: 1992, scale: 1.04, ...params });
  await page.waitForTimeout(3000);
  // The scene's own made-up data opens Checks on 610 findings: fold the panel, so the canvas is the whole picture.
  // It comes once the worker has run them.
  const fold = page.getByRole('button', { name: 'Fold Checks' });
  if (await fold.first().waitFor({ timeout: 60_000 }).then(() => true, () => false)) await fold.first().click();
  await page.waitForTimeout(500);

  const pane = await page.locator('.react-flow__pane').boundingBox();
  const centre = { x: pane.x + pane.width / 2, y: pane.y + pane.height / 2 };
  const viewport = () =>
    page.evaluate(() => {
      const m = /translate\(([-\d.]+)px, ([-\d.]+)px\) scale\(([\d.]+)\)/.exec(document.querySelector('.react-flow__viewport').style.transform);
      const r = document.querySelector('.react-flow__pane').getBoundingClientRect();
      return { x: Number(m[1]) + r.left, y: Number(m[2]) + r.top, zoom: Number(m[3]) };
    });
  const zoomNow = async () => (await viewport()).zoom;
  const fit = async () => {
    await page.getByRole('button', { name: 'Fit to view' }).click();
    await page.waitForTimeout(1200);
  };
  /** Ctrl+wheel at `at` until the zoom is about `z` (a wheel zooms about the pointer, so `at` stays put). */
  const zoomTo = async (z, at) => {
    await page.mouse.move(at.x, at.y);
    for (let i = 0; i < 80; i += 1) {
      const now = await zoomNow();
      if (Math.abs(Math.log(now / z)) < 0.03) break;
      await page.keyboard.down('Control');
      await page.mouse.wheel(0, now < z ? -Math.min(60, 400 * Math.abs(Math.log(z / now))) : Math.min(60, 400 * Math.abs(Math.log(now / z))));
      await page.keyboard.up('Control');
      await page.waitForTimeout(60);
    }
  };
  /** Middle-button drag (pans with any tool) so `from` lands at `to`. */
  const pan = async (from, to) => {
    await page.mouse.move(from.x, from.y);
    await page.mouse.down({ button: 'middle' });
    await page.mouse.move((from.x + to.x) / 2, (from.y + to.y) / 2, { steps: 4 });
    await page.mouse.move(to.x, to.y, { steps: 4 });
    await page.mouse.up({ button: 'middle' });
  };
  /** Pan in steps no longer than the pane until the flow point `at` is in the middle. */
  const bringToCentre = async (at) => {
    for (let i = 0; i < 40; i += 1) {
      const v = await viewport();
      const sx = v.x + at.x * v.zoom;
      const sy = v.y + at.y * v.zoom;
      const dx = Math.max(-(pane.width / 2 - 60), Math.min(pane.width / 2 - 60, centre.x - sx));
      const dy = Math.max(-(pane.height / 2 - 60), Math.min(pane.height / 2 - 60, centre.y - sy));
      if (Math.abs(dx) < 12 && Math.abs(dy) < 12) return;
      await pan({ x: centre.x - dx / 2, y: centre.y - dy / 2 }, { x: centre.x + dx / 2, y: centre.y + dy / 2 });
      await page.waitForTimeout(250);
    }
  };
  /** Set this page's camera to `v` (another page's `viewport()`): Ctrl+wheels sized to the zoom left to go, each
   * scaled by what the last one did, then a pan by what is left over, until both are within half a pixel. */
  const matchCamera = async (v) => {
    let perDelta = 0.01; // log2 zoom per wheel unit, learnt as it goes
    for (let i = 0; i < 30; i += 1) {
      const now = await viewport();
      const dz = Math.log2(v.zoom / now.zoom);
      if (Math.abs(dz) > 1e-4) {
        const delta = Math.max(-200, Math.min(200, -dz / perDelta));
        await page.mouse.move(centre.x, centre.y);
        await page.keyboard.down('Control');
        await page.mouse.wheel(0, delta);
        await page.keyboard.up('Control');
        await page.waitForTimeout(150);
        const did = Math.log2((await viewport()).zoom / now.zoom);
        if (Math.abs(did) > 1e-5) perDelta = Math.max(1e-4, Math.abs(did / delta));
        continue;
      }
      const dx = v.x - now.x;
      const dy = v.y - now.y;
      if (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5) return now;
      await pan({ x: centre.x - dx / 2, y: centre.y - dy / 2 }, { x: centre.x + dx / 2, y: centre.y + dy / 2 });
      await page.waitForTimeout(250);
    }
    return viewport();
  };
  return { page, pane, centre, viewport, zoomNow, fit, zoomTo, pan, bringToCentre, matchCamera };
}

/** Where every rack is, in flow units, read off a page that draws everything: label to the middle of its top. */
const rackFlow = (page) =>
  page.evaluate(() => {
    const out = {};
    for (const el of document.querySelectorAll('.react-flow__node-rack')) {
      const m = /translate\(([-\d.]+)px, ([-\d.]+)px\)/.exec(el.style.transform);
      const label = el.querySelector('.drawing-rack__name')?.textContent?.trim();
      if (m && label) out[label] = { x: Number(m[1]) + el.offsetWidth / 2, y: Number(m[2]) + Math.min(el.offsetHeight / 2, 400) };
    }
    return out;
  });

try {
  // A page that draws everything, to compare against, and the page as it ships, drawing only what is on screen.
  const all = await openEstate({ onScreenFrom: 1e9 });
  const racks = await rackFlow(all.page);
  const cam = await openEstate();
  const { page, pane } = cam;
  const settle = () => page.waitForTimeout(900);
  const goTo = async (c, label, z) => {
    await c.fit();
    await c.bringToCentre(racks[label]);
    await c.zoomTo(z, c.centre);
    await c.bringToCentre(racks[label]);
    await c.page.waitForTimeout(900);
  };
  const { fit, zoomNow } = cam;
  const inPage = await page.evaluate(() => document.querySelectorAll('.react-flow__node-chassis').length);
  console.log(`    ${inPage} of 1,992 devices in the page with on-screen-only drawing`);

  // One rack pitch in flow units: the step between neighbouring racks in a row.
  const pitch = await all.page.evaluate(() => {
    const at = [...document.querySelectorAll('.react-flow__node-rack')].map((el) => {
      const m = /translate\(([-\d.]+)px, ([-\d.]+)px\)/.exec(el.style.transform);
      return m ? { x: Number(m[1]), y: Number(m[2]) } : null;
    }).filter(Boolean);
    let best = Infinity;
    for (const a of at) for (const b of at) if (a.y === b.y && b.x > a.x) best = Math.min(best, b.x - a.x);
    return best;
  });
  console.log(`    a rack pitch is ${pitch} flow units`);

  /** Every cable and band drawn whole in the page: its id, what it says, and the width of its line in flow units. */
  const wholeCables = () =>
    page.evaluate(() => {
      const out = [];
      for (const e of document.querySelectorAll('.react-flow__edge')) {
        if (e.querySelector('.drawing-cable--stub, .drawing-bundle--stub') != null) continue;
        let w = 0;
        for (const p of e.querySelectorAll('path:not(.drawing-stub__run)')) {
          if (p.closest('clipPath') != null) continue;
          const b = p.getBBox();
          w = Math.max(w, b.width);
        }
        if (w > 0) out.push({ id: e.getAttribute('data-id'), says: e.getAttribute('aria-label'), w: Math.round(w) });
      }
      return out;
    });

  const stops = [
    { name: "the card's view: LON1 row B at 78 %", go: () => goTo(cam, 'LON1-B18', 0.78) },
    { name: 'the core rack LON1-A01 at 35 %', go: () => goTo(cam, 'LON1-A01', 0.35) },
    { name: 'the core rack LON1-A01 at 80 %', go: () => goTo(cam, 'LON1-A01', 0.8) },
    { name: 'the whole estate', go: fit },
  ];
  for (const [i, stop] of stops.entries()) {
    await stop.go();
    // The pointer off the drawing: a tag under it would draw its cable whole.
    await park(page);
    await page.waitForTimeout(300);
    const z = await zoomNow();
    await page.screenshot({ path: join(SHOTS, `${i + 1}-${stop.name.split(':')[0].replace(/[^a-z0-9]+/gi, '-').replace(/-$/, '')}.png`) });
    console.log(`==> ${stop.name} (zoom ${z.toFixed(2)})`);
    const whole = await wholeCables();
    const wide = whole.filter((c) => c.w > 4 * pitch).sort((a, b) => b.w - a.w);
    const tags = await page.evaluate(() => {
      const pane = document.querySelector('.react-flow__pane').getBoundingClientRect();
      const racks = [...document.querySelectorAll('.react-flow__node-rack')].map((el) => ({ label: el.querySelector('.drawing-rack__name')?.textContent?.trim(), r: el.getBoundingClientRect() }));
      const out = [];
      for (const el of document.querySelectorAll('.drawing-stub__tag')) {
        const r = el.getBoundingClientRect();
        if (r.right < pane.left || r.left > pane.right || r.bottom < pane.top || r.top > pane.bottom) continue;
        // Its own rack: the one its stub comes from, in its column: above it for a tag that hangs down from its
        // tip, below it for one that stands up (the tag's own translate says which).
        const down = /translate\(-?[\d.]+%, 0%\)/.test(el.style.transform);
        const cx = (r.left + r.right) / 2;
        let own = null;
        let best = Infinity;
        for (const k of racks) {
          if (cx < k.r.left || cx > k.r.right) continue;
          const gap = down ? r.top - k.r.bottom : k.r.top - r.bottom;
          if (gap >= -2 && gap < best) [best, own] = [gap, k.label];
        }
        out.push({ text: el.textContent, own, x: r.left, y: r.top, w: r.width, h: r.height });
      }
      return out;
    });
    const clashes = [];
    const byY = [...tags].sort((a, b) => a.y - b.y);
    for (let i = 0; i < byY.length; i += 1)
      for (let j = i + 1; j < byY.length && byY[j].y < byY[i].y + byY[i].h; j += 1) {
        const a = byY[i];
        const b = byY[j];
        if (a.x < b.x + b.w - 1 && b.x < a.x + a.w - 1 && a.y < b.y + b.h - 1 && b.y < a.y + a.h - 1) clashes.push(`${a.text} / ${b.text}`);
      }
    if (z < 0.25) check(`${stop.name}: no tags below 25 %`, tags.length === 0, `${tags.length} tags`);
    check(`${stop.name}: no two tags on screen overlap`, clashes.length === 0, `${tags.length} tags${clashes.length ? `; ${clashes.length} overlaps, e.g. ${clashes[0]}` : ''}`);
    const selfish = tags.filter((t) => t.own != null && (t.text.includes(`in rack ${t.own} `) || t.text.endsWith(`in rack ${t.own}`)));
    check(`${stop.name}: no tag names the rack it sits beside`, selfish.length === 0, selfish.slice(0, 2).map((t) => `${t.text} at ${t.own}`).join('; '));
    check(`${stop.name}: no cable drawn whole spans more than four racks`, wide.length === 0, wide.length === 0 ? `${whole.length} drawn whole` : `${wide.length}: ${wide.slice(0, 3).map((c) => `${c.says} ${c.w}`).join('; ')}`);
    // The core's panels: one tag each for the racks they reach; a press lists them, and an entry pans there.
    if (stop.name === 'the core rack LON1-A01 at 35 %') {
      const tag = page.locator('.drawing-stub__tag--many').first();
      const has = (await tag.count()) > 0;
      check(`${stop.name}: a patch panel's stubs share one tag`, has);
      if (has) {
        const said = (await tag.textContent()).trim();
        await tag.click();
        const rows = page.locator('.drawing-stub__many .shell-popover__row');
        await rows.first().waitFor({ timeout: 5000 }).catch(() => {});
        const n = await rows.count();
        await page.waitForTimeout(500); // the list's own fade-in, so the picture shows it as it rests
        await page.screenshot({ path: join(SHOTS, '2b-the-core-rack-a-tag-s-list.png') });
        const m = /(\d+) racks/.exec(said);
        check(`${stop.name}: a press on "${said}" lists its racks`, n > 0 && (m == null || n === Number(m[1])), `${n} entries`);
        const entry = n > 0 ? (await rows.first().textContent()).trim() : '';
        const rack = /in rack (\S+)/.exec(entry)?.[1];
        if (n > 0) await rows.first().click();
        await page.waitForTimeout(1500);
        const v = await cam.viewport();
        const at = { x: (cam.centre.x - v.x) / v.zoom, y: (cam.centre.y - v.y) / v.zoom };
        const to = racks[rack];
        const there = to != null && Math.abs(at.x - to.x) < pitch / 2 && Math.abs(at.y - to.y) < 1200;
        const listGone = (await rows.count()) === 0;
        check(`${stop.name}: its first entry, ${entry}, pans there and closes the list`, there && listGone, to == null ? `no rack ${rack}` : `centre ${Math.round(at.x)},${Math.round(at.y)}; ${rack} at ${Math.round(to.x)},${Math.round(to.y)}`);
      }
    }
  }
  // ---- fix 4: drawing only what is on screen leaves out nothing that is drawn on screen ----
  // Both pages go to the card's view and pan across the estate in the same steps. At each stop, every cable with a
  // drawn point inside the pane on the page that draws everything is in the other page too, and so is every tag.
  const seen = (p, everything) =>
    p.evaluate((everything) => {
      const pane = document.querySelector('.react-flow__pane').getBoundingClientRect();
      const inPane = (x, y) => x >= pane.left && x <= pane.right && y >= pane.top && y <= pane.bottom;
      const cables = new Set();
      for (const e of document.querySelectorAll('.react-flow__edge')) {
        const says = e.getAttribute('aria-label');
        if (!says) continue;
        if (!everything) {
          cables.add(says);
          continue;
        }
        let on = false;
        for (const path of e.querySelectorAll('path')) {
          if (on) break;
          if (path.closest('clipPath') != null || path.getAttribute('stroke') === 'transparent') continue;
          const m = path.getScreenCTM();
          const length = path.getTotalLength();
          if (m == null || !(length > 0)) continue;
          const n = Math.max(2, Math.min(80, Math.ceil((length * m.a) / 16)));
          for (let i = 0; i <= n && !on; i += 1) {
            const pt = path.getPointAtLength((length * i) / n);
            on = inPane(m.a * pt.x + m.c * pt.y + m.e, m.b * pt.x + m.d * pt.y + m.f);
          }
        }
        if (on) cables.add(says);
      }
      const tags = [];
      for (const el of document.querySelectorAll('.drawing-stub__tag')) {
        const r = el.getBoundingClientRect();
        if (r.right > pane.left && r.left < pane.right && r.bottom > pane.top && r.top < pane.bottom) tags.push(el.textContent);
      }
      return { cables: [...cables], tags };
    }, everything);
  // The page that draws everything takes the other page's camera exactly, so both draw for one view: each page's
  // stubs follow its own camera, and a camera a few pixels or per cent apart would compare two different pictures.
  const sameCamera = async () => {
    const v = await cam.viewport();
    const got = await all.matchCamera(v);
    await park(all.page);
    return Math.abs(got.x - v.x) < 1 && Math.abs(got.y - v.y) < 1 && Math.abs(Math.log(got.zoom / v.zoom)) < 1e-3 ? null : { want: v, got };
  };
  /** What `seen` reports once it has reported the same twice in a row, 500 ms apart (at most 20 s: then the last,
   * and it says so). A page that is still drawing, or redrawing after its last move, is not yet a picture. */
  const stableSeen = async (pg, everything) => {
    let last = await seen(pg, everything);
    for (let i = 0; i < 40; i += 1) {
      await pg.waitForTimeout(500);
      const now = await seen(pg, everything);
      if (JSON.stringify([[...now.cables].sort(), [...now.tags].sort()]) === JSON.stringify([[...last.cables].sort(), [...last.tags].sort()])) return now;
      last = now;
    }
    console.log('    a page was still changing after 20 s');
    return last;
  };
  /** Resolves once the camera reads the same on three reads in a row, 250 ms apart (at most 20 s: then it says so). */
  const cameraStill = async (c) => {
    let last = '';
    let same = 0;
    for (let i = 0; i < 80 && same < 3; i += 1) {
      const now = JSON.stringify(await c.viewport());
      same = now === last ? same + 1 : 0;
      last = now;
      await c.page.waitForTimeout(250);
    }
    if (same < 3) console.log(`    the camera was still moving after 20 s: ${last}`);
  };
  await goTo(cam, 'LON1-B18', 0.78);
  await all.fit();
  await all.bringToCentre(racks['LON1-B18']);
  const step = { x: pane.width * 0.7, y: pane.height * 0.7 };
  const moves = [[1, 0], [1, 0], [1, 0], [0, 1], [-1, 0], [-1, 0], [-1, 0], [0, 1], [1, 0], [1, 0]];
  let stopsChecked = 0;
  for (const [n, [mx, my]] of [[0, 0], ...moves].entries()) {
    if (mx !== 0 || my !== 0) {
      for (const c of [all, cam]) {
        const from = { x: c.centre.x + (mx * step.x) / 2, y: c.centre.y + (my * step.y) / 2 };
        await c.pan(from, { x: from.x - mx * step.x, y: from.y - my * step.y });
        await park(c.page);
      }
    }
    // A pan is mouse events the browser works through in its own time, and a loaded runner is slow at it: the
    // camera can still be moving a second or two after the drive let go, and a page can drift a few dozen pixels
    // after the cameras were brought together (seen under load, 2026-12-21: 80 px, then 35 px, so a stop compared
    // two different pictures, as the stop 6 of the 20 December run did). A stop is compared only when both
    // cameras were still and the same before the two pages were read and after: otherwise the stop is taken again
    // from the cameras' sync, up to six times, and fails with the cameras' positions if it never holds. The
    // comparison itself is unchanged.
    const near = (a, b) => Math.abs(a.x - b.x) < 1 && Math.abs(a.y - b.y) < 1 && Math.abs(Math.log(a.zoom / b.zoom)) < 1e-3;
    const views = () => Promise.all([all.viewport(), cam.viewport()]);
    let want;
    let have;
    for (let attempt = 1; attempt <= 6; attempt += 1) {
      await Promise.all([cameraStill(all), cameraStill(cam)]);
      const apart = await sameCamera();
      if (apart != null) console.log(`    stop ${n + 1}: the cameras stayed apart: ${JSON.stringify(apart)}`);
      await Promise.all([cameraStill(all), cameraStill(cam)]);
      await Promise.all([all.page.waitForTimeout(1500), cam.page.waitForTimeout(1500)]);
      const before = await views();
      [want, have] = await Promise.all([stableSeen(all.page, true), stableSeen(cam.page, false)]);
      const after = await views();
      if (near(before[0], before[1]) && near(before[0], after[0]) && near(before[1], after[1])) break;
      console.log(`    stop ${n + 1}: the cameras moved while the pages were read (attempt ${attempt}): ${JSON.stringify([before, after])}`);
    }
    // A band of parallel cables fans into its separate cables while it is hovered (`Drawing.tsx`, `fannedBundleKey`), and
    // draws as one band when it is not: the same cables, labelled differently. A cable counts as there when its own
    // label is, or when the other page draws its band, a "n cables, X to Y" with at least as many cables as the first
    // page shows of that pair (or the other way round). Nothing else is let through.
    const band = (says) => /^(\d+) cables, (\S+) to (\S+)$/.exec(says);
    const member = (says) => /^C-[^,]+, (\S+)(?: port \S+)? to (\S+)(?: port .*)?$/.exec(says);
    const count = (labels, pairOf) => {
      const by = new Map();
      for (const l of labels) {
        const p = pairOf(l);
        if (p != null) by.set(p, (by.get(p) ?? 0) + (band(l) ? Number(band(l)[1]) : 1));
      }
      return by;
    };
    const pairOf = (says) => {
      const b = band(says);
      if (b) return `${b[2]} to ${b[3]}`;
      const m = member(says);
      return m ? `${m[1]} to ${m[2]}` : null;
    };
    const bandsHave = count(have.cables.filter((l) => band(l)), pairOf);
    const membersHave = count(have.cables.filter((l) => member(l)), pairOf);
    const membersWant = count(want.cables.filter((l) => member(l)), pairOf);
    const missing = want.cables.filter((c) => {
      if (have.cables.includes(c)) return false;
      const p = pairOf(c);
      if (p == null) return true;
      if (band(c)) return (membersHave.get(p) ?? 0) < Number(band(c)[1]);
      return (bandsHave.get(p) ?? 0) < (membersWant.get(p) ?? 0);
    });
    const left = [...have.tags];
    const tagsMissing = want.tags.filter((t) => {
      const i = left.indexOf(t);
      if (i < 0) return true;
      left.splice(i, 1);
      return false;
    });
    if (n === 0 || n === moves.length) await cam.page.screenshot({ path: join(SHOTS, `pan-${n}.png`) });
    check(
      `panning, stop ${n + 1}: every cable and tag drawn on screen is in the page`,
      missing.length === 0 && tagsMissing.length === 0,
      `${want.cables.length} cables and ${want.tags.length} tags on screen` +
        (missing.length ? `; ${missing.length} cables missing, e.g. ${missing.slice(0, 2).join('; ')}` : '') +
        (tagsMissing.length ? `; ${tagsMissing.length} tags missing, e.g. ${tagsMissing[0]}` : ''),
    );
    stopsChecked += 1;
  }
  console.log(`    ${stopsChecked} stops compared`);

  // A band that hangs below its two devices (the patch-panel bands of the scene dip up to 187 px) is on screen
  // when only its dip is: React Flow's own test is the box around the two devices, so it must hang on its racks'
  // reaches (`rackReach.ts`). Each such band: the camera's top edge 14 px under its devices' box, the devices off
  // screen above, and the page that draws only what is on screen must hold the band the other page shows there.
  const store = `(() => { const el = document.querySelector('.react-flow'); const key = Object.keys(el).find((k) => k.startsWith('__reactFiber')); let f = el[key]; for (let i = 0; i < 80 && f; i += 1) { const c = f.memoizedProps && f.memoizedProps.value; if (c && c.getState && c.getState().nodeLookup) return c; f = f.return; } })()`;
  const dips = await all.page.evaluate((getStore) => {
    // eslint-disable-next-line no-eval
    const state = eval(getStore).getState();
    const out = [];
    for (const e of state.edges) {
      if (e.type !== 'bundle') continue;
      const a = state.nodeLookup.get(e.source);
      const b = state.nodeLookup.get(e.target);
      const el = document.querySelector(`.react-flow__edge[data-id="${CSS.escape(e.id)}"]`);
      const path = el?.querySelector('path.drawing-bundle__band');
      if (!a || !b || !path) continue;
      const box = (n) => [n.internals.positionAbsolute.x, n.internals.positionAbsolute.y, n.internals.positionAbsolute.x + n.measured.width, n.internals.positionAbsolute.y + n.measured.height];
      const [ba, bb] = [box(a), box(b)];
      const bottom = Math.max(ba[3], bb[3]);
      const bbox = path.getBBox();
      if (bbox.y + bbox.height - bottom > 40) out.push({ says: e.ariaLabel, top: bottom + 14, cx: bbox.x + bbox.width / 2 });
    }
    return out;
  }, store);
  const setCamera = (pg, v) =>
    pg.evaluate(([getStore, view]) => {
      // eslint-disable-next-line no-eval
      eval(getStore).getState().panZoom.setViewport(view, { duration: 0 });
    }, [store, v]);
  const hasBand = (pg, says) => pg.evaluate((label) => [...document.querySelectorAll('.react-flow__edge')].some((x) => x.getAttribute('aria-label') === label), says);
  const dipZoom = 0.78;
  const lost = [];
  for (const d of dips) {
    const v = { zoom: dipZoom, x: pane.width / 2 - d.cx * dipZoom, y: -d.top * dipZoom };
    await Promise.all([setCamera(all.page, v), setCamera(cam.page, v)]);
    let drawn = false;
    for (let i = 0; i < 12 && !drawn; i += 1) {
      await cam.page.waitForTimeout(500);
      drawn = await hasBand(cam.page, d.says);
    }
    if (!drawn) lost.push(d.says);
  }
  check(
    'a band that hangs below its devices is drawn when only its dip is on screen',
    dips.length > 0 && lost.length === 0,
    `${dips.length} bands dip below their devices` + (lost.length ? `; ${lost.length} not drawn, e.g. ${lost.slice(0, 2).join('; ')}` : ''),
  );

  check('no uncaught page errors', errors.length === 0, errors.slice(0, 3).join(' | '));
} finally {
  await h.close();
}

// ---- #72's budgets, on one data hall (fix 6: LON1 as one design, over 800 devices) ----
// bench-drawing.mjs times them on a production build, median of 3; this fails the drive above a budget.
{
  const out = join(mkdtempSync(join(tmpdir(), 'fathom-estate-bench-')), 'bench.json');
  console.log('==> #72 budgets on one data hall (LON1, 900 devices)');
  execFileSync(process.execPath, [join(HERE, 'bench-drawing.mjs'), '--scene', 'scale', '--scale', '1.04', '--count', '900', '--sites', 'LON1', '--runs', '3', '--long-tasks', '15000', '--json', out], { stdio: 'inherit' });
  const { summary } = JSON.parse(readFileSync(out, 'utf8'));
  for (const [what, budget] of Object.entries(BUDGETS)) {
    const ms = summary[what]?.median;
    const all = summary[what]?.all ?? [];
    if (WHEELS.has(what)) {
      const cost = all.length > 0 ? lowerQuartile(all) : null;
      check(
        `one data hall: ${what} within ${budget} ms`,
        cost != null && cost <= budget && ms <= budget * WHEEL_MEDIAN_FACTOR,
        `lower quartile ${cost} ms, median ${ms} ms (at most ${budget * WHEEL_MEDIAN_FACTOR}) of [${all.join(', ')}]`,
      );
      continue;
    }
    check(`one data hall: ${what} within ${budget} ms`, ms != null && ms <= budget, `median ${ms} ms of [${all.join(', ')}]`);
  }
}
console.log(failed === 0 ? '\nALL CHECKS PASSED' : `\n${failed} CHECK(S) FAILED`);
process.exit(failed === 0 ? 0 : 1);
