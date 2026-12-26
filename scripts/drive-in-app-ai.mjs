// Drive Admin › AI with Fathom's own AI (ADR-0109, first step: settings only) in the real client,
// its reads answered by `drive-lib/admin-harness.tsx`, and keep screenshots for the Sign-offs card.
//
//   node scripts/drive-in-app-ai.mjs [shots-dir]
//
// What it checks: nothing saved reads "Off"; the provider list names the hosted providers and offers
// the self-hosted kind only when the operator has listed a host; a hosted provider's address is shown
// fixed and cannot be edited; Save waits for a model and a key; the key field is a password field;
// the page names where the text would go and what that provider keeps; a saved setting shows the
// provider, host and model and "key saved (never shown again)" and never a key; the server switch
// being off says so. Light, dark and phone width, at 2x. No server, no database.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync, copyFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { freePort, harnessFiles } from './drive-lib/run.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT = `${ROOT}/client`;
const SHOTS = resolve(process.argv[2] ?? '/tmp/in-app-ai-shots') + '/';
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
  copyFileSync(`${ROOT}/scripts/drive-lib/admin-harness.tsx`, files.tsx);
  vite = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  vite.stdout.on('data', (d) => (log += d.toString()));
  vite.stderr.on('data', (d) => (log += d.toString()));
  const up = await waitForServer(`${base}/${files.page}`, 60_000);
  check('the client dev server answers the harness page', up, up ? '' : log.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch();
  const ctx = await browser.newContext({ viewport: { width: 1360, height: 900 }, deviceScaleFactor: 2 });
  const errors = [];
  const open = async (ai, context = ctx) => {
    const page = await context.newPage();
    page.on('pageerror', (e) => errors.push(String(e)));
    await page.goto(`${base}/${files.page}?scene=calm&ai=${ai}`);
    await page.waitForSelector('[data-testid="console-tab-ai"]', { state: 'attached', timeout: 30_000 });
    await page.waitForTimeout(500);
    if (await page.locator('[data-testid="side-rail-pick"]').isVisible()) await page.selectOption('[data-testid="side-rail-pick"]', { label: 'AI' });
    else await page.click('[data-testid="console-tab-ai"]');
    await page.waitForSelector('[data-testid="in-app-ai-status"]', { timeout: 15_000 });
    await page.waitForTimeout(300);
    return page;
  };
  const form = (page) => page.locator('form[aria-label="Fathom’s own AI"]');

  // Nothing saved.
  const off = await open('off');
  check('nothing saved reads Off', /Off\./.test(await form(off).innerText()));
  const options = await form(off).locator('#inapp-ai-provider option').allInnerTexts();
  check('the hosted providers are listed and a self-hosted server is not offered until the operator lists one', options.join('|') === 'Anthropic|OpenAI|Google Gemini', options.join('|'));
  check('the key field is a password field', (await form(off).locator('#inapp-ai-key').getAttribute('type')) === 'password');
  check('Save waits for a model and a key', await form(off).getByRole('button', { name: 'Save' }).isDisabled());
  await form(off).locator('#inapp-ai-model').fill('claude-sonnet-5-6');
  await form(off).locator('#inapp-ai-key').fill('sk-ant-api03-not-a-real-key-0000000000');
  check('and then is ready', !(await form(off).getByRole('button', { name: 'Save' }).isDisabled()));
  const keeps = await form(off).locator('[data-testid="in-app-ai-keeps"]').innerText();
  check('the page says the text goes to the provider and what it keeps', /sent to the provider/.test(keeps) && /30 days/.test(keeps), keeps);
  check('a hosted address is shown and fixed', /api\.anthropic\.com/.test(await form(off).innerText()) && (await form(off).locator('#inapp-ai-host').count()) === 0);
  await form(off).locator('#inapp-ai-provider').selectOption('gemini');
  check('Gemini says to use a paid key', /billing on/.test(await form(off).locator('[data-testid="in-app-ai-keeps"]').innerText()));
  await form(off).locator('#inapp-ai-provider').selectOption('anthropic');
  await form(off).scrollIntoViewIfNeeded();
  await form(off).screenshot({ path: `${SHOTS}ai-form-filled.png` });
  await off.reload();
  await off.waitForSelector('[data-testid="in-app-ai-status"]');
  await off.waitForTimeout(300);
  await form(off).screenshot({ path: `${SHOTS}ai-off.png` });

  // A self-hosted server the operator has listed.
  const hosts = await open('hosts');
  await form(hosts).locator('#inapp-ai-provider').selectOption('compatible');
  const listed = await form(hosts).locator('#inapp-ai-host option').allInnerTexts();
  check('a self-hosted server is chosen only from the operator’s list', listed.join('|') === 'llm.harbour.example', listed.join('|'));
  check('and the page says it keeps what it is sent under its own terms', /own operator/.test(await form(hosts).locator('[data-testid="in-app-ai-keeps"]').innerText()));
  await form(hosts).screenshot({ path: `${SHOTS}ai-self-hosted.png` });

  // Saved.
  const set = await open('set');
  const status = await set.locator('[data-testid="in-app-ai-status"]').innerText();
  check('a saved setting shows provider, host and model, the key saved, and that only the test calls it', /Anthropic/.test(status) && /api\.anthropic\.com/.test(status) && /claude-sonnet-5-6/.test(status) && /never shown again/.test(status) && /It is called when someone asks about a design/.test(status), status);
  const waiting = await form(set).locator('[data-testid="in-app-ai-pending"]').innerText();
  check('a change waiting to apply is listed in words, with who asked, when, and Cancel', /OpenAI at api\.openai\.com, model gpt-6-luna/.test(waiting) && /another admin/.test(waiting) && /cancel/i.test(waiting), waiting.replace(/\n/g, ' | '));
  check('Remove is offered once something is saved', (await form(set).getByRole('button', { name: 'Remove the setup and the key' }).count()) === 1);
  check('the wording about the second signature is the true one', /when one can give it/.test(await form(set).locator('[data-testid="in-app-ai-delay"]').innerText()));
  check('the key field asks the browser not to fill an old password', (await form(set).locator('#inapp-ai-key').getAttribute('autocomplete')) === 'new-password');
  check('and no key is on the page', !/sk-/.test(await set.locator('body').innerText()));
  await set.locator('#root').screenshot({ path: `${SHOTS}ai-set.png`, fullPage: true }).catch(() => {});
  await form(set).screenshot({ path: `${SHOTS}ai-form-set.png` });
  await form(set).getByRole('button', { name: 'Test connection' }).click();
  await set.waitForSelector('[data-testid="in-app-ai-test"]', { timeout: 10_000 });
  const tested = await set.locator('[data-testid="in-app-ai-test"]').innerText();
  check('the test says what came back and how many calls are used today', /It answered/.test(tested) && /1 of 100 calls used today/.test(tested), tested);
  await form(set).screenshot({ path: `${SHOTS}ai-form-tested.png` });
  await set.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await set.waitForTimeout(300);
  await form(set).screenshot({ path: `${SHOTS}ai-form-set-dark.png` });

  // Held off by the server switch.
  const stopped = await open('stopped');
  check('with AI turned off on the server it says that is why it would not run', /turned off on this server above/.test(await stopped.locator('[data-testid="in-app-ai-status"]').innerText()));
  await form(stopped).screenshot({ path: `${SHOTS}ai-stopped.png` });

  // Phone width.
  const phone = await browser.newContext({ ...(pw.default ?? pw).devices['iPhone 13'] });
  const pp = await open('set', phone);
  await form(pp).scrollIntoViewIfNeeded();
  await pp.screenshot({ path: `${SHOTS}ai-phone.png`, fullPage: true });
  check('no sideways scroll on a phone', await pp.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1));

  check('no page errors', errors.length === 0, errors.join(' | ').slice(0, 400));
} finally {
  if (browser) await browser.close();
  if (vite) vite.kill('SIGTERM');
  for (const f of [files.html, files.tsx]) rmSync(f, { force: true });
}
console.log(fails.length === 0 ? `\nall checks passed; screenshots in ${SHOTS}` : `\n${fails.length} check(s) failed`);
process.exit(fails.length === 0 ? 0 : 1);
