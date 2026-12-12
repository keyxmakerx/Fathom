// The estate scene drawn right (#72, the i72 plan, 12 December 2026). The bulk estate (1,992 devices over five
// sites) opened from a production build, and the camera set to the three places card i72 looked at: LON1 row B
// at 78 % (the card's view), the core rack LON1-A01 at 35 %, and the whole estate. At each:
//
//   * fix 1: no cable drawn whole spans more than four rack pitches: a far-away cable is stubs with tags
//     (ADR-0061 line 83), not a rope across the hall.
//
// Pictures of each place go to FATHOM_SHOTS (default /tmp/fathom-shots/estate), for the look card.
//
//   node scripts/drive-estate.mjs
// Needs what bench-drawing.mjs needs: bash scripts/build-wasm.sh, `npm ci` in client/.
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { openBuiltHarness } from './drive-lib/builtHarness.mjs';

const SHOTS = process.env.FATHOM_SHOTS ?? '/tmp/fathom-shots/estate';
mkdirSync(SHOTS, { recursive: true });
let failed = 0;
const check = (name, ok, detail = '') => {
  if (!ok) failed += 1;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  [${detail}]` : ''}`);
};

const h = await openBuiltHarness();
try {
  const page = await h.browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await h.open(page, 'scale', { count: 1992, scale: 1.04 });
  await page.waitForTimeout(3000);
  // The scene's own made-up data opens Checks on 610 findings: fold the panel, so the canvas is the whole picture.
  const fold = page.getByRole('button', { name: 'Fold Checks' });
  if ((await fold.count()) > 0) await fold.first().click();
  await page.waitForTimeout(500);

  const pane = await page.locator('.react-flow__pane').boundingBox();
  const zoomNow = () => page.evaluate(() => Number(/scale\(([\d.]+)\)/.exec(document.querySelector('.react-flow__viewport').style.transform)?.[1] ?? 'NaN'));
  const settle = () => page.waitForTimeout(900);
  const fit = async () => {
    await page.getByRole('button', { name: 'Fit to view' }).click();
    await page.waitForTimeout(1200);
  };
  const rackBox = (label) =>
    page.evaluate((want) => {
      for (const el of document.querySelectorAll('.react-flow__node-rack')) {
        if (el.querySelector('.drawing-rack__name')?.textContent?.trim() !== want) continue;
        const r = el.getBoundingClientRect();
        return { x: r.left + r.width / 2, y: r.top + Math.min(r.height / 2, 200) };
      }
      return null;
    }, label);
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
  const centre = { x: pane.x + pane.width / 2, y: pane.y + pane.height / 2 };
  const goTo = async (label, z) => {
    await fit();
    // Bring the rack to the middle, zoom in about it there, then centre it again.
    for (let i = 0; i < 2; i += 1) {
      const at = await rackBox(label);
      if (at == null) throw new Error(`no rack ${label} on the canvas`);
      await pan(at, centre);
      await page.waitForTimeout(300);
      if (i === 0) await zoomTo(z, centre);
    }
    await settle();
  };

  // One rack pitch in flow units: the step between neighbouring racks in a row.
  const pitch = await page.evaluate(() => {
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
          const b = p.getBBox();
          w = Math.max(w, b.width);
        }
        if (w > 0) out.push({ id: e.getAttribute('data-id'), says: e.getAttribute('aria-label'), w: Math.round(w) });
      }
      return out;
    });

  const stops = [
    { name: "the card's view: LON1 row B at 78 %", go: () => goTo('LON1-B18', 0.78) },
    { name: 'the core rack LON1-A01 at 35 %', go: () => goTo('LON1-A01', 0.35) },
    { name: 'the whole estate', go: fit },
  ];
  for (const [i, stop] of stops.entries()) {
    await stop.go();
    // The pointer off the drawing: a tag under it would draw its cable whole.
    await page.mouse.move(pane.x + pane.width - 4, pane.y + pane.height - 4);
    await page.waitForTimeout(300);
    const z = await zoomNow();
    await page.screenshot({ path: join(SHOTS, `${i + 1}-${stop.name.split(':')[0].replace(/[^a-z0-9]+/gi, '-').replace(/-$/, '')}.png`) });
    console.log(`==> ${stop.name} (zoom ${z.toFixed(2)})`);
    const whole = await wholeCables();
    const wide = whole.filter((c) => c.w > 4 * pitch).sort((a, b) => b.w - a.w);
    check(`${stop.name}: no cable drawn whole spans more than four racks`, wide.length === 0, wide.length === 0 ? `${whole.length} drawn whole` : `${wide.length}: ${wide.slice(0, 3).map((c) => `${c.says} ${c.w}`).join('; ')}`);
  }
  check('no uncaught page errors', errors.length === 0, errors.slice(0, 3).join(' | '));
} finally {
  await h.close();
}
console.log(failed === 0 ? '\nALL CHECKS PASSED' : `\n${failed} CHECK(S) FAILED`);
process.exit(failed === 0 ? 0 : 1);
