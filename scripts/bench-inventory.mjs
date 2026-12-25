// Times the Inventory's slow steps at estate size on a production build (#427): the first list, opening a row,
// Back, Find, and sorting the cables by length, each from the input to the frame that shows its answer, median of N.
// drive-inventory-v5.mjs times the same steps on the dev server, where React's development checks add to each;
// this is the one to compare with the 300 ms budget.
//
// Usage: bash scripts/build-wasm.sh (once), `npm ci` in client/, then
//   node scripts/bench-inventory.mjs [--count 1992] [--scale 1.04] [--runs 3] [--json out.json]
// Overrides: FATHOM_ROOT, PW_PLAYWRIGHT, PW_CHROMIUM, FATHOM_DRIVE_CPU_THROTTLE.
import { writeFileSync } from 'node:fs';
import { applyDriveCpuThrottle } from './drive-lib/cpuThrottle.mjs';
import { openBuiltHarness } from './drive-lib/builtHarness.mjs';

const arg = (name, dflt) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : dflt;
};
const COUNT = Number(arg('count', '1992'));
const SCALE = Number(arg('scale', '1.04'));
const RUNS = Number(arg('runs', '3'));
const JSON_OUT = arg('json', null);
// --profile-open: a CPU profile of opening a row, its top self time printed (needs --runs 1 to be readable).
const PROFILE_OPEN = process.argv.includes('--profile-open');
// --trace-open: a browser trace of opening a row, its main-thread time by kind of work (style, layout, paint, script).
const TRACE_OPEN = process.argv.includes('--trace-open');

const harness = await openBuiltHarness({ minify: !(PROFILE_OPEN || TRACE_OPEN) });
const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  return s.length === 0 ? NaN : s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};
const samples = new Map();
const record = (name, ms) => {
  samples.set(name, [...(samples.get(name) ?? []), ms]);
  console.log(`    ${name}: ${Math.round(ms)} ms`);
};

try {
  const page = await harness.browser.newPage({ viewport: { width: 1440, height: 900 } });
  await applyDriveCpuThrottle(page);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await harness.open(page, 'scale', { count: COUNT, scale: SCALE });
  // The canvas keeps the page busy a while after it first draws; the tab answers when it is done.
  await page.getByRole('tab', { name: 'Inventory', exact: true }).click({ timeout: 600_000 });
  await page.waitForSelector('.inv-table__row', { timeout: 120_000 });
  await page.waitForTimeout(1500);

  /** From `act` to the frame after `ready` holds (two animation frames, measured in the page). */
  const timed = async (name, act, ready) => {
    const t = Date.now();
    await act();
    await page.waitForFunction(ready.fn, ready.arg, { timeout: 30_000 });
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    record(name, Date.now() - t);
  };
  const rows = { fn: () => document.querySelectorAll('.inv-table__row').length > 0 };
  const rail = page.locator('.inventory-place__rail');
  for (let run = 0; run < RUNS; run += 1) {
    await rail.getByRole('button', { name: /^Cables/ }).first().click();
    await page.waitForTimeout(1200);
    await timed('first list (Devices)', () => rail.getByRole('button', { name: /^Devices/ }).first().click(), { fn: () => !window.location.hash.includes('k=cables') && document.querySelectorAll('.inv-table__row').length > 0 });
    await page.waitForTimeout(800);
    const cdp = PROFILE_OPEN ? await page.context().newCDPSession(page) : null;
    if (cdp) {
      await cdp.send('Profiler.enable');
      await cdp.send('Profiler.setSamplingInterval', { interval: 300 });
      await cdp.send('Profiler.start');
    }
    if (TRACE_OPEN) await harness.browser.startTracing(page, { categories: ['devtools.timeline', 'disabled-by-default-devtools.timeline'] });
    await timed('open a row', () => page.locator('.inv-table__row').first().locator('[role=gridcell]').nth(1).click(), { fn: () => document.querySelector('.inv-page') != null });
    if (TRACE_OPEN) {
      const trace = JSON.parse((await harness.browser.stopTracing()).toString());
      const events = (trace.traceEvents ?? trace).filter((e) => e.ph === 'X' && e.dur != null);
      const main = new Map();
      for (const e of events) if (e.name === 'RunTask') main.set(`${e.pid}:${e.tid}`, (main.get(`${e.pid}:${e.tid}`) ?? 0) + e.dur);
      const [thread] = [...main].sort((a, b) => b[1] - a[1])[0] ?? [];
      const by = new Map();
      for (const e of events) if (`${e.pid}:${e.tid}` === thread) by.set(e.name, (by.get(e.name) ?? 0) + e.dur / 1000);
      for (const [k, ms] of [...by].sort((a, b) => b[1] - a[1]).slice(0, 16)) console.log(`      ${String(Math.round(ms)).padStart(5)} ms  ${k}`);
      // The script calls the page made, by function (the longest few; they nest, so they do not add up).
      const calls = new Map();
      for (const e of events) {
        if (`${e.pid}:${e.tid}` !== thread || e.name !== 'FunctionCall') continue;
        const d = e.args?.data ?? {};
        const k = `${d.functionName || '(anon)'} ${String(d.url ?? '').split('/').pop()}:${d.lineNumber ?? ''}`;
        calls.set(k, (calls.get(k) ?? 0) + e.dur / 1000);
      }
      for (const [k, ms] of [...calls].sort((a, b) => b[1] - a[1]).slice(0, 8)) console.log(`      call ${String(Math.round(ms)).padStart(5)} ms  ${k}`);
    }
    if (cdp) {
      const { profile } = await cdp.send('Profiler.stop');
      const self = new Map();
      const byId = new Map(profile.nodes.map((n) => [n.id, n]));
      profile.samples.forEach((id, i) => {
        const f = byId.get(id).callFrame;
        const k = `${f.functionName || '(anon)'} ${f.url.split('/').pop()}:${f.lineNumber + 1}`;
        self.set(k, (self.get(k) ?? 0) + (profile.timeDeltas[i] ?? 0));
      });
      console.log([...self].sort((a, b) => b[1] - a[1]).slice(0, 14).map(([k, v]) => `      ${Math.round(v / 1000)} ms  ${k}`).join('\n'));
      // Inclusive time per function (what it called counts too): where the work comes from.
      const parent = new Map();
      for (const n of profile.nodes) for (const c of n.children ?? []) parent.set(c, n.id);
      const total = new Map();
      profile.samples.forEach((id, i) => {
        const seen = new Set();
        for (let at = id; at != null; at = parent.get(at)) {
          const f = byId.get(at).callFrame;
          const k = `${f.functionName || '(anon)'} ${f.url.split('/').pop()}:${f.lineNumber + 1}`;
          if (!seen.has(k)) {
            seen.add(k);
            total.set(k, (total.get(k) ?? 0) + (profile.timeDeltas[i] ?? 0));
          }
        }
      });
      console.log('      -- inclusive');
      console.log([...total].sort((a, b) => b[1] - a[1]).slice(0, Number(process.env.PROFILE_ROWS ?? 30)).map(([k, v]) => `      ${Math.round(v / 1000)} ms  ${k}`).join('\n'));
    }
    await page.waitForTimeout(500);
    await timed('back to the list', () => page.goBack(), rows);
    await page.waitForTimeout(500);
    const find = page.getByLabel('Find anything');
    await timed('find: device and port', () => find.fill('lon1-a02-tor1 ge-0/0/4'), { fn: () => document.querySelector('.inv-find__group, .inv-find__hit') != null });
    await find.fill('');
    await page.keyboard.press('Escape');
    await page.waitForTimeout(500);
    await rail.getByRole('button', { name: /^Cables/ }).first().click();
    await page.waitForSelector('.inv-table__row');
    await page.waitForTimeout(800);
    const length = page.getByRole('columnheader', { name: /Length/ }).getByRole('button').first();
    await timed('sort cables by length', () => length.click(), { fn: () => window.location.hash.includes('s=length') });
    await length.click(); // descending
    await length.click(); // off
    await page.waitForTimeout(800);
  }
  if (errors.length) console.log('page errors:', errors.slice(0, 3));
  const summary = {};
  console.log(`\n${COUNT} devices, median of ${RUNS} (ms):`);
  for (const [name, xs] of samples) {
    summary[name] = Math.round(median(xs));
    console.log(`  ${name.padEnd(26)} ${String(summary[name]).padStart(5)}   [${xs.map((x) => Math.round(x)).join(', ')}]`);
  }
  if (JSON_OUT) writeFileSync(JSON_OUT, JSON.stringify(summary, null, 2));
} finally {
  await harness.close();
}
