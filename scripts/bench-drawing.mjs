// Times the drawing at scale (#72): hover, select, a one-device edit, and wheel ticks inside and across a zoom
// band, on a production build of the drive harness, median of N. Each time runs from the input to the frame after
// the page has drawn its answer (two animation frames), measured in the page.
//
// Usage: bash scripts/build-wasm.sh (once), `npm ci` in client/, then
//   node scripts/bench-drawing.mjs [--count 2100] [--runs 5] [--json out.json]
// Overrides: FATHOM_ROOT, PW_PLAYWRIGHT, PW_CHROMIUM, FATHOM_DRIVE_CPU_THROTTLE.
import { copyFileSync, existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { applyDriveCpuThrottle } from './drive-lib/cpuThrottle.mjs';
import { copyHarness, harnessFiles } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT = join(ROOT, 'client');
const DRIVE_LIB = join(ROOT, 'scripts/drive-lib');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const arg = (name, dflt) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : dflt;
};
const COUNT = Number(arg('count', '2100'));
const RUNS = Number(arg('runs', '5'));
const JSON_OUT = arg('json', null);
// `cable-groups-speed` places COUNT devices one by one; `scale` is the bulk estate (scripts/drive-lib/seed.ts).
const SCENE = arg('scene', 'cable-groups-speed');
// --profile: a CPU profile from opening to the first draw, its top self time printed, then stop.
const PROFILE = arg('profile', null); // open | settle (with --long-tasks) | wheel | select | edit | cross | save
const WHEEL_DELTA = Number(arg('wheel-delta', '40'));
// --trace wheel|select|edit: a browser trace of that gesture, its main-thread time by kind of work.
const TRACE = arg('trace', null);
// --shots DIR: a screenshot after opening, after the wheel ticks and after a select, to look at what was timed.
const SHOTS = arg('shots', null);
// --long-tasks MS: after opening, list every task over 200 ms in the next MS ms (what blocks clicks once drawn).
const LONG_TASKS = Number(arg('long-tasks', '0'));
// --probe-edges: after opening, describe the longest cables drawn across the screen (ends, stub or whole, size).
const PROBE_EDGES = process.argv.includes('--probe-edges');

if (!existsSync(join(CLIENT, 'public/engine/fathom_wasm.wasm'))) {
  console.error('client/public/engine/fathom_wasm.wasm does not exist; run: bash scripts/build-wasm.sh');
  process.exit(2);
}

// This run's own harness file names (drive-lib/run.mjs), so a drive running alongside is left alone.
const HARNESS = harnessFiles(CLIENT);
const HARNESS_FILES = [HARNESS.html, HARNESS.tsx, HARNESS.seed, HARNESS.catalogue];

const vite = await import(pathToFileURL(createRequire(join(CLIENT, 'package.json')).resolve('vite')).href);
const out = mkdtempSync(join(tmpdir(), 'fathom-bench-drawing-'));
let server = null;
let browser = null;
try {
  writeFileSync(HARNESS.html, `<!doctype html><html lang="en"><head><meta charset="UTF-8" /><title>bench</title></head><body><div id="root"></div><script type="module" src="${HARNESS.script}"></script></body></html>\n`);
  copyHarness(join(DRIVE_LIB, 'harness.tsx'), HARNESS.tsx, HARNESS);
  copyFileSync(join(DRIVE_LIB, 'seed.ts'), HARNESS.seed);
  copyFileSync(join(DRIVE_LIB, 'catalogue.json'), HARNESS.catalogue);
  console.log('==> building the harness for production');
  await vite.build({
    root: CLIENT,
    configFile: join(CLIENT, 'vite.config.ts'),
    logLevel: 'error',
    build: { outDir: out, emptyOutDir: true, minify: !PROFILE, rollupOptions: { input: { drive: HARNESS.html } } },
  });
} finally {
  for (const f of HARNESS_FILES) rmSync(f, { force: true });
}

/** Main-thread time in a trace by kind of work: the top-level events and the rendering steps inside them. */
function printTrace(trace) {
  const events = (trace.traceEvents ?? trace).filter((e) => e.ph === 'X' && e.dur != null);
  const main = new Map();
  for (const e of events) if (e.name === 'RunTask') main.set(`${e.pid}:${e.tid}`, (main.get(`${e.pid}:${e.tid}`) ?? 0) + e.dur);
  const [thread] = [...main].sort((a, b) => b[1] - a[1])[0] ?? [];
  const by = new Map();
  for (const e of events) if (`${e.pid}:${e.tid}` === thread) by.set(e.name, (by.get(e.name) ?? 0) + e.dur / 1000);
  for (const [k, ms] of [...by].sort((a, b) => b[1] - a[1]).slice(0, 25)) console.log(`  ${String(Math.round(ms)).padStart(7)} ms  ${k}`);
}

/** Self time per function in a CPU profile, the largest 25. */
function printProfile(profiles) {
  const self = new Map();
  const total = new Map();
  for (const profile of [profiles].flat()) {
  const byId = new Map(profile.nodes.map((n) => [n.id, n]));
  const dt = profile.timeDeltas;
  for (let i = 0; i < profile.samples.length; i += 1) {
    const n = byId.get(profile.samples[i]);
    const f = n.callFrame;
    const key = `${f.functionName || '(anonymous)'}  ${f.url.split('/').pop()}:${f.lineNumber + 1}`;
    self.set(key, (self.get(key) ?? 0) + (dt[i] ?? 0) / 1000);
  }
  // Total time per function, counting what it called: where the self time comes from.
  const parent = new Map();
  for (const n of profile.nodes) for (const c of n.children ?? []) parent.set(c, n.id);
  for (let i = 0; i < profile.samples.length; i += 1) {
    const seen = new Set();
    for (let id = profile.samples[i]; id != null; id = parent.get(id)) {
      const f = byId.get(id).callFrame;
      const key = `${f.functionName || '(anonymous)'}  ${f.url.split('/').pop()}:${f.lineNumber + 1}`;
      if (!seen.has(key)) {
        seen.add(key);
        total.set(key, (total.get(key) ?? 0) + (dt[i] ?? 0) / 1000);
      }
    }
  }
  }
  for (const [k, ms] of [...self].sort((a, b) => b[1] - a[1]).slice(0, 40)) console.log(`  ${String(Math.round(ms)).padStart(7)} ms  ${k}`);
  console.log('  -- total');
  for (const [k, ms] of [...total].sort((a, b) => b[1] - a[1]).slice(0, 45)) console.log(`  ${String(Math.round(ms)).padStart(7)} ms  ${k}`);
}

const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  return s.length === 0 ? NaN : s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};

try {
  server = await vite.preview({ root: CLIENT, configFile: false, logLevel: 'error', build: { outDir: out }, preview: { host: '127.0.0.1', port: 0 } });
  const base = server.resolvedUrls.local[0].replace(/\/$/, '');
  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await applyDriveCpuThrottle(page);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));

  const cdp = PROFILE || TRACE ? await page.context().newCDPSession(page) : null;
  if (cdp) await cdp.send('Profiler.enable');
  const profileStart = async (what) => {
    if (TRACE === what) await browser.startTracing(page, { categories: ['devtools.timeline', 'disabled-by-default-devtools.timeline'] });
    if (PROFILE !== what) return;
    await cdp.send('Profiler.setSamplingInterval', { interval: 1000 });
    await cdp.send('Profiler.start');
  };
  const profileStop = async (what) => {
    if (TRACE === what) {
      printTrace(JSON.parse((await browser.stopTracing()).toString()));
      throw new Error('trace written');
    }
    if (PROFILE !== what) return;
    const { profile } = await cdp.send('Profiler.stop');
    printProfile(profile);
    throw new Error('profile written');
  };
  await profileStart('open');
  const opened = Date.now();
  await page.goto(`${base}/${HARNESS.page}?scene=${SCENE}&count=${COUNT}&scale=${arg('scale', '1')}`);
  await page.waitForFunction((n) => document.querySelectorAll('.react-flow__node-chassis').length >= n, Math.min(COUNT, 1), { timeout: 600_000 });
  await page.waitForTimeout(1500);
  console.log(`    ${await page.evaluate(() => document.querySelectorAll('.react-flow__node-chassis').length)} chassis nodes on the canvas`);
  console.log(`==> ${COUNT} devices drawn in ${((Date.now() - opened) / 1000).toFixed(1)} s`);
  await profileStop('open');
  const shot = async (name) => {
    if (SHOTS != null) await page.screenshot({ path: join(SHOTS, `${name}.png`) });
  };
  await shot('1-opened');
  if (PROBE_EDGES) {
    await page.waitForTimeout(1500);
    const probe = await page.evaluate(() => {
      const pane = document.querySelector('.react-flow__pane').getBoundingClientRect();
      const rows = [];
      let inDom = 0;
      let stubs = 0;
      for (const e of document.querySelectorAll('.react-flow__edge')) {
        inDom += 1;
        const stub = e.querySelector('.drawing-cable--stub') != null;
        if (stub) stubs += 1;
        const r = e.getBoundingClientRect();
        if (r.right < pane.left || r.left > pane.right || r.bottom < pane.top || r.top > pane.bottom || r.width + r.height === 0) continue;
        rows.push({ id: e.getAttribute('data-id'), kind: [...e.classList].find((c) => c.startsWith('react-flow__edge-')), stub, w: Math.round(r.width), h: Math.round(r.height), says: e.getAttribute('aria-label') });
      }
      rows.sort((a, b) => b.w * b.w + b.h * b.h - (a.w * a.w + a.h * a.h));
      const tags = [...document.querySelectorAll('.drawing-stub-tag, [class*="stub-tag"]')].length;
      return { inDom, stubs, onScreen: rows.length, wholeOnScreen: rows.filter((r) => !r.stub).length, tags, longest: rows.slice(0, 12), zoom: document.querySelector('.react-flow__viewport').style.transform };
    });
    console.log(JSON.stringify(probe, null, 1));
  }
  if (LONG_TASKS > 0) {
    await profileStart('settle');
    const long = await page.evaluate(
      (ms) =>
        new Promise((done) => {
          const seen = [];
          const t0 = performance.now();
          new PerformanceObserver((list) => {
            for (const e of list.getEntries()) if (e.duration > 200) seen.push([Math.round(e.startTime - t0), Math.round(e.duration)]);
          }).observe({ type: 'longtask', buffered: false });
          setTimeout(() => done(seen), ms);
        }),
      LONG_TASKS,
    );
    console.log(`    tasks over 200 ms in the ${LONG_TASKS} ms after opening (start, length): ${JSON.stringify(long)}`);
    await profileStop('settle');
  }

  // Resolves two frames after the page has done what `act` set off: the frame that drew it has been presented.
  await page.evaluate(() => {
    window.__twoFrames = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(performance.now()))));
  });
  const timed = async (act) => {
    await page.evaluate(() => window.__twoFrames());
    const t0 = await page.evaluate(() => performance.now());
    await act();
    const t1 = await page.evaluate(() => window.__twoFrames());
    return t1 - t0;
  };
  const results = {};
  const crossProfiles = [];
  const saveProfiles = [];
  const record = (name, ms) => {
    (results[name] ??= []).push(ms);
    console.log(`    ${name}: ${Math.round(ms)} ms`);
  };

  const pane = await page.locator('.react-flow__pane').boundingBox();
  const cx = pane.x + pane.width / 2;
  const cy = pane.y + pane.height / 2;
  const band = () => page.evaluate(() => document.querySelector('.drawing')?.getAttribute('data-zoom-band') ?? '');
  const zoom = () => page.evaluate(() => Number(/scale\(([\d.]+)\)/.exec(document.querySelector('.react-flow__viewport').style.transform)?.[1] ?? 'NaN'));

  // Wheel: small Ctrl+wheel ticks at the pane's centre, sorted by whether the band changed. In, then back out.
  await page.mouse.move(cx, cy);
  await profileStart('wheel');
  for (let pass = 0; pass < 40 && ((results['wheel, inside a band']?.length ?? 0) < RUNS || (results['wheel, across a band']?.length ?? 0) < RUNS); pass += 1) {
    const dir = Math.floor(pass / 10) % 2 === 0 ? -1 : 1;
    const before = await band();
    if (PROFILE === 'cross') {
      await cdp.send('Profiler.setSamplingInterval', { interval: 500 });
      await cdp.send('Profiler.start');
    }
    const ms = await timed(async () => {
      await page.keyboard.down('Control');
      await page.mouse.wheel(0, dir * WHEEL_DELTA);
      await page.keyboard.up('Control');
      // The band follows the camera: wait for it to settle before the frames are counted.
      await page.waitForTimeout(0);
    });
    const after = await band();
    if (PROFILE === 'cross') {
      const { profile } = await cdp.send('Profiler.stop');
      if (before !== after) crossProfiles.push(profile);
    }
    record(before === after ? 'wheel, inside a band' : 'wheel, across a band', ms);
  }
  await profileStop('wheel');
  if (PROFILE === 'cross') {
    printProfile(crossProfiles);
    throw new Error('profile written');
  }
  console.log(`    zoom now ${(await zoom()).toFixed(3)}, band ${await band()}`);
  await shot('2-after-wheel');

  // Zoom in until ports are drawn, at the first device, so hover and select act on drawn plates.
  await page.keyboard.press('Escape');
  const first = page.locator('.react-flow__node-chassis', { hasText: 'dev-0001' }).first();
  const dev = (await first.count()) > 0 ? first : page.locator('.react-flow__node-chassis').first();
  await dev.scrollIntoViewIfNeeded().catch(() => {});

  // Select: a press on each of N devices in view, then a press on empty pane.
  const inView = await page.evaluate(() => {
    const out = [];
    for (const el of document.querySelectorAll('.react-flow__node-chassis')) {
      const r = el.getBoundingClientRect();
      if (r.top > 80 && r.bottom < innerHeight - 80 && r.left > 80 && r.right < innerWidth - 400 && r.height > 6) out.push({ x: r.left + 4, y: r.top + r.height / 2 });
      if (out.length >= 12) break;
    }
    return out;
  });
  await profileStart('select');
  for (let i = 0; i < Math.min(RUNS, inView.length); i += 1) {
    record('select a device', await timed(() => page.mouse.click(inView[i].x, inView[i].y)));
    await page.waitForTimeout(200);
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
  }

  await profileStop('select');
  await page.mouse.click(inView[0]?.x ?? cx, inView[0]?.y ?? cy);
  await page.waitForTimeout(300);
  await shot('3-selected');
  await page.keyboard.press('Escape');

  // Hover: onto a device plate and off it again.
  for (let i = 0; i < Math.min(RUNS, inView.length); i += 1) {
    await page.mouse.move(pane.x + 20, pane.y + 20);
    await page.waitForTimeout(150);
    record('hover on', await timed(() => page.mouse.move(inView[i].x, inView[i].y)));
    await page.waitForTimeout(150);
    record('hover off', await timed(() => page.mouse.move(pane.x + 20, pane.y + 20)));
    await page.waitForTimeout(150);
  }

  // Hover a cable: dev-01 and dev-02 are joined by one.
  const edge = page.locator('.react-flow__edge').first();
  if ((await edge.count()) > 0) {
    const e = await edge.boundingBox();
    if (e) {
      for (let i = 0; i < RUNS; i += 1) {
        await page.mouse.move(pane.x + 20, pane.y + 20);
        await page.waitForTimeout(150);
        record('hover a cable', await timed(() => page.mouse.move(e.x + e.width / 2, e.y + e.height / 2)));
        await page.waitForTimeout(150);
      }
    }
  }

  // A one-device edit: rename a device in view, timed from the Enter that saves it.
  const names = await page.evaluate(() => {
    const out = [];
    for (const el of document.querySelectorAll('.drawing-chassis__hostname')) {
      const r = el.getBoundingClientRect();
      if (r.top > 80 && r.bottom < innerHeight - 80 && r.left > 80 && r.right < innerWidth - 400 && r.width > 4) out.push({ x: r.left + r.width / 2, y: r.top + r.height / 2 });
      if (out.length >= 12) break;
    }
    return out;
  });
  await profileStart('edit');
  for (let i = 0; i < Math.min(RUNS, names.length); i += 1) {
    await page.mouse.dblclick(names[i].x, names[i].y);
    const field = page.locator('input.inline-name');
    if (!(await field.waitFor({ timeout: 10_000 }).then(() => true, () => false))) break;
    await field.fill(`bench-${i}`);
    const saves = await page.evaluate(() => window.__saveCount__ ?? 0);
    // --profile save: only from the Enter to the frame that shows the new name, each rename's profile added up.
    if (PROFILE === 'save') {
      await cdp.send('Profiler.setSamplingInterval', { interval: 500 });
      await cdp.send('Profiler.start');
    }
    // When the new name is first on the page, polled each frame, beside when the page has finished with the edit.
    await page.evaluate((want) => {
      window.__nameShown = null;
      const t0 = performance.now();
      const look = () => {
        if ([...document.querySelectorAll('.drawing-chassis__hostname')].some((el) => el.textContent === want)) window.__nameShown = performance.now() - t0;
        else requestAnimationFrame(look);
      };
      requestAnimationFrame(look);
    }, `bench-${i}`);
    record('edit (rename one device)', await timed(() => page.keyboard.press('Enter')));
    record('edit, new name first shown', await page.evaluate(() => window.__nameShown ?? NaN));
    if (PROFILE === 'save') saveProfiles.push((await cdp.send('Profiler.stop')).profile);
    await page.waitForFunction((n) => (window.__saveCount__ ?? 0) > n, saves, { timeout: 60_000 }).catch(() => {});
    await page.waitForTimeout(400);
  }
  await profileStop('edit');
  if (PROFILE === 'save') {
    printProfile(saveProfiles);
    throw new Error('profile written');
  }

  console.log(`\n${COUNT} devices, median of ${RUNS} (ms):`);
  const summary = {};
  for (const [name, xs] of Object.entries(results)) {
    summary[name] = { median: Math.round(median(xs)), n: xs.length, all: xs.map((x) => Math.round(x)) };
    console.log(`  ${name.padEnd(28)} ${String(summary[name].median).padStart(6)}   [${summary[name].all.join(', ')}]`);
  }
  if (errors.length) console.log('page errors:', errors.slice(0, 5));
  if (JSON_OUT) writeFileSync(JSON_OUT, JSON.stringify({ count: COUNT, runs: RUNS, summary }, null, 2));
} finally {
  await browser?.close();
  await server?.close();
  rmSync(out, { recursive: true, force: true });
}
