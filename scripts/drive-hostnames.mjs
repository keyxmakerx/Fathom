// Drives MOD-11 (public hostnames) through the REAL built client against the REAL server (the stack is
// drive-lib/realServer.mjs): a steward makes a design with a Docker host, pastes two containers onto it (immich and
// caddy), then adds hostnames in the host's Containers section. A one-label name and a non-ASCII name are refused in
// the Rust guard's words and nothing is stored; photos.example.net is added on immich, routed via caddy with TLS that
// ends there; the proxy's count follows; an edit and a removal are one change each; a name the host answers itself goes
// in the device's own Hostnames fold; and after a reload the server holds what was written. Light, dark and 390 px.
// PNGs (deviceScaleFactor 2) land in FATHOM_SHOTS, default /tmp/mod11-shots/.
//
//   node scripts/drive-hostnames.mjs
//
// Needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and `fathom_app` roles and a database of its own named by
// FATHOM_DRIVE_DB (default fathom_mod11; its schema is dropped), a built client (`cd client && npm run build`), the server
// binary (`cargo build -p fathom-server --locked`) and Playwright's Chromium. The server is killed BY PORT.
import { mkdirSync } from 'node:fs';
import { check, fails } from './drive-lib/kit.mjs';
import { STEWARD_ADDRESS, realStack } from './drive-lib/realServer.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const SHOTS = (process.env.FATHOM_SHOTS ?? '/tmp/mod11-shots') + '/';
mkdirSync(SHOTS, { recursive: true });

const stack = realStack({ port: 18212, database: process.env.FATHOM_DRIVE_DB ?? 'fathom_mod11', name: 'hostnames' });
const VIEWPORT = { width: 1440, height: 900 };
const PHONE = { width: 390, height: 844 };
const settle = (page, ms = 600) => page.waitForTimeout(ms);

// docker ps --format json, as a Docker host prints it: names, networks and ports are what Fathom keeps.
const ps = (o) => JSON.stringify({ Command: '"/init"', CreatedAt: '2026-11-02 09:14:03 +0000 UTC', ID: 'a1b2c3d4e5f6', Image: 'img:latest', Labels: '', LocalVolumes: '0', Mounts: '', Networks: 'bridge', Ports: '', RunningFor: '3 weeks ago', Size: '0B', State: 'running', Status: 'Up 3 weeks', ...o });
const PS = [
  ps({ Names: 'immich', Networks: 'photos_default', Ports: '0.0.0.0:2283->2283/tcp' }),
  ps({ Names: 'caddy', Networks: 'photos_default', Ports: '0.0.0.0:80->80/tcp, 0.0.0.0:443->443/tcp' }),
].join('\n');

async function main() {
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    const ctx = await browser.newContext({ viewport: VIEWPORT, deviceScaleFactor: 2 });
    const pubkey = await stack.makeBrowserKey(ctx, STEWARD_ADDRESS);
    stack.seedSteward(pubkey);
    await stack.startServer();
    await runProof(ctx);
  } finally {
    await browser.close();
  }
}

async function runProof(ctx) {
  const A = await ctx.newPage();
  const errors = [];
  A.on('pageerror', (e) => errors.push(String(e)));
  const shot = async (name, target = A) => {
    await A.mouse.move(2, 2);
    await settle(A, 400);
    await target.screenshot({ path: `${SHOTS}${name}.png` });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  const inv = (re) => A.locator('.inventory-place button', { hasText: re }).first();
  const containers = () => A.getByTestId('containers-list');
  const under = (name) => containers().locator(':scope > li', { hasText: new RegExp(`^${name}`) });
  const refusal = () => A.getByTestId('hostname-refusal');
  const rowsOf = async (name) => (await under(name).getByTestId('hostname-row').allInnerTexts()).map((t) => t.replace(/\s+/g, ' ').trim());

  await stack.signIn(A);
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.getByTestId('shell-pill').waitFor({ timeout: 20000 });

  // A server, then two containers pasted onto it (the Docker card: names and ports are kept, the rest destroyed).
  await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
  await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });
  await inv(/^Devices/).click();
  await A.getByRole('button', { name: '+ Device' }).click();
  await A.keyboard.type('dockerhost');
  await A.keyboard.press('Enter');
  const role = A.locator('.drawing-editor__field', { has: A.locator('.drawing-editor__field-label', { hasText: /^Role$/ }) });
  await role.waitFor({ timeout: 10000 });
  await role.locator('.drawing-editor__field-value, span').first().click();
  await role.locator('.drawing-editor__field-value, span').first().click().catch(() => {});
  await role.locator('select').selectOption('server');
  await settle(A, 500);

  // The device's own panel has no names yet, so no Hostnames fold, only the way to start one.
  check('H0. a device with no names has no Hostnames fold, only a way to add one', (await A.getByTestId('hostnames-fold').count()) === 0 && (await A.getByTestId('hostname-start').count()) === 1);

  await A.getByRole('button', { name: 'Show on canvas' }).click();
  await settle(A, 1200);
  await A.evaluate((t) => {
    const data = new DataTransfer();
    data.setData('text/plain', t);
    document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
  }, PS);
  await A.getByRole('button', { name: 'Add 2 containers' }).click();
  await settle(A, 800);
  const openContainers = async () => {
    await A.locator('[role=tab]', { hasText: /^details$/i }).last().click();
    const fold = A.getByTestId('containers-fold');
    await fold.waitFor({ timeout: 10000 });
    if ((await fold.getAttribute('open')) === null) await fold.locator('summary').click();
    await containers().waitFor({ timeout: 10000 });
  };
  await openContainers();
  check('H1. the host lists immich and caddy, each with a way to add a hostname', (await containers().locator(':scope > li').count()) === 2 && (await A.getByTestId('hostname-add').count()) === 2);
  check('H2. the footnote is there once', (await A.getByText('Fathom stores the name only and never looks it up.').count()) === 1);

  // --- refused by Rust, in its words: nothing is stored -------------------------------------------------------------
  await under('immich').getByTestId('hostname-add').click();
  await A.getByTestId('hostname-name').fill('nas');
  await A.getByTestId('hostname-submit').click();
  await refusal().waitFor({ timeout: 10000 });
  const oneLabel = await refusal().innerText();
  check('H3. a one-label name is refused in the Rust guard\'s words', /"nas" is a single label/.test(oneLabel) && /nas\.home\.arpa/.test(oneLabel), oneLabel);
  await A.getByTestId('hostname-name').fill('café.example.net');
  await A.getByTestId('hostname-submit').click();
  await A.waitForFunction(() => /letters a to z/.test(document.querySelector('[data-testid=hostname-refusal]')?.textContent ?? ''), null, { timeout: 10000 });
  const accent = await refusal().innerText();
  // The refused text is not quoted back (the guards' review findings, #434): the words name what a hostname may hold.
  check('H4. a non-ASCII name is refused, in plain words, without quoting it', /cannot be used as a hostname/.test(accent) && /letters a to z/.test(accent) && !accent.includes('café'), accent);
  check('H5. nothing was stored by either refusal', (await A.getByTestId('hostnames-list').count()) === 0);

  // --- the real name: on immich, public, routed via caddy with TLS that ends there ----------------------------------
  await A.getByTestId('hostname-name').fill('Photos.Example.net');
  await A.getByTestId('hostname-public').selectOption('public');
  await A.getByTestId('hostname-routed-via').selectOption({ label: 'caddy on dockerhost' });
  await A.getByTestId('hostname-tls').selectOption('terminates');
  await A.getByTestId('hostname-form').evaluate((el) => el.scrollIntoView({ block: 'center' }));
  await shot('MOD11-03-add-form-light');
  await A.getByTestId('hostname-submit').click();
  await under('immich').getByTestId('hostname-row').first().waitFor({ timeout: 10000 });
  const immich = await rowsOf('immich');
  check('H6. immich lists photos.example.net, public, via caddy, TLS ends there (capitals folded)', immich.length === 1 && /^photos\.example\.net public · via caddy, TLS ends there/.test(immich[0]), immich.join(' | '));
  check('H7. caddy says it routes 1 hostname', /Routes 1 hostname$/m.test(await under('caddy').innerText()), await under('caddy').innerText());

  // A second name through the same proxy, TLS passed on, answered by the container's own port.
  await under('immich').getByTestId('hostname-add').click();
  await A.getByTestId('hostname-name').fill('raw.example.net');
  await A.getByTestId('hostname-public').selectOption('inside');
  await A.getByTestId('hostname-served-by').selectOption({ label: 'Its port 2283→2283/tcp' });
  await A.getByTestId('hostname-routed-via').selectOption({ label: 'caddy on dockerhost' });
  await A.getByTestId('hostname-tls').selectOption('passes_through');
  await A.getByTestId('hostname-submit').click();
  await A.waitForFunction(() => document.querySelectorAll('[data-testid=hostname-row]').length === 2, null, { timeout: 10000 });
  const both = await rowsOf('immich');
  check('H8. the second name says which port answers it, inside only, and that TLS passes through', both.some((r) => /^raw\.example\.net answered on port 2283→2283\/tcp · inside only · via caddy, TLS passes through/.test(r)), both.join(' | '));
  check('H9. caddy now says it routes 2 hostnames', /Routes 2 hostnames$/m.test(await under('caddy').innerText()), await under('caddy').innerText());
  await shot('MOD11-01-containers-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('MOD11-02-containers-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  // --- edit, then remove: one change each ------------------------------------------------------------------------------
  await A.getByRole('button', { name: 'Edit photos.example.net' }).click();
  await A.getByTestId('hostname-public').selectOption('inside');
  await A.getByTestId('hostname-note').fill('family photos');
  await A.getByTestId('hostname-submit').click();
  await A.waitForFunction(() => /inside only/.test(document.querySelector('[data-testid=hostname-row]')?.textContent ?? ''), null, { timeout: 10000 });
  const edited = await rowsOf('immich');
  check('H10. the edit changed only what was edited: inside only now, still via caddy, TLS ends there, with its note', /^photos\.example\.net inside only · via caddy, TLS ends there family photos/.test(edited[0]), edited.join(' | '));
  await A.getByRole('button', { name: 'Edit raw.example.net' }).click();
  await A.getByRole('button', { name: 'Remove from design' }).click();
  await A.getByRole('group', { name: 'Remove raw.example.net' }).getByRole('button', { name: 'Remove', exact: true }).click();
  await A.waitForFunction(() => document.querySelectorAll('[data-testid=hostname-row]').length === 1, null, { timeout: 10000 });
  check('H11. the removal took only that name, and caddy now routes 1 hostname', /Routes 1 hostname$/m.test(await under('caddy').innerText()) && (await rowsOf('immich')).length === 1);

  // --- the device's own Hostnames fold: a name the host answers itself ------------------------------------------------
  await A.getByTestId('hostname-start').click();
  await A.getByTestId('hostname-name').fill('dockerhost.home.arpa');
  await A.getByTestId('hostname-public').selectOption('inside');
  await A.getByTestId('hostname-submit').click();
  await A.getByTestId('hostnames-fold').waitFor({ timeout: 10000 });
  const devFold = await A.getByTestId('hostnames-fold').innerText();
  check('H12. the device\'s Hostnames fold appears once it has a name, open, with the footnote', /dockerhost\.home\.arpa/.test(devFold) && /inside only/.test(devFold) && /1 name/.test(devFold) && (await A.getByTestId('hostnames-fold').getAttribute('open')) !== null, devFold);
  await A.getByTestId('hostnames-fold').scrollIntoViewIfNeeded();
  await shot('MOD11-04-device-fold-light');

  // --- the server holds it: after a reload the names are still there -------------------------------------------------
  await settle(A, 3000);
  await A.reload({ waitUntil: 'domcontentloaded' });
  // The design loads from the server again; open the host from the Inventory.
  await A.getByTestId('shell-pill').waitFor({ timeout: 30000 });
  await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
  await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });
  await inv(/^Devices/).click();
  await A.locator('.inv-table__row', { hasText: 'dockerhost' }).first().getByText('dockerhost', { exact: true }).click();
  await A.getByTestId('hostnames-fold').waitFor({ timeout: 30000 });
  check('H13. after a reload the server still holds the device\'s name', /dockerhost\.home\.arpa/.test(await A.getByTestId('hostnames-fold').innerText()));
  await A.getByRole('button', { name: 'Show on canvas' }).click();
  await settle(A, 1200);
  await openContainers();
  const reloaded = await rowsOf('immich');
  check('H14. and immich\'s name, with caddy\'s count', reloaded.length === 1 && /^photos\.example\.net inside only · via caddy, TLS ends there/.test(reloaded[0]) && /Routes 1 hostname$/m.test(await under('caddy').innerText()), reloaded.join(' | '));

  // --- 390 px: on a phone the host's page is the Find tab's, with its Hostnames fold and the edit form --------------------
  await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
  await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });
  await inv(/^Devices/).click();
  await A.locator('.inv-table__row', { hasText: 'dockerhost' }).first().getByText('dockerhost', { exact: true }).click();
  await A.getByTestId('hostnames-fold').waitFor({ timeout: 10000 });
  await A.setViewportSize(PHONE);
  await settle(A, 1000);
  await A.getByTestId('hostnames-fold').waitFor({ timeout: 10000 });
  await A.getByRole('button', { name: 'Edit dockerhost.home.arpa' }).click();
  await A.getByTestId('hostnames-fold').scrollIntoViewIfNeeded();
  await settle(A, 500);
  await shot('MOD11-05-panel-390');
  const overflow = await A.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  const panelOverflow = await A.evaluate(() => {
    const els = [...document.querySelectorAll('.hostnames, .hostnames__form, [data-testid=hostnames-fold]')];
    return Math.max(0, ...els.map((e) => e.scrollWidth - e.clientWidth));
  });
  check('H15. at 390 px wide the page does not scroll sideways', overflow <= 0 && panelOverflow <= 1, `page ${overflow}px, panel ${panelOverflow}px`);
  await A.setViewportSize(VIEWPORT);

  check('F1. no page errors', errors.length === 0, errors.join(' | '));
}

try {
  await main();
} catch (error) {
  console.error(error);
  check('the run completed without throwing', false, String(error));
  console.log(stack.log.slice(-3000));
} finally {
  await stack.cleanup();
}
console.log(fails.length === 0 ? '\nALL PASS' : `\nFAIL: ${fails.length} check(s) failed`);
for (const f of fails) console.log('  - ' + f);
process.exit(fails.length === 0 ? 0 : 1);
