// Drives MOD-12 (DNS) through the REAL built client against the REAL server (the stack is drive-lib/realServer.mjs): a
// steward makes a design with a firewall ("painite") and a Docker host ("dockerhost", a Pi-hole container pasted onto it).
// Unbound goes on the firewall and Pi-hole in the container; a self-forward and a second Unbound on one box are refused
// in the Rust guard's words and nothing is stored; Unbound forwards to Pi-hole for everything and to a CoreDNS on the
// host for one domain; outside forwarders are set (a name is refused); a zone is served; the target's panel says who
// forwards to it; and after a reload the server holds it all. (The OPNsense paste's DNS servers are checked in
// drive-opnsense-paste.mjs, whose harness accepts a paste's provenance.) Light, dark and 390 px. PNGs (deviceScaleFactor 2) land in FATHOM_SHOTS, default /tmp/mod12-shots/.
//
//   node scripts/drive-dns.mjs
//
// Needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and `fathom_app` roles and a database of its own named by
// FATHOM_DRIVE_DB (default fathom_mod12_drive; its schema is dropped), a built client (`cd client && npm run build`), the
// server binary (`cargo build -p fathom-server --locked`) and Playwright's Chromium. The server is killed BY PORT.
import { mkdirSync } from 'node:fs';
import { check, fails } from './drive-lib/kit.mjs';
import { STEWARD_ADDRESS, realStack } from './drive-lib/realServer.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const SHOTS = (process.env.FATHOM_SHOTS ?? '/tmp/mod12-shots') + '/';
mkdirSync(SHOTS, { recursive: true });


const stack = realStack({ port: 18216, database: process.env.FATHOM_DRIVE_DB ?? 'fathom_mod12_drive', name: 'dns' });
const VIEWPORT = { width: 1440, height: 900 };
const PHONE = { width: 390, height: 844 };
const settle = (page, ms = 600) => page.waitForTimeout(ms);

const ps = (o) => JSON.stringify({ Command: '"/init"', CreatedAt: '2026-11-02 09:14:03 +0000 UTC', ID: 'a1b2c3d4e5f6', Image: 'img:latest', Labels: '', LocalVolumes: '0', Mounts: '', Networks: 'bridge', Ports: '', RunningFor: '3 weeks ago', Size: '0B', State: 'running', Status: 'Up 3 weeks', ...o });
const PS = [
  ps({ Names: 'pihole', Networks: 'dns_default', Ports: '0.0.0.0:53->53/tcp, 0.0.0.0:8080->80/tcp' }),
  ps({ Names: 'whoami', Networks: 'dns_default', Ports: '0.0.0.0:8081->80/tcp' }),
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
  const shot = async (name) => {
    await A.mouse.move(2, 2);
    await settle(A, 400);
    await A.screenshot({ path: `${SHOTS}${name}.png` });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  const paste = (text) =>
    A.evaluate((t) => {
      const data = new DataTransfer();
      data.setData('text/plain', t);
      document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
    }, text);
  const inv = (re) => A.locator('.inventory-place button', { hasText: re }).first();
  const fold = () => A.getByTestId('dns-fold');
  const refusal = () => A.getByTestId('dns-refusal');
  const flat = (t) => t.replace(/\s+/g, ' ').trim();
  const linesOf = async (scope) => (await scope.getByTestId('dns-lines').first().locator('li').allInnerTexts()).map(flat);
  const goInventory = async () => {
    await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
    await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });
    await inv(/^Devices/).click();
  };
  const openDevice = async (name) => {
    await goInventory();
    await A.locator('.inv-table__row', { hasText: name }).first().getByText(name, { exact: true }).click();
  };
  const addDevice = async (name, role) => {
    await goInventory();
    await A.getByRole('button', { name: '+ Device' }).click();
    await A.keyboard.type(name);
    await A.keyboard.press('Enter');
    const field = A.locator('.drawing-editor__field', { has: A.locator('.drawing-editor__field-label', { hasText: /^Role$/ }) });
    await field.waitFor({ timeout: 10000 });
    await field.locator('.drawing-editor__field-value, span').first().click();
    await field.locator('.drawing-editor__field-value, span').first().click().catch(() => {});
    await field.locator('select').selectOption(role);
    await settle(A, 500);
  };

  await stack.signIn(A);
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.getByTestId('shell-pill').waitFor({ timeout: 20000 });
  await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
  await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });

  // --- Unbound on the firewall ---------------------------------------------------------------------------------------
  await addDevice('painite', 'firewall');
  check('D0. a device with no DNS server has no DNS fold, only a way to add one', (await fold().count()) === 0 && (await A.getByTestId('dns-start').count()) === 1);
  await A.getByTestId('dns-start').click();
  await A.getByTestId('dns-software').selectOption('unbound');
  await A.getByTestId('dns-role').selectOption('resolver');
  await A.getByTestId('dns-submit').click();
  await fold().waitFor({ timeout: 10000 });
  check('D1. the firewall has a DNS fold: "DNS · Unbound · resolver", open, with the footnote', /DNS · Unbound · resolver/.test(await fold().innerText()) && (await fold().getAttribute('open')) !== null && /never asks a DNS server anything/.test(await fold().innerText()));

  // A second Unbound on the same box is refused in the Rust guard's words, and nothing is stored.
  await A.getByTestId('dns-add').click();
  await A.getByTestId('dns-submit').click();
  await refusal().waitFor({ timeout: 10000 });
  const twice = await refusal().innerText();
  check('D2. a second Unbound on the same device is refused in the Rust guard\'s words', /This device already runs Unbound\. Edit that one instead/.test(twice), twice);
  await A.getByTestId('dns-software').selectOption('dnsmasq');
  check('D3. the refusal clears on the next edit', (await refusal().count()) === 0);
  await A.getByRole('button', { name: 'Cancel' }).click();
  check('D4. the refused server was not stored', (await A.getByTestId('dns-server').count()) === 1);

  // --- Pi-hole in a container on a Docker host -------------------------------------------------------------------------
  await addDevice('dockerhost', 'server');
  await A.getByRole('button', { name: 'Show on canvas' }).click();
  await settle(A, 1200);
  await paste(PS);
  await A.getByRole('button', { name: 'Add 2 containers' }).click();
  await settle(A, 800);
  const openContainers = async () => {
    await A.locator('[role=tab]', { hasText: /^details$/i }).last().click();
    const f = A.getByTestId('containers-fold');
    await f.waitFor({ timeout: 10000 });
    if ((await f.getAttribute('open')) === null) await f.locator('summary').click();
    await A.getByTestId('containers-list').waitFor({ timeout: 10000 });
  };
  await openContainers();
  const pihole = () => A.getByTestId('containers-list').locator(':scope > li', { hasText: /^pihole/ });
  await pihole().getByTestId('dns-add').click();
  await A.getByTestId('dns-software').selectOption('pihole');
  await A.getByTestId('dns-submit').click();
  await pihole().getByTestId('dns-server').waitFor({ timeout: 10000 });
  check('D5. the container\'s DNS server is under the container: "DNS · Pi-hole · resolver"', /DNS · Pi-hole · resolver/.test(await pihole().innerText()), await pihole().innerText());

  // A CoreDNS on the host itself, the one-domain target.
  await A.getByTestId('dns-start').click();
  await A.getByTestId('dns-software').selectOption('coredns');
  await A.getByTestId('dns-role').selectOption('authoritative');
  await A.getByTestId('dns-submit').click();
  await fold().waitFor({ timeout: 10000 });
  check('D6. the host\'s own DNS fold holds CoreDNS, apart from the container\'s', /DNS · CoreDNS · authoritative/.test(await fold().innerText()) && !/Pi-hole/.test(await fold().innerText()), await fold().innerText());
  
  // --- forwards from Unbound ---------------------------------------------------------------------------------------------
  await openDevice('painite');
  await fold().waitFor({ timeout: 10000 });
  await fold().getByTestId('dns-forward').click();
  await A.getByTestId('dns-forward-target').selectOption({ label: 'painite (Unbound)' });
  await A.getByTestId('dns-submit').click();
  await refusal().waitFor({ timeout: 10000 });
  const itself = await refusal().innerText();
  check('D7. a forward to itself is refused in the Rust guard\'s words', /A DNS server cannot forward to itself\. Pick another server in the design/.test(itself), itself);
  await A.getByTestId('dns-forward-target').selectOption({ label: 'pihole on dockerhost (Pi-hole)' });
  check('D8. and the refusal clears on the next edit', (await refusal().count()) === 0);
  await A.getByTestId('dns-forward-form').evaluate((el) => el.scrollIntoView({ block: 'center' }));
  await shot('MOD12-03-forward-form-light');
  await A.getByTestId('dns-submit').click();
  await fold().getByTestId('dns-forward-row').first().waitFor({ timeout: 10000 });
  check('D9. Unbound forwards to Pi-hole for everything: a forward, not a note', /^Forwards to pihole on dockerhost \(Pi-hole\) for everything/.test((await linesOf(fold()))[0]), (await linesOf(fold())).join(' | '));

  // The same forward twice is refused.
  await fold().getByTestId('dns-forward').click();
  await A.getByTestId('dns-forward-target').selectOption({ label: 'pihole on dockerhost (Pi-hole)' });
  await A.getByTestId('dns-submit').click();
  await refusal().waitFor({ timeout: 10000 });
  check('D10. the same forward twice is refused', /already forwards everything to that server/.test(await refusal().innerText()), await refusal().innerText());
  // One domain, to CoreDNS on the host (a capital in the domain is folded down by the document layer).
  await A.getByTestId('dns-forward-target').selectOption({ label: 'dockerhost (CoreDNS)' });
  await A.getByTestId('dns-forward-scope').selectOption('domain');
  await A.getByTestId('dns-forward-domain').fill('Lab.Internal');
  await A.getByTestId('dns-submit').click();
  await A.waitForFunction(() => document.querySelectorAll('[data-testid=dns-forward-row]').length === 2, null, { timeout: 10000 });
  const lines = await linesOf(fold());
  check('D11. and for one domain to CoreDNS on the host', lines.some((l) => /^Forwards lab\.internal to dockerhost \(CoreDNS\)/.test(l)), lines.join(' | '));

  // Outside forwarders: a name is refused, addresses are kept.
  await fold().getByTestId('dns-outside-edit').click();
  await A.getByTestId('dns-forwarders').fill('one.one.one.one');
  await A.getByTestId('dns-submit').click();
  await refusal().waitFor({ timeout: 10000 });
  check('D12. a forwarder that is a name is refused in the Rust guard\'s words', /A forwarder must be an IPv4 or IPv6 address/.test(await refusal().innerText()), await refusal().innerText());
  await A.getByTestId('dns-forwarders').fill('1.1.1.1, 9.9.9.9');
  await A.getByTestId('dns-submit').click();
  await fold().getByTestId('dns-outside').waitFor({ timeout: 10000 });
  check('D13. outside forwarders are listed as outside the design', /^Forwards to 1\.1\.1\.1, 9\.9\.9\.9 · outside the design/.test(flat(await fold().getByTestId('dns-outside').innerText())), flat(await fold().getByTestId('dns-outside').innerText()));

  // A zone.
  await fold().getByTestId('dns-zone').click();
  await A.getByTestId('dns-zone-name').fill('Home.Arpa');
  await A.getByTestId('dns-submit').click();
  await fold().getByTestId('dns-zone-row').waitFor({ timeout: 10000 });
  check('D14. the zone it serves is listed (capitals folded)', /^Serves home\.arpa/.test(flat(await fold().getByTestId('dns-zone-row').innerText())), flat(await fold().getByTestId('dns-zone-row').innerText()));

  await fold().scrollIntoViewIfNeeded();
  await shot('MOD12-01-dns-section-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('MOD12-02-dns-section-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  // --- the target says who forwards to it --------------------------------------------------------------------------------
  await openDevice('dockerhost');
  await fold().waitFor({ timeout: 10000 });
  check('D15. CoreDNS says "dockerhost answers forwards from painite for lab.internal"', /dockerhost answers forwards from painite for lab\.internal/.test(await fold().innerText()), await fold().innerText());
  await A.getByRole('button', { name: 'Show on canvas' }).click();
  await settle(A, 1200);
  await openContainers();
  check('D16. Pi-hole says "pihole answers forwards from painite" under its container', /pihole answers forwards from painite\s*$/m.test(await pihole().innerText()), await pihole().innerText());
  await pihole().scrollIntoViewIfNeeded();
  await shot('MOD12-04-container-dns-light');

  // --- the server holds it ------------------------------------------------------------------------------------------------------
  await settle(A, 3000);
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.getByTestId('shell-pill').waitFor({ timeout: 30000 });
  await openDevice('painite');
  await fold().waitFor({ timeout: 30000 });
  const held = await linesOf(fold());
  check('D17. after a reload the server still holds the forwards, the forwarders and the zone', held.length === 4 && held.some((l) => /pihole on dockerhost/.test(l)) && held.some((l) => /1\.1\.1\.1, 9\.9\.9\.9/.test(l)) && held.some((l) => /home\.arpa/.test(l)), held.join(' | '));

  // Remove a forward and stop serving: one change each.
  await fold().getByRole('button', { name: /Stop forwarding lab\.internal/ }).click();
  await A.waitForFunction(() => document.querySelectorAll('[data-testid=dns-forward-row]').length === 1, null, { timeout: 10000 });
  await fold().getByRole('button', { name: 'Stop serving home.arpa' }).click();
  await A.waitForFunction(() => document.querySelectorAll('[data-testid=dns-zone-row]').length === 0, null, { timeout: 10000 });
  check('D18. removing a forward and stopping a zone each took only that line', (await linesOf(fold())).length === 2);

  // --- 390 px ---------------------------------------------------------------------------------------------------------------------
  await A.setViewportSize(PHONE);
  await settle(A, 1000);
  await fold().waitFor({ timeout: 10000 });
  await fold().getByTestId('dns-forward').first().click();
  await fold().scrollIntoViewIfNeeded();
  await settle(A, 500);
  await shot('MOD12-05-panel-390');
  const overflow = await A.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  const panelOverflow = await A.evaluate(() => Math.max(0, ...[...document.querySelectorAll('.dns, .dns__form, [data-testid=dns-fold]')].map((e) => e.scrollWidth - e.clientWidth)));
  check('D19. at 390 px wide the page does not scroll sideways', overflow <= 0 && panelOverflow <= 1, `page ${overflow}px, panel ${panelOverflow}px`);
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
