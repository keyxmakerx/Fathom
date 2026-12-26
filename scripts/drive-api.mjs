// Drive the API controls (ADR-0116): the Steward's rule, and the key form's choice of door. Screenshots for the Sign-offs card.
//
//   node scripts/drive-api.mjs [shots-dir]
//
// Light, dark and phone width, at 2x. No server.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync, copyFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { freePort, harnessFiles } from './drive-lib/run.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT = `${ROOT}/client`;
const SHOTS = resolve(process.argv[2] ?? '/mnt/project-files/briefs/api/shots') + '/';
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
  copyFileSync(`${ROOT}/scripts/drive-lib/api-harness.tsx`, files.tsx);
  vite = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  vite.stdout.on('data', (d) => (log += d.toString()));
  vite.stderr.on('data', (d) => (log += d.toString()));
  const up = await waitForServer(`${base}/${files.page}`, 60_000);
  check('the client dev server answers the harness page', up, up ? '' : log.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch();
  const shoot = async (name, scene, opts = {}) => {
    const via = opts.viaScript;
    const context = await browser.newContext({ viewport: opts.viewport ?? { width: 760, height: 900 }, deviceScaleFactor: 2, colorScheme: opts.dark ? 'dark' : 'light' });
    const page = await context.newPage();
    await page.goto(`${base}/${files.page}?s=${scene}`);
    await page.waitForSelector('[data-testid="shot"] *', { timeout: 30_000 });
    if (via) {
      await page.getByTestId('ai-how-script').click();
      await page.getByRole('button', { name: 'It uses a key' }).last().click();
    }
    await page.waitForTimeout(300);
    const text = await page.locator('[data-testid="shot"]').innerText();
    await page.screenshot({ path: `${SHOTS}${name}.png`, fullPage: true });
    await context.close();
    return text;
  };
  const off = await shoot('api-rules-off', 'rules-off', { viewport: { width: 760, height: 360 } });
  check('the Steward sees the API is off until ticked, and no daily ceiling yet', /Scripts and the API/.test(off) && /Off until you turn it on, whatever AI is set to/.test(off) && !/Requests a day for each key/.test(off), off);
  const on = await shoot('api-rules-on', 'rules-on', { viewport: { width: 760, height: 360 } });
  check('with it on the Steward can lower the day ceiling, never above 20000', /Requests a day for each key/.test(on) && /at most 20000/.test(on), on);
  const key = await shoot('api-key', 'key');
  check('with the API on, a new key says what it is for and that it cannot change', /A script using the API/.test(key) && /An AI app/.test(key) && /cannot be changed afterwards/.test(key), key);
  check('on the key tab itself the AI tick is the one chosen', /what it is for/i.test(key) && /reaches the company behind your AI app|goes to the company behind your AI app/.test(key) && !/goes to your script/.test(key), key);
  const viaScript = await shoot('api-key-from-script', 'key', { viaScript: true });
  check('arriving from the script tab, the API tick starts on and the plain words follow it', /goes to your script, and to wherever your script sends it/.test(viaScript) && !/company behind your AI app/.test(viaScript), viaScript);
  const none = await shoot('api-key-off', 'key-off');
  check('with the API off the key form has no such choice', !/A script using the API/.test(none), none);
  await shoot('api-rules-on-dark', 'rules-on', { dark: true, viewport: { width: 760, height: 360 } });
  await shoot('api-key-phone', 'key', { viewport: { width: 390, height: 900 } });
} finally {
  if (browser) await browser.close();
  if (vite) vite.kill('SIGTERM');
  for (const f of [files.html, files.tsx]) rmSync(f, { force: true });
}
console.log(fails.length === 0 ? `\nall checks passed; screenshots in ${SHOTS}` : `\n${fails.length} check(s) failed`);
process.exit(fails.length === 0 ? 0 : 1);
