// Drive the "Ask AI about this design" body (ADR-0109 step 4) and keep screenshots for the Sign-offs card.
//
//   node scripts/drive-ai-ask.mjs [shots-dir]
//
// Ready, answered, refused, AI off; light, dark and phone width, at 2x. No server.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync, copyFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { freePort, harnessFiles } from './drive-lib/run.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT = `${ROOT}/client`;
const SHOTS = resolve(process.argv[2] ?? '/tmp/ai-ask-shots') + '/';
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
  copyFileSync(`${ROOT}/scripts/drive-lib/ai-ask-harness.tsx`, files.tsx);
  vite = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  vite.stdout.on('data', (d) => (log += d.toString()));
  vite.stderr.on('data', (d) => (log += d.toString()));
  const up = await waitForServer(`${base}/${files.page}`, 60_000);
  check('the client dev server answers the harness page', up, up ? '' : log.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch();
  const boxes = {};
  const shoot = async (name, scene, opts = {}) => {
    const context = await browser.newContext({ viewport: opts.viewport ?? { width: 760, height: 980 }, deviceScaleFactor: 2, colorScheme: opts.dark ? 'dark' : 'light' });
    const page = await context.newPage();
    await page.goto(`${base}/${files.page}?s=${scene}`);
    await page.waitForSelector('[data-testid="ai-ask"], [data-testid="in-app-tiers"]', { timeout: 30_000 });
    await page.waitForTimeout(300);
    const box = await page.locator('textarea').first().boundingBox().catch(() => null);
    if (box) boxes[name] = box.height;
    const text = await page.locator('[data-testid="shot"]').innerText();
    await page.screenshot({ path: `${SHOTS}${name}.png` });
    await context.close();
    return text;
  };
  const ready = await shoot('ask-ready', 'ready');
  check('before anything is sent it says who gets the question and what goes with it', /Anthropic at api\.anthropic\.com/.test(ready) && /OS and firmware versions/.test(ready) && /Not sent: IP addresses, free-text notes, passwords Fathom recognises, captured output, files/.test(ready) && /Going out at: layout\./.test(ready) && /18 of your questions left today/.test(ready), ready);
  const answered = await shoot('ask-answered', 'answered');
  check('an answer is shown with a reminder that AI can be wrong', /edge-sw3 has no link drawn/.test(answered) && /AI can be wrong/.test(answered), answered);
  check('the question box keeps a few rows of height beside an answer', (boxes['ask-answered'] ?? 0) >= 60, JSON.stringify(boxes));
  const refused = await shoot('ask-refused', 'refused');
  check('a refusal says why, in words', /does not send those/.test(refused), refused);
  const off = await shoot('ask-off', 'off');
  check('with AI off it says so and offers no box', /AI is stopped on this server/.test(off) && !/Your question/i.test(off), off);
  const addresses = await shoot('ask-ready-addresses', 'addresses');
  check('with addresses chosen the sheet says so on the question', /Going out at: layout and addresses\./.test(addresses) && /also lets it read the addresses/.test(addresses) && !/Not sent: IP addresses/.test(addresses), addresses);
  const wide = await shoot('ask-answered-wide', 'wide');
  check('an answer says which tiers its question went out at', /This question went out at: layout, addresses and notes\./.test(wide), wide);
  const steward = await shoot('steward-tiers', 'steward', { viewport: { width: 760, height: 520 } });
  check('a Steward sees what Fathom’s own AI reads, with notes above the ceiling disabled', /What Fathom’s own AI reads/.test(steward) && /raise that first/.test(steward), steward);
  await shoot('ask-answered-dark', 'answered', { dark: true });
  await shoot('ask-ready-phone', 'ready', { viewport: { width: 390, height: 980 } });
} finally {
  if (browser) await browser.close();
  if (vite) vite.kill('SIGTERM');
  for (const f of [files.html, files.tsx]) rmSync(f, { force: true });
}
console.log(fails.length === 0 ? `\nall checks passed; screenshots in ${SHOTS}` : `\n${fails.length} check(s) failed`);
process.exit(fails.length === 0 ? 0 : 1);
