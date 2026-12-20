// F5-4: a BIG-IP's `tmsh list` output pasted through the REAL built client against a REAL local server, with the
// network off for everything but that server: what the owner does on a work laptop with a local Fathom.
//
// The paste is the synthetic sample the ingest tests read (crates/fathom-ingest/tests/fixtures/bigip-synthetic.conf)
// with a command typed at the tmsh prompt on top that carries a password in clear. Every request the page makes to any
// host but the local server is blocked and recorded. The drive checks that:
//   - no such request was made (the page needs nothing off the machine to read, gate and store a paste);
//   - the card reads the paste as an F5 BIG-IP and says what it removed; Add stores the device;
//   - no request body the page sent the local server holds any credential from the paste (the gate ran in the page);
//   - after a reload, read back from the server, the device is there with its config, and the config drawer shows
//     no credential either.
// Screenshots of the card, light and dark, land in FATHOM_SHOTS (default /tmp/bigip-paste-shots/).
//
//   node scripts/drive-bigip-paste.mjs
//
// Needs what scripts/drive-paste-real.mjs needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and `fathom_app` roles,
// a built client (`bash scripts/build-wasm.sh && cd client && npm run build`), the server binary
// (`cargo build -p fathom-server --locked`) and Playwright's Chromium. Its database is FATHOM_DRIVE_DB (default
// fathom_bigip_paste).
import { mkdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails } from './drive-lib/kit.mjs';
import { STEWARD_ADDRESS, realStack } from './drive-lib/realServer.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const SHOTS = (process.env.FATHOM_SHOTS ?? '/tmp/bigip-paste-shots') + '/';
mkdirSync(SHOTS, { recursive: true });
const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');

const stack = realStack({ port: await freePort(), database: process.env.FATHOM_DRIVE_DB ?? 'fathom_bigip_paste', name: 'bigip-paste' });
const settle = (page, ms = 600) => page.waitForTimeout(ms);

const PASTE = 'root@(bigip1)(cfg-sync Standalone)(Active)(/Common)(tmos)# modify auth user ops1 password Ops1Clear\n'
  + readFileSync(resolve(ROOT, 'crates/fathom-ingest/tests/fixtures/bigip-synthetic.conf'), 'utf8');
const HOST = 'bigip-r4600-a.example.net';
// The clear password typed at the prompt, the encrypted forms tmsh prints, an SNMP community, a trap community, the
// password in a key's source-path URL, and the base64 every made-up `$M$` value in the sample shares.
const SECRETS = ['Ops1Clear', '$M$', '$6$', 'Lab-RO-2026', 'Trap-C0mm', 'K3yFtpPw', 'U3ludGg'];

async function main() {
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2 });
    const pubkey = await stack.makeBrowserKey(ctx, STEWARD_ADDRESS);
    stack.seedSteward(pubkey);
    await stack.startServer();
    // The network is off: the local server answers, nothing else does.
    const local = new URL(stack.URL_).host;
    const blocked = [];
    await ctx.route((url) => url.host !== local, (route) => {
      blocked.push(route.request().url());
      return route.abort('internetdisconnected');
    });
    const sent = [];
    ctx.on('request', (r) => {
      const body = r.postDataBuffer();
      if (body) sent.push({ url: r.url(), body });
    });
    await runProof(ctx, sent);
    check('B1. the page asked for nothing off this machine', blocked.length === 0, blocked.join(' | '));
  } finally {
    await browser.close();
  }
}

async function runProof(ctx, sent) {
  const A = await ctx.newPage();
  const errors = [];
  A.on('pageerror', (e) => errors.push(String(e)));
  const shot = async (name) => {
    await A.mouse.move(2, 2);
    await settle(A, 300);
    await A.screenshot({ path: `${SHOTS}${name}.png` });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  const paste = (text) =>
    A.evaluate((t) => {
      const data = new DataTransfer();
      data.setData('text/plain', t);
      document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
    }, text);
  const goCanvas = async () => {
    await A.locator('.shell-bar__tab', { hasText: 'Canvas' }).click();
    await A.locator('.react-flow').first().waitFor({ timeout: 20000 });
  };
  const hostnames = async () => {
    await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
    await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });
    await A.locator('.inventory-place button', { hasText: /^Devices/ }).first().click();
    await settle(A, 500);
    return (await A.locator('.inv-table__row').allInnerTexts()).map((t) => t.replace(/\s+/g, ' ').trim());
  };
  const leaks = (text) => SECRETS.filter((s) => text.includes(s));

  await stack.signIn(A);
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.getByTestId('shell-pill').waitFor({ timeout: 20000 });
  await goCanvas();

  await paste(PASTE);
  const card = A.getByTestId('paste-card');
  await card.getByTestId('paste-destroyed').waitFor({ timeout: 30000 });
  const said = (await card.innerText()).replace(/\s+/g, ' ');
  console.log('    the card says: ' + said);
  check('B2. the card offers the paste as a new device named for its hostname', said.includes(HOST) && /new device/.test(said), said);
  check('B3. the card says what it removed', (await card.getByTestId('paste-destroyed').innerText()).trim() !== '');
  check('B4. no credential is on the card', leaks(said).length === 0, leaks(said).join(', '));
  await shot('bigip-paste-card-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('bigip-paste-card-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  await card.getByRole('button', { name: 'Add', exact: true }).click();
  await settle(A, 2000);
  const note = (await A.getByTestId('live-note').allInnerTexts()).join(' | ');
  check('B5. Add stores it: the card closes and nothing is refused', (await A.getByTestId('paste-card').count()) === 0 && note === '', note);

  await settle(A, 2000);
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.getByTestId('shell-pill').waitFor({ timeout: 30000 });
  const rows = await hostnames();
  check('B6. after a reload, read back from the server, the BIG-IP is in the Devices list', rows.some((r) => r.includes(HOST)), rows.join(' | '));

  // #518: a port for each `net interface 1.1 { }`, none for a self IP or a trunk, on the device page's Ports tab.
  await A.locator('.inv-table__row', { hasText: HOST }).first().locator('[role=gridcell]').nth(1).click();
  await A.waitForSelector('.inv-page--panel', { timeout: 10000 });
  await A.locator('.inv-page [role="tab"]', { hasText: 'Ports' }).click();
  await settle(A, 600);
  const ports = (await A.locator('.inv-page').innerText()).replace(/\s+/g, ' ');
  console.log('    the Ports tab says: ' + ports.slice(0, 400));
  const jacks = ['1.1', '1.2', '1.3'].filter((n) => new RegExp(`(^|\\s)${n.replace('.', '\\.')}(\\s|$)`).test(ports));
  check('B6a. the Ports tab lists a port for each BIG-IP interface 1.1, 1.2 and 1.3', jacks.length === 3, jacks.join(' '));
  check('B6b. a BIG-IP port claims no connector: `1.1` says nothing about the optic in it', !/rj45/i.test(ports) && ports.includes('connector not known'));
  await shot('bigip-ports-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('bigip-ports-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  // Its config, as the server holds it, in the device's Config drawer.
  await goCanvas();
  await settle(A, 1000);
  const node = A.locator('.react-flow__node', { hasText: HOST }).first();
  let lines = [];
  if ((await node.count()) > 0) {
    await node.dispatchEvent('dblclick');
    await settle(A, 600);
    if ((await A.getByRole('button', { name: 'Config', exact: true }).count()) === 0) {
      await A.getByTestId('dock-details').dispatchEvent('click');
      await settle(A, 400);
    }
    await A.getByRole('button', { name: 'Config', exact: true }).click({ timeout: 5000 }).catch(() => {});
    await A.waitForSelector('.config-drawer__line', { timeout: 10000 }).catch(() => {});
    lines = await A.locator('.config-drawer__line').allInnerTexts();
    await shot('bigip-config-drawer-light');
  }
  const stored = lines.join('\n');
  check('B7. the stored config is there and holds what was read', lines.length > 100 && stored.includes('ltm virtual'), `${lines.length} lines`);
  check('B8. the stored config holds no credential', leaks(stored).length === 0, leaks(stored).join(', '));

  const carried = sent.filter((r) => leaks(r.body.toString('latin1')).length > 0).map((r) => r.url);
  check('B9. no request the page sent carries a credential from the paste', carried.length === 0, carried.join(' | '));
  check('B10. the page did send the paste to its own server', sent.some((r) => r.body.toString('latin1').includes('ltm virtual') || r.body.length > 2000), `${sent.length} requests with a body`);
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
