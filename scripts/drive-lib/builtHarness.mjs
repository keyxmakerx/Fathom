// The drive harness built for production and served by Vite's preview server, with a Chromium on it: what
// bench-drawing.mjs times and drive-estate.mjs checks at estate size (#72). A production build, because the
// dev server's per-module serving and React's development checks make an estate scene minutes slow to open.
//
//   const h = await openBuiltHarness({ minify });  ...  await h.open(page, 'scale', { count: 1992, scale: 1.04 });  ...  await h.close();
import { copyFileSync, existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { copyHarness, harnessFiles } from './run.mjs';

export const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const CLIENT = join(ROOT, 'client');
const DRIVE_LIB = join(ROOT, 'scripts/drive-lib');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';

export async function openBuiltHarness({ minify = true } = {}) {
  if (!existsSync(join(CLIENT, 'public/engine/fathom_wasm.wasm'))) {
    console.error('client/public/engine/fathom_wasm.wasm does not exist; run: bash scripts/build-wasm.sh');
    process.exit(2);
  }
  const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
  const { chromium } = pw.default ?? pw;
  // This run's own harness file names (drive-lib/run.mjs), so a drive running alongside is left alone.
  const harness = harnessFiles(CLIENT);
  const files = [harness.html, harness.tsx, harness.seed, harness.catalogue];
  const vite = await import(pathToFileURL(createRequire(join(CLIENT, 'package.json')).resolve('vite')).href);
  const out = mkdtempSync(join(tmpdir(), 'fathom-built-harness-'));
  try {
    writeFileSync(harness.html, `<!doctype html><html lang="en"><head><meta charset="UTF-8" /><title>drive</title></head><body><div id="root"></div><script type="module" src="${harness.script}"></script></body></html>\n`);
    copyHarness(join(DRIVE_LIB, 'harness.tsx'), harness.tsx, harness);
    copyFileSync(join(DRIVE_LIB, 'seed.ts'), harness.seed);
    copyFileSync(join(DRIVE_LIB, 'catalogue.json'), harness.catalogue);
    console.log('==> building the harness for production');
    await vite.build({
      root: CLIENT,
      configFile: join(CLIENT, 'vite.config.ts'),
      logLevel: 'error',
      build: { outDir: out, emptyOutDir: true, minify, rollupOptions: { input: { drive: harness.html } } },
    });
  } finally {
    for (const f of files) rmSync(f, { force: true });
  }
  const server = await vite.preview({ root: CLIENT, configFile: false, logLevel: 'error', build: { outDir: out }, preview: { host: '127.0.0.1', port: 0 } });
  const base = server.resolvedUrls.local[0].replace(/\/$/, '');
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  return {
    browser,
    /** Open `scene` and wait until its devices are on the canvas; `params` go on the URL. */
    async open(page, scene, params = {}) {
      const q = new URLSearchParams({ scene, ...Object.fromEntries(Object.entries(params).map(([k, v]) => [k, String(v)])) });
      await page.goto(`${base}/${harness.page}?${q}`);
      await page.waitForFunction(() => document.querySelectorAll('.react-flow__node-chassis').length >= 1, null, { timeout: 600_000 });
    },
    async close() {
      await browser.close().catch(() => {});
      await server.close().catch(() => {});
      rmSync(out, { recursive: true, force: true });
    },
  };
}
