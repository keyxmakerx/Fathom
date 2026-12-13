// Drive the reworked Admin console (ADR-0108) in the real client, its reads answered by
// `drive-lib/admin-harness.tsx`, and keep a screenshot of each page for the Sign-offs card.
//
//   node scripts/drive-admin-console.mjs [shots-dir]
//
// What it checks: Admin opens on Health; the section list on the left has Health, then People, Watch, What it runs
// and Settings; Health's amber tiles and the Admin pill's count; the signing card's tick gates Sign; the admin who
// asked hands over a setup code once, with its /setup# address, and Done waits for the tick; Security answers a flag;
// History folds a burst and groups by day; Engines sits under What it runs; on a phone the list becomes a picker.
// It needs a built wasm engine (`bash scripts/build-wasm.sh`) and Playwright's Chromium. No server, no database.

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync, copyFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { freePort, harnessFiles } from './drive-lib/run.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CLIENT = `${ROOT}/client`;
const SHOTS = resolve(process.argv[2] ?? '/tmp/admin-shots') + '/';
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
  const page = await ctx.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  const shot = (name) => page.screenshot({ path: `${SHOTS}${name}.png`, fullPage: true });

  await page.goto(`${base}/${files.page}?scene=busy`);
  await page.waitForSelector('[data-testid="console-health"]', { timeout: 30_000 });
  await page.waitForSelector('.health-tile', { timeout: 15_000 });
  await page.waitForTimeout(600);
  const rail = await page.locator('nav.org-rail').innerText();
  check('Admin opens on Health, with the section list on the left', /Health[\s\S]*People[\s\S]*Accounts[\s\S]*Watch[\s\S]*Security[\s\S]*History[\s\S]*What it runs[\s\S]*Engines[\s\S]*Firmware[\s\S]*AI[\s\S]*Settings[\s\S]*Server[\s\S]*Mail/i.test(rail), rail.replace(/\n/g, ' · '));
  const amber = await page.locator('.health-tile--attn').count();
  check('Health shows the key file and mail amber, the rest plain', amber === 2, `${amber} amber tiles`);
  const pill = (await page.locator('[data-testid="shell-admin-pill"]').innerText()).trim();
  check('the Admin pill stays outlined and carries the count (two tiles and one signature)', /3/.test(pill) && (await page.locator('[data-testid="shell-admin-pill"] .shell-admin-pill__count').count()) === 1, pill);
  const sign = page.locator('[data-testid^="sign-operator-"]').first();
  check('a colleague’s request waits for this admin’s signature on Health', (await sign.count()) === 1);
  check('Sign waits for the tick', await sign.getByRole('button', { name: 'Sign' }).isDisabled());
  await shot('01-health');
  await sign.locator('input[type=checkbox]').check();
  check('and the tick enables it', !(await sign.getByRole('button', { name: 'Sign' }).isDisabled()));
  await sign.screenshot({ path: `${SHOTS}02-sign-step.png` });

  await page.click('[data-testid="console-tab-accounts"]');
  await page.waitForSelector('[data-testid="operators-table"]');
  const table = await page.locator('[data-testid="operators-table"]').innerText();
  check('Accounts lists the seat waiting for its setup code, and the open request with Cancel', /waiting for their setup code/.test(table) && /cancel request/i.test(table), table.replace(/\n/g, ' | ').slice(0, 300));
  await shot('03-accounts');
  const seat = page.locator('[data-testid^="setup-code-"]').first();
  await seat.getByRole('button', { name: 'Make the setup code' }).click();
  await seat.locator('[data-testid="setup-code"]').waitFor();
  const code = await seat.locator('[data-testid="setup-code"]').innerText();
  const addr = await seat.locator('.handover__addr').innerText();
  check('the setup code is shown once, as op_…, with its /setup# address', /^op_[0-9a-f]{64}$/.test(code.trim()) && addr.includes(`/setup#${code.trim()}`), `${code.slice(0, 12)}… ${addr.slice(0, 40)}…`);
  check('Done waits for “I have given Ben the code”', await seat.getByRole('button', { name: 'Done' }).isDisabled());
  const posts = await page.evaluate(() => window.__posts__.filter((p) => p.includes('/setup-code')));
  check('it was asked for by POST /admin/operators/{id}/setup-code', posts.length === 1, posts.join(', '));
  await seat.scrollIntoViewIfNeeded();
  await seat.screenshot({ path: `${SHOTS}04-setup-code.png` });

  await page.click('[data-testid="console-tab-security"]');
  await page.waitForSelector('[data-testid="console-security"] .sig');
  const flags = await page.locator('[data-testid="console-security"] .flag:not(.flag--done)').count();
  check('Security shows the two open flags and the four signals', flags === 2 && (await page.locator('.sig').count()) === 4, `${flags} open`);
  await shot('05-security');
  await page.locator('[data-testid="console-security"] .flag').first().getByRole('button', { name: 'Looks fine' }).click();
  await page.waitForTimeout(300);
  const decided = await page.evaluate(() => window.__posts__.filter((p) => p.startsWith('/admin/security/flags/')));
  check('“Looks fine” posts the decision for that flag', decided.length === 1, decided.join(', '));

  await page.click('[data-testid="console-tab-history"]');
  await page.waitForSelector('[data-testid="activity-table"]');
  const bursts = await page.locator('.hist-row__burst').count();
  const days = await page.locator('th.hist-day').count();
  check('History folds the runs and groups by day', bursts === 2 && days === 3, `${bursts} folded runs, ${days} days`);
  await page.locator('.hist-row__burst').first().click();
  await shot('06-history');

  await page.click('[data-testid="console-tab-engines"]');
  await page.waitForSelector('[data-testid="admin-engines"]');
  await shot('07-engines');

  await page.click('[data-testid="console-tab-health"]');
  await page.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await page.waitForTimeout(300);
  await shot('08-health-dark');
  await page.evaluate(() => document.documentElement.removeAttribute('data-theme'));

  const phone = await browser.newContext({ ...(pw.default ?? pw).devices['iPhone 13'] });
  const pp = await phone.newPage();
  await pp.goto(`${base}/${files.page}?scene=busy`);
  await pp.waitForSelector('.health-tile', { timeout: 30_000 });
  await pp.waitForTimeout(600);
  check('on a phone the section list is a picker', await pp.locator('[data-testid="side-rail-pick"]').isVisible());
  await pp.screenshot({ path: `${SHOTS}09-phone-health.png`, fullPage: true });

  const calm = await ctx.newPage();
  await calm.goto(`${base}/${files.page}?scene=calm`);
  await calm.waitForSelector('.health-tile', { timeout: 30_000 });
  await calm.waitForTimeout(600);
  check('on a calm server nothing is amber and the pill has no count', (await calm.locator('.health-tile--attn').count()) === 0 && (await calm.locator('.shell-admin-pill__count').count()) === 0);
  await calm.screenshot({ path: `${SHOTS}10-health-calm.png`, fullPage: true });

  check('no page errors', errors.length === 0, errors.join(' | ').slice(0, 400));
} finally {
  if (browser) await browser.close();
  if (vite) vite.kill('SIGTERM');
  for (const f of [files.html, files.tsx]) rmSync(f, { force: true });
}
console.log(fails.length === 0 ? `\nall checks passed; screenshots in ${SHOTS}` : `\n${fails.length} check(s) failed`);
process.exit(fails.length === 0 ? 0 : 1);
