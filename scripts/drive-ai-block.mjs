// Drive the "Keep this design from AI" body (ADR-0109 decision 4) and keep screenshots for the Sign-offs card.
//
//   node scripts/drive-ai-block.mjs [shots-dir]
//
// Open, kept (a person who can only draw), kept (a Steward), light, dark and phone width, at 2x. No server.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync, copyFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { freePort, harnessFiles } from './drive-lib/run.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT = `${ROOT}/client`;
const SHOTS = resolve(process.argv[2] ?? '/tmp/ai-block-shots') + '/';
mkdirSync(SHOTS, { recursive: true });

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;

const files = harnessFiles(CLIENT);
for (const f of [files.html, files.tsx]) {
  if (existsSync(f)) {
    console.error(`refusing to run: ${f} already exists; remove it first`);
    process.exit(2);
  }
}
const port = await freePort();
const base = `http://127.0.0.1:${port}`;
let vite = null;
let browser = null;
try {
  writeFileSync(
    files.html,
    '<!doctype html>\n<html lang="en"><head><meta charset="UTF-8" /><meta name="viewport" content="width=device-width, initial-scale=1.0" />' +
      `<title>Fathom drive preview (not shipped)</title></head>\n<body><div id="root"></div><script type="module" src="${files.script}"></script></body></html>\n`,
  );
  copyFileSync(`${ROOT}/scripts/drive-lib/ai-block-harness.tsx`, files.tsx);
  vite = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  vite.stdout.on('data', (d) => (log += d.toString()));
  vite.stderr.on('data', (d) => (log += d.toString()));
  const up = await waitForServer(`${base}/${files.page}`, 60_000);
  check('the client dev server answers the harness page', up, up ? '' : log.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch();
  const shoot = async (name, scene, opts = {}) => {
    const context = await browser.newContext({ viewport: opts.viewport ?? { width: 760, height: 520 }, deviceScaleFactor: 2, colorScheme: opts.dark ? 'dark' : 'light' });
    const page = await context.newPage();
    await page.goto(`${base}/${files.page}?s=${scene}`);
    await page.waitForSelector('[data-testid="ai-block-state"]', { timeout: 30_000 });
    await page.waitForTimeout(300);
    const text = await page.locator('[data-testid="shot"]').innerText();
    await page.screenshot({ path: `${SHOTS}${name}.png` });
    await context.close();
    return text;
  };
  const open = await shoot('block-open', 'open');
  check('an open design offers to keep it from AI', /Keep this design from AI/gi.test(open) && /Open to AI/.test(open) && !/Let AI read this design/i.test(open));
  const kept = await shoot('block-kept', 'kept');
  check('a person who cannot clear it is told who can', /A Steward can let AI read this design again/i.test(kept) && !/Let AI read this design\s*$/im.test(kept));
  const steward = await shoot('block-kept-steward', 'kept-steward');
  check('a Steward is offered to let AI read it', /Let AI read this design/i.test(steward));
  await shoot('block-open-dark', 'open', { dark: true });
  await shoot('block-kept-steward-dark', 'kept-steward', { dark: true });
  await shoot('block-open-phone', 'open', { viewport: { width: 390, height: 760 } });
} finally {
  if (browser) await browser.close();
  if (vite) vite.kill('SIGTERM');
  for (const f of [files.html, files.tsx]) rmSync(f, { force: true });
}
console.log(fails.length === 0 ? `\nall checks passed; screenshots in ${SHOTS}` : `\n${fails.length} check(s) failed`);
process.exit(fails.length === 0 ? 0 : 1);
