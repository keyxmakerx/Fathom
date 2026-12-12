// Drives MOD-10 (Wi-Fi networks) through the REAL built client against the REAL server (the stack is
// drive-lib/realServer.mjs): a steward makes a design with two access points, adds a network on the first (the add
// form, the Rust guards' words for a name that is too long), ticks it on the second, adds a second network, then opens
// Steward > IP plan > Wi-Fi, where the estate index lists both networks grouped by VLAN. Light, dark and 390 px.
// PNGs (deviceScaleFactor 2) land in FATHOM_SHOTS, default /tmp/mod10-shots/.
//
//   node scripts/drive-wifi.mjs
//
// Needs: PostgreSQL on 127.0.0.1 with the `fathom_test` and `fathom_app` roles and a database of its own named by
// FATHOM_DRIVE_DB (default fathom_mod10; its schema is dropped), a built client (`cd client && npm run build`), the server
// binary (`cargo build -p fathom-server --locked`) and Playwright's Chromium. The server is killed BY PORT.
import { mkdirSync } from 'node:fs';
import { check, fails } from './drive-lib/kit.mjs';
import { STEWARD_ADDRESS, realStack } from './drive-lib/realServer.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const SHOTS = (process.env.FATHOM_SHOTS ?? '/tmp/mod10-shots') + '/';
mkdirSync(SHOTS, { recursive: true });

const stack = realStack({ port: 18211, database: process.env.FATHOM_DRIVE_DB ?? 'fathom_mod10', name: 'wifi' });
const VIEWPORT = { width: 1440, height: 900 };
const PHONE = { width: 390, height: 844 };
const settle = (page, ms = 600) => page.waitForTimeout(ms);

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
  const shot = async (name, page = A) => {
    await page.mouse.move(2, 2);
    await settle(page, 400);
    await page.screenshot({ path: `${SHOTS}${name}.png` });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  const inv = (re) => A.locator('.inventory-place button', { hasText: re }).first();
  const section = () => A.getByTestId('wifi-section');
  const fold = () => A.getByTestId('wifi-fold');

  await stack.signIn(A);
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.getByTestId('shell-pill').waitFor({ timeout: 20000 });
  await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
  await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });

  // Two access points, each a device with the role access_point.
  const makeAp = async (name) => {
    await inv(/^Devices/).click();
    await A.getByRole('button', { name: '+ Device' }).click();
    await A.keyboard.type(name);
    await A.keyboard.press('Enter');
    const role = A.locator('.drawing-editor__field', { has: A.locator('.drawing-editor__field-label', { hasText: /^Role$/ }) });
    await role.waitFor({ timeout: 10000 });
    await role.locator('.drawing-editor__field-value, span').first().click();
    await role.locator('.drawing-editor__field-value, span').first().click().catch(() => {});
    await role.locator('select').selectOption('access_point');
    await settle(A, 500);
  };
  await makeAp('ap-hall');
  await makeAp('ap-loft');
  await inv(/^Devices/).click();
  await A.locator('.inv-table__row').nth(1).waitFor({ timeout: 10000 });
  const open = async (name) => {
    await inv(/^Devices/).click();
    await A.locator('.inv-table__row', { hasText: name }).first().getByText(name, { exact: true }).click();
    await fold().waitFor({ timeout: 10000 });
  };

  // --- ap-hall: the section is open for an access point, empty, and says where the passphrase goes -------------
  await open('ap-hall');
  check('W1. an access point opens its Wi-Fi section by itself', (await fold().getAttribute('open')) !== null);
  check('W2. it says there is none yet, and offers to add one', /broadcasts no network yet/.test(await section().innerText()) && (await A.getByTestId('wifi-add').count()) === 1);
  check('W3. it says the passphrase is never stored, and where it goes', /The passphrase is never stored here\. Keep it in the vault\./.test(await section().innerText()));

  // A name over 32 octets is refused by the Rust guard, in its own words, and nothing is added.
  await A.getByTestId('wifi-add').click();
  await A.getByTestId('wifi-ssid').fill('x'.repeat(40));
  await A.getByTestId('wifi-submit').click();
  await A.getByTestId('wifi-refusal').waitFor({ timeout: 10000 });
  check('W4. a 40-octet name is refused with the guard\'s words', /at most 32 octets/.test(await A.getByTestId('wifi-refusal').innerText()), await A.getByTestId('wifi-refusal').innerText());
  check('W5. nothing was added by the refusal', (await A.getByTestId('wifi-list').count()) === 0);

  await A.getByTestId('wifi-ssid').fill('HomeNet');
  await A.getByTestId('wifi-vlan').fill('30');
  await A.getByRole('checkbox', { name: '5 GHz' }).check();
  await A.getByRole('checkbox', { name: '6 GHz' }).check();
  await A.getByTestId('wifi-security').selectOption('wpa3_personal');
  await fold().scrollIntoViewIfNeeded();
  await shot('MOD10-02-add-form-light');
  await A.getByTestId('wifi-submit').click();
  await A.getByTestId('wifi-list').waitFor({ timeout: 10000 });
  const hall = await A.getByTestId('wifi-list').innerText();
  check('W6. HomeNet is listed on ap-hall with its VLAN, bands and security', /HomeNet/.test(hall) && /VLAN 30 · 5, 6 GHz · WPA3 personal/.test(hall), hall);
  check('W7. the section summarises it', /1 network/.test(await fold().innerText()));
  await fold().scrollIntoViewIfNeeded();
  await shot('MOD10-01-ap-section-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('MOD10-03-ap-section-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  // --- ap-loft: HomeNet is offered, unticked; ticking it links the second access point ---------------------------
  await open('ap-loft');
  const offered = await A.getByTestId('wifi-others').innerText();
  check('W8. the second access point is offered HomeNet to tick', /HomeNet/.test(offered) && (await A.getByTestId('wifi-others').locator('input:checked').count()) === 0, offered);
  await A.getByTestId('wifi-others').getByRole('checkbox').click();
  await A.getByTestId('wifi-list').waitFor({ timeout: 10000 });
  check('W9. ticking it makes ap-loft broadcast HomeNet too', /HomeNet/.test(await A.getByTestId('wifi-list').innerText()));
  // A second network, on this one only.
  await A.getByTestId('wifi-add').click();
  await A.getByTestId('wifi-ssid').fill('Guest');
  await A.getByTestId('wifi-vlan').fill('20');
  await A.getByRole('checkbox', { name: '2.4 GHz' }).check();
  await A.getByTestId('wifi-security').selectOption('wpa2_personal');
  await A.getByTestId('wifi-submit').click();
  await A.getByTestId('wifi-list').getByText('Guest').waitFor({ timeout: 10000 });
  // Edit: Guest becomes hidden; saving sends only what changed.
  await A.getByRole('button', { name: 'Edit Guest' }).click();
  await A.getByRole('checkbox', { name: /Hidden/ }).check();
  await A.getByTestId('wifi-submit').click();
  await A.getByTestId('wifi-list').getByText(/hidden/).waitFor({ timeout: 10000 });
  // Untick HomeNet here and tick it again: a link, not the network, comes and goes.
  await A.getByRole('checkbox', { name: 'HomeNet is broadcast from this device' }).click();
  await A.getByTestId('wifi-others').getByText('HomeNet').waitFor({ timeout: 10000 });
  await A.getByTestId('wifi-others').getByRole('checkbox').click();
  await A.getByTestId('wifi-list').getByText('HomeNet').waitFor({ timeout: 10000 });
  check('W10. unticking and ticking again leaves ap-loft broadcasting both', (await A.getByTestId('wifi-list').locator('li').count()) === 2);
  // One undo takes back the last change only (the tick).
  await settle(A, 2500);

  // --- the IP plan's Wi-Fi tab ---------------------------------------------------------------------------------------
  await A.locator('.shell-bar__brand').first().click();
  await A.locator('.home').first().waitFor({ timeout: 20000 });
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.locator('.org-rail__item', { hasText: 'IP plan' }).click();
  await A.getByTestId('ip-plan').waitFor({ timeout: 10000 });
  await A.getByTestId('ip-plan-tab-wifi').click();
  // The index is rebuilt a few seconds after a save, and the first ask queues what is behind: ask again until it is there.
  let tab = '';
  for (let i = 0; i < 20; i += 1) {
    await A.getByTestId('ip-plan-wifi').waitFor({ timeout: 10000 });
    tab = await A.getByTestId('ip-plan-wifi').innerText();
    if (/HomeNet/.test(tab) && /Guest/.test(tab)) break;
    await settle(A, 1500);
    await A.getByTestId('ip-plan-tab-vlans').click();
    await A.getByTestId('ip-plan-tab-wifi').click();
  }
  check('T1. the tab lists both networks', /HomeNet/.test(tab) && /Guest/.test(tab), tab);
  const groups = await A.getByTestId('wifi-tab-group').allInnerTexts();
  check('T2. grouped by VLAN, lowest first', groups.length === 2 && /^VLAN 20/.test(groups[0]) && /^VLAN 30/.test(groups[1]), groups.join(' | '));
  check('T3. a network says its bands, security and access points', /5, 6 GHz · WPA3 personal/.test(groups[1]) && /2 APs/.test(groups[1]) && /2\.4 GHz · WPA2 personal · hidden/.test(groups[0]) && /1 AP/.test(groups[0]), groups.join(' | '));
  check('T4. it says adding happens on an access point, and where the passphrase goes', /added on an access point’s panel/.test(tab) && /Keep it in the vault/.test(tab));
  check('T5. no Add button on the tab', (await A.getByTestId('ip-plan-wifi').getByRole('button', { name: /^add/i }).count()) === 0);
  await shot('MOD10-04-tab-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('MOD10-05-tab-dark');
  await A.emulateMedia({ colorScheme: 'light' });
  await A.setViewportSize(PHONE);
  await settle(A, 600);
  await A.getByTestId('ip-plan-wifi').scrollIntoViewIfNeeded();
  await A.getByTestId('ip-plan-tab-wifi').scrollIntoViewIfNeeded();
  await shot('MOD10-06-tab-390');
  const overflow = await A.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  check('T6. at 390 px wide the page does not scroll sideways', overflow <= 0, `overflow ${overflow}px`);
  await A.setViewportSize(VIEWPORT);

  // The design link opens the design at the access point.
  await A.getByTestId('wifi-tab-row').first().getByRole('button').click();
  await A.getByTestId('wifi-fold').waitFor({ timeout: 20000 });
  check('T7. the design link opens the design at an access point, whose panel has the Wi-Fi section', /ap-(hall|loft)/.test(await A.locator('body').innerText()));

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
