// Drives NetBird access (schema 0.57, ADR-0113) on the real App over the `canvas` scene: a NetBird network of two
// devices, two groups, a policy (TCP 22 from staff to servers), a resource with a routing peer and a proxy service in
// Inventory > Networks; then a path trace over it names the policy, stops on a port no policy allows, and says a
// service with no sign-in is public. Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-netbird.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';
import { copyHarness, freePort, harnessFiles } from './drive-lib/run.mjs';

const pw = await import(
  process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js'
);
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT
  || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM
  || '/opt/pw-browsers/chromium';
const CLIENT = ROOT + '/client';
const DRIVE_LIB = ROOT + '/scripts/drive-lib';
const PORT = await freePort();
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = `${process.env.FATHOM_SHOTS ?? '/mnt/project-files/reviews/netbird'}/`;
mkdirSync(SHOTS, { recursive: true });

const HARNESS = harnessFiles(CLIENT);
const PREVIEW_HTML = HARNESS.html;
const PREVIEW_TSX = HARNESS.tsx;
const PREVIEW_SEED = HARNESS.seed;
const PREVIEW_CATALOGUE = HARNESS.catalogue;

// Step 0: the wasm artefact.
const WASM_ARTIFACT = CLIENT + '/public/engine/fathom_wasm.wasm';
if (!existsSync(WASM_ARTIFACT)) {
  console.log('==> building the wasm artefact (missing): bash scripts/build-wasm.sh');
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
check('the wasm artefact exists', existsSync(WASM_ARTIFACT), WASM_ARTIFACT);

// Step 1: copy the shared throwaway harness into `client/`. Refuses to run
// if any of these already exists, so it never overwrites another run's files.
for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
  if (existsSync(f)) {
    console.error(`refusing to run: ${f} already exists (left from an earlier run?); remove it first`);
    process.exit(2);
  }
}
writeFileSync(
  PREVIEW_HTML,
  `<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Fathom — proof preview (throwaway, not shipped)</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="${HARNESS.script}"></script>
  </body>
</html>
`,
);
mkdirSync(CLIENT + '/public', { recursive: true });
copyHarness(DRIVE_LIB + '/harness.tsx', PREVIEW_TSX, HARNESS);
copyFileSync(DRIVE_LIB + '/seed.ts', PREVIEW_SEED);
copyFileSync(DRIVE_LIB + '/catalogue.json', PREVIEW_CATALOGUE);
check('drive.html written', existsSync(PREVIEW_HTML));
check('drive.tsx copied from drive-lib/harness.tsx', existsSync(PREVIEW_TSX));
check('drive-seed.ts copied from drive-lib/seed.ts', existsSync(PREVIEW_SEED));
check('drive-catalogue.json copied from drive-lib/catalogue.json', existsSync(PREVIEW_CATALOGUE));

let viteProc = null;
let browser = null;

try {
  console.log(`==> starting the client dev server on port ${PORT}`);
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], {
    cwd: CLIENT,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });

  const up = await waitForServer(`${BASE}/${HARNESS.page}`, 30_000);
  check('client dev server answers /drive.html', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  // -------------------------------------------------------------------------
  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const shot = async (page, name) => {
    await page.screenshot({ path: SHOTS + 'netbird-' + name + '.png' });
    console.log('    wrote ' + SHOTS + 'netbird-' + name + '.png');
  };
  async function open({ w = 1400, h = 900, dark = false, phone = false } = {}) {
    const context = await browser.newContext({ viewport: { width: w, height: h }, colorScheme: dark ? 'dark' : 'light', ...(phone ? { isMobile: true, hasTouch: true } : {}) });
    // A real paste (Ctrl+V of what the page's own clipboard holds) needs these.
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=canvas${phone ? '#inventory?k=networks' : ''}`);
    await page.waitForSelector(phone ? '.inventory-place' : '.react-flow__pane', { timeout: 30_000 });
    await page.waitForTimeout(1200);
    return { context, page, pageErrors };
  }
  const T = (page, id) => page.locator(`[data-testid=${id}]`);
  const settle = (page, ms = 700) => page.waitForTimeout(ms);
  const optionTexts = (sel) => sel.locator('option').allInnerTexts();
  // Pick an option by a pattern on its text (the design's own names, never typed ids).
  async function pick(sel, re) {
    const texts = await optionTexts(sel);
    const i = texts.findIndex((t) => re.test(t));
    if (i < 0) throw new Error(`no option ${re} in ${texts.join(' | ')}`);
    await sel.selectOption({ index: i });
    return texts[i];
  }

  const vpns = (page) => page.locator('section.vpns');
  async function toInventory(page) {
    if ((await page.locator('section.vpns').count()) > 0) return;
    await page.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
    await page.waitForSelector('.inventory-place__kind', { timeout: 15_000 });
    await page.locator('.inventory-place__kind', { hasText: 'Networks' }).click();
    await page.waitForSelector('section.vpns', { timeout: 15_000 });
  }
  async function addVpn(page, name, provider, range) {
    await vpns(page).getByRole('button', { name: 'Add VPN' }).click();
    const f = page.getByRole('form', { name: 'Add VPN' });
    await f.getByLabel('Name').fill(name);
    await f.getByLabel('Provider').selectOption(provider);
    await f.getByLabel('Range').fill(range);
    await f.getByRole('button', { name: 'Add VPN' }).click();
    await settle(page, 400);
  }
  async function addMember(page, re, address) {
    const f = page.getByRole('form', { name: 'Add a device to the VPN' });
    await pick(f.getByLabel('Device'), re);
    await f.getByLabel('Its VPN address').fill(address);
    await f.getByRole('button', { name: 'Add' }).click();
    await settle(page, 400);
  }
  const member = (page, host) => vpns(page).locator('.vpns__member', { hasText: host });

  const nb = (page) => page.locator('section.nb');
  const addOne = async (page, form, a, b) => {
    const f = page.getByRole('form', { name: form });
    await f.getByRole('textbox').first().fill(a);
    if (b !== undefined) await f.getByRole('textbox').nth(1).fill(b);
    await f.getByRole('button').click();
    await settle(page, 350);
  };

  for (const tag of ['light', 'dark', 'phone']) {
    const dark = tag === 'dark';
    const { context, page, pageErrors } = await open(tag === 'phone' ? { w: 390, h: 844, phone: true } : { dark });
    await toInventory(page);
    await addVpn(page, 'netbird-home', 'netbird', '100.80.0.0/16');
    await addMember(page, /^fw-01$/, '100.80.1.1');
    await addMember(page, /^core-sw-01$/, '100.80.1.2');
    check(`[${tag}] a NetBird network shows the access section`, (await nb(page).count()) === 1);
    check(`[${tag}] and says nothing is judged until a policy is added`, /does not judge this network/.test(await nb(page).innerText()));

    await addOne(page, 'Add a group', 'staff');
    await addOne(page, 'Add a group', 'servers');
    const row = (name) => nb(page).locator('[data-group-id]', { has: page.getByLabel('Group name') }).filter({ has: page.locator(`input[value="${name}"]`) });
    await pick(row('staff').getByLabel('Add to staff'), /^fw-01$/);
    await settle(page, 350);
    await pick(row('servers').getByLabel('Add to servers'), /^core-sw-01$/);
    await settle(page, 350);
    check(`[${tag}] each device is in its group`, (await nb(page).locator('.nb__chip').allInnerTexts()).map((t) => t.replace(/\s*×$/, '').trim()).sort().join(',') === 'core-sw-01,fw-01');

    await addOne(page, 'Add a policy', 'staff-ssh');
    const pol = nb(page).locator('[data-policy-id]').first();
    await pol.getByLabel('staff-ssh protocol').selectOption('tcp');
    await pol.getByLabel('staff-ssh ports').fill('22');
    await pol.getByRole('button', { name: 'Save' }).click();
    await settle(page, 350);
    await pol.getByRole('group', { name: 'From' }).getByLabel('staff').check();
    await settle(page, 350);
    await nb(page).locator('[data-policy-id]').first().getByRole('group', { name: 'To' }).getByLabel('servers').check();
    await settle(page, 350);
    // A key typed where a port goes is refused, not stored.
    await nb(page).locator('[data-policy-id]').first().getByLabel('staff-ssh ports').fill('2WF+k/FE9kbKAlAY1+B/UTfUyDHuo2ufDyiYu17aQ+U=');
    await nb(page).locator('[data-policy-id]').first().getByRole('button', { name: 'Save' }).click();
    await settle(page, 300);
    const portError = await nb(page).locator('[data-policy-id]').first().locator('.vpns__error').innerText().catch(() => '');
    check(`[${tag}] a key typed as a port is refused`, /is not a port/.test(portError));
    check(`[${tag}] and the refusal does not repeat the key`, !/2WF/.test(portError) && /^That is not a port\. Write a number from 1 to 65535, or a range like 8000-8100\.$/.test(portError.trim()), portError);
    await nb(page).locator('[data-policy-id]').first().getByLabel('staff-ssh ports').fill('22');

    await addOne(page, 'Add a service', 'wiki', 'wiki.example.com');
    const svc = nb(page).locator('[data-service-id]').first();
    check(`[${tag}] a new service says it is public`, /No sign-in: public/.test(await svc.innerText()));
    await pick(svc.getByLabel('Point wiki at'), /^core-sw-01$/);
    await settle(page, 350);
    // The sidebar counts the VPN under Networks, and the undo toast stays clear of the Resources form.
    if (tag !== 'phone') {
      const nets = await page.locator('.inventory-place__kind', { hasText: 'Networks' }).innerText();
      check(`[${tag}] the sidebar counts the VPN under Networks`, /\b[1-9]\d*\s*$/.test(nets.trim()), nets);
      // The panel leaves room below its last row, so a form can always be scrolled clear of the toast.
      await nb(page).getByRole('form', { name: 'Add a resource' }).evaluate((el) => el.scrollIntoView({ block: 'center', inline: 'start' }));
      await settle(page, 200);
      const toast = await page.locator('.change-toast').boundingBox();
      const form = await nb(page).getByRole('form', { name: 'Add a resource' }).boundingBox();
      const over = toast && form && toast.x < form.x + form.width && toast.x + toast.width > form.x && toast.y < form.y + form.height && toast.y + toast.height > form.y;
      check(`[${tag}] the undo toast does not cover the Resources form`, !!toast && !!form && !over, JSON.stringify({ toast, form }));
    }
    if (tag === 'phone') {
      const wide = await page.evaluate(() => {
        for (let e = document.querySelector('section.nb'); e; e = e.parentElement) e.scrollLeft = 0;
        const w = window.innerWidth;
        return [...document.querySelectorAll('section.nb *, section.nb')].filter((e) => e.getBoundingClientRect().right > w + 1 || e.getBoundingClientRect().left < -1).slice(0, 6).map((e) => `${e.tagName}.${e.className}:${Math.round(e.getBoundingClientRect().right)}`);
      });
      check('[phone] no NetBird control runs off the right edge', wide.length === 0, wide.join(' | '));
    }
    await shot(page, `01-access-${tag}`);

    if (tag === 'light') {
      await page.locator('.shell-bar__tab', { hasText: 'Canvas' }).click();
      await page.waitForSelector('.react-flow__pane', { timeout: 15_000 });
      await page.click('button[aria-label="Fit to view"]').then(() => settle(page, 700));
      await page.locator('.react-flow__node-chassis', { hasText: 'fw-01' }).click({ button: 'right', position: { x: 20, y: 10 } });
      await page.locator('.drawing-context-menu__item', { hasText: 'Trace from here' }).click();
      await page.locator('[data-testid=trace-to]').fill('100.80.1.2');
      await page.locator('[data-testid=trace-flow]').fill('TCP 22');
      await settle(page, 700);
      const ok = await page.locator('[data-testid=trace-panel]').innerText();
      check('a trace names the policy that allows it', /policy staff-ssh allows TCP 22 from staff to servers/.test(ok), ok);
      check('and the proxy service that publishes the far end, public', /published by NetBird's reverse proxy as wiki\.example\.com/.test(ok) && /the service is public/.test(ok), ok);
      await shot(page, '02-trace-allowed');
      await page.locator('[data-testid=trace-flow]').fill('TCP 443');
      await settle(page, 700);
      const stop = await page.locator('[data-testid=trace-panel]').innerText();
      check('a port no policy allows stops with could not establish', /no policy in the design allows staff to servers for this flow/.test(stop) && /could not establish/i.test(stop), stop);
      await shot(page, '03-trace-stopped');
    }
    check(`[${tag}] no uncaught page errors`, pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }

  await browser.close();
  browser = null;
} finally {
  // Cleanup, even on failure — nothing the harness needs may stay in `client/`.
  if (browser) await browser.close().catch(() => {});
  if (viteProc) {
    viteProc.kill();
    try { execFileSync('fuser', ['-k', `${PORT}/tcp`]); } catch { /* nothing was listening */ }
  }
  for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
    if (existsSync(f)) rmSync(f);
  }
  check('drive.html removed', !existsSync(PREVIEW_HTML));
  check('drive.tsx removed', !existsSync(PREVIEW_TSX));
  check('drive-seed.ts removed', !existsSync(PREVIEW_SEED));
  check('drive-catalogue.json removed', !existsSync(PREVIEW_CATALOGUE));
}

console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
