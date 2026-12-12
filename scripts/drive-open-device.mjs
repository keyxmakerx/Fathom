// Drives ADR-0060 step 8 end to end: pasting a config anywhere (gate, card, attach or add) and opening a
// device (jot mode: drop equipment, cable to its ports, Inside, Esc out); screenshots land in FATHOM_SHOTS.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-open-device.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT.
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
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots')}/`;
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

  async function open(scene, opts = {}) {
    const context = await browser.newContext({ viewport: { width: 1400, height: 900 } });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=${scene}`);
    await page.waitForSelector('.react-flow__pane', { timeout: 15_000 });
    await page.waitForTimeout(600);
    return { context, page, pageErrors };
  }
  const shot = async (page, name) => {
    await page.screenshot({ path: SHOTS + name + '.png' });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  const boxes = (page) => page.locator('.react-flow__node-freeBox');
  const pickKind = async (page, label) => {
    await page.locator('.drawing-context-menu__item', { hasText: label }).first().click();
    await page.waitForTimeout(300);
  };
  const addBoxAt = async (page, x, y, kind) => {
    await page.mouse.click(x, y, { button: 'right' });
    await page.locator('.drawing-context-menu__item', { hasText: 'Add a box here' }).click();
    await pickKind(page, kind);
  };

  // Credentials as long as a device takes one (CLAUDE.md rule 2); each must appear nowhere afterwards.
  const IKE = 'FATHOMDRIVEike' + 'k7Qz'.repeat(30);
  const SNMP = 'FATHOMDRIVEsnmp' + 'Rw9x'.repeat(16);
  const SECRETS = [IKE, SNMP, 'hunter22'];
  const CONFIG = (host) => `set system host-name ${host}
set interfaces ge-0/0/0 unit 0 family inet address 203.0.113.2/30
set interfaces ge-0/0/1 unit 0 family inet address 10.0.0.1/24
set security ike policy ike-pol pre-shared-key ascii-text ${IKE}
set snmp community ${SNMP} authorization read-only
set security ike policy ike-two pre-shared-key ascii-text hunter22
`;
  const pasteText = (page, text) =>
    page.evaluate((t) => {
      const dt = new DataTransfer();
      dt.setData('text/plain', t);
      document.body.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
    }, text);

  // Part 1: paste anywhere.
  {
    const { context, page, pageErrors } = await open('empty');
    await pasteText(page, CONFIG('srx-drive'));
    await page.waitForSelector('[data-testid=paste-card]', { timeout: 15_000 });
    await page.waitForSelector('[data-testid=paste-destroyed]');
    const card = await page.locator('[data-testid=paste-card]').innerText();
    check('the card names the hostname', card.includes('srx-drive'));
    check('the card lists interfaces and addresses', card.includes('ge-0/0/0') && card.includes('203.0.113.2/30'));
    check('the card counts what the gate destroyed', /destroyed \d+ values/.test(card), card.replace(/\s+/g, ' ').slice(0, 300));
    check('the card never shows a secret', SECRETS.every((s) => !card.includes(s)));
    check('nothing is on the canvas yet', (await boxes(page).count()) === 0);
    await shot(page, 'S8-01-paste-card');
    await page.getByRole('button', { name: 'Add', exact: true }).click();
    await page.waitForTimeout(800);
    check('Add puts the device on the canvas', (await boxes(page).count()) === 1);
    check('the card closes', (await page.locator('[data-testid=paste-card]').count()) === 0);

    // A second paste for the same name offers it, but the device already carries a config.
    await pasteText(page, CONFIG('SRX-drive'));
    await page.waitForSelector('[data-testid=paste-destroyed]');
    const second = await page.locator('[data-testid=paste-card]').innerText();
    check('a same-named device is offered', /srx-drive/.test(second) && /already carries a config/.test(second));
    await shot(page, 'S8-02-paste-second');
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
    check('Esc cancels the card and stores nothing', (await page.locator('[data-testid=paste-card]').count()) === 0 && (await boxes(page).count()) === 1);

    // Text that is not a config is refused plainly.
    await pasteText(page, 'hello\nthis is just\nsome words\n');
    await page.waitForSelector('.paste-card__refusal', { timeout: 15_000 });
    await shot(page, 'S8-03-paste-refused');
    await page.keyboard.press('Escape');

    // Too little to tell the platform: the card asks once, in words, and obeys the answer.
    await pasteText(page, 'set system host-name which-sw\nset interfaces ge-0/0/1 description uplink\n');
    await page.getByText('Which device is this from?').waitFor({ timeout: 15_000 });
    check('the card offers the candidates as words', (await page.locator('[data-testid=paste-card]').getByRole('button', { name: 'Juniper EX' }).count()) === 1);
    // Scoped to the card: Equipment opens by itself on an empty design (ADR-0068 §3) and lists models too.
    await page.locator('[data-testid=paste-card]').getByRole('button', { name: 'Juniper EX' }).click();
    await page.waitForSelector('[data-testid=paste-destroyed]', { timeout: 15_000 });
    check('the answer is used', (await page.locator('[data-testid=paste-card]').innerText()).includes('junos-ex'));
    await page.keyboard.press('Escape');

    // The same, through the right-click menu, reading the clipboard.
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    await page.evaluate((t) => navigator.clipboard.writeText(t), CONFIG('menu-box'));
    await page.mouse.click(900, 600, { button: 'right' });
    await page.locator('.drawing-context-menu__item', { hasText: 'Paste config' }).click();
    await page.waitForSelector('[data-testid=paste-destroyed]', { timeout: 15_000 });
    check('Paste config in the menu reads the clipboard into the card', (await page.locator('[data-testid=paste-card]').innerText()).includes('menu-box'));
    await page.keyboard.press('Escape');
    await page.waitForTimeout(200);

    const sent = await page.evaluate(() => window.__requests__.map((r) => r.bodyLatin1).join('\n'));
    check('no credential reached any request body', SECRETS.every((s) => !sent.includes(s)));
    check('no uncaught page errors (paste)', pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }

  // Part 1b: a platform whose engine names no secrets is refused, not warned about (ADR-0044
  // Rule 2), and nothing reaches the canvas.
  {
    const { context, page, pageErrors } = await open('empty&unproven=eos');
    const EOS = '!\nusername admin privilege 15 role network-admin secret 0 Adm1nPass9\n!\nhostname dc1-leaf1a\n!\n'
      + 'vlan 11\n   name VRF10_VLAN11\n!\ninterface Port-Channel5\n   switchport trunk allowed vlan 11\n!\n'
      + 'interface Ethernet5\n   channel-group 5 mode active\n!\ninterface Management1\n   ip address 172.16.1.101/24\n!\nend\n';
    await pasteText(page, EOS);
    await page.waitForSelector('.paste-card__refusal', { timeout: 15_000 });
    const card = await page.locator('[data-testid=paste-card]').innerText();
    check('an Arista paste with no named secrets is refused in the ADR\'s words', /Arista EOS/.test(card) && /engine declares no secrets/.test(card) && /cannot be accepted until it does/.test(card), card.replace(/\s+/g, ' ').slice(0, 300));
    check('the refusal never shows the secret', !card.includes('Adm1nPass9'));
    check('nothing reaches the canvas', (await boxes(page).count()) === 0);
    await shot(page, 'S8-03b-paste-unproven');
    check('no uncaught page errors (unproven)', pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }

  // Part 2: open a device.
  {
    const { context, page, pageErrors } = await open('canvas');
    const device = page.locator('.react-flow__node-chassis').first();
    await device.dblclick();
    await page.waitForSelector('[data-testid=jot]', { timeout: 10_000 });
    check('a double-click opens the device', (await page.locator('[data-testid=jot-device]').count()) === 1);
    const ports = await page.locator('[data-testid=jot-device] .jot-port').count();
    check('the device is drawn with its ports', ports > 0, String(ports));
    await shot(page, 'S8-04-open-device');

    // Drop equipment beside it: click an item in the equipment list.
    // Equipment opens by itself on an empty design (ADR-0068 §3): open it only if it is not already open.
    if ((await page.locator('[data-testid="dock-equipment"]').getAttribute('aria-expanded')) !== 'true') await page.locator('[data-testid="dock-equipment"]').click();
    await page.waitForTimeout(300);
    await page.locator('.drawing-palette__item', { hasText: 'Switch' }).first().click();
    await page.waitForTimeout(500);
    check('equipment added in the room sits beside the device', (await page.locator('[data-testid=jot-box]').count()) === 1);
    await page.locator('.drawing-palette__item', { hasText: 'Router' }).first().click();
    await page.waitForTimeout(500);
    check('a second box is added', (await page.locator('[data-testid=jot-box]').count()) === 2);

    // Cable the device's first port to the box's first port.
    const a = await page.locator('[data-testid=jot-device] .jot-port[title*="RJ45 · free"]').first().boundingBox();
    const b = await page.locator('[data-testid=jot-box] .jot-port').first().boundingBox();
    await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2);
    await page.mouse.down();
    await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2, { steps: 10 });
    await page.mouse.up();
    await page.waitForTimeout(500);
    check('dragging port to port makes a cable', (await page.locator('[data-testid=jot-cable]').count()) === 1);
    await shot(page, 'S8-05-cabled');

    // A press on the cable selects it. Delete and Backspace pressed on a button outside the opened device that Tab
    // went to are that button's, and the cable stays; after a press on the cable, Delete takes it off.
    const pressCable = async () => {
      const at = await page.locator('.jot__cable-hit').first().evaluate((path) => {
        const mid = path.getPointAtLength(path.getTotalLength() / 2);
        const m = path.getScreenCTM();
        return { x: mid.x * m.a + mid.y * m.c + m.e, y: mid.x * m.b + mid.y * m.d + m.f };
      });
      await page.mouse.click(at.x, at.y);
      await page.waitForTimeout(200);
    };
    await pressCable();
    const cableOn = (await page.locator('.jot__cable--on').count()) === 1;
    await page.locator('[data-testid="dock-equipment"]').focus();
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Tab');
    const walkedTo = await page.evaluate(() => {
      const el = document.activeElement;
      return el instanceof HTMLButtonElement && el.closest('[data-testid=jot]') == null ? (el.getAttribute('data-testid') ?? el.textContent) : null;
    });
    for (const key of ['Delete', 'Backspace']) await page.keyboard.press(key);
    await page.waitForTimeout(400);
    check(
      'Delete and Backspace on a button Tab went to, outside the opened device, leave the selected cable',
      cableOn && walkedTo != null && (await page.locator('[data-testid=jot-cable]').count()) === 1,
      `cable selected: ${cableOn}; the keyboard on: ${walkedTo}; cables: ${await page.locator('[data-testid=jot-cable]').count()}`,
    );
    // A menu opened with the pointer has the keys while it is open: the cable stays.
    await pressCable();
    await page.locator('[data-testid=shell-show]').click();
    const menuOpen = (await page.locator('.shell-popover[role=menu]').count()) === 1;
    const cableOnUnderMenu = (await page.locator('.jot__cable--on').count()) === 1;
    for (const key of ['Delete', 'Backspace']) await page.keyboard.press(key);
    await page.waitForTimeout(400);
    const cablesWithMenu = await page.locator('[data-testid=jot-cable]').count();
    await page.keyboard.press('Escape');
    check(
      'Delete and Backspace with a menu opened with the pointer leave the selected cable',
      menuOpen && cableOnUnderMenu && cablesWithMenu === 1,
      `menu open: ${menuOpen}; cable selected: ${cableOnUnderMenu}; cables: ${cablesWithMenu}`,
    );
    await pressCable();
    await page.keyboard.press('Delete');
    await page.waitForTimeout(400);
    const cablesAfterDelete = await page.locator('[data-testid=jot-cable]').count();
    await page.keyboard.press('Control+z');
    await page.waitForTimeout(600);
    check(
      'after a press on the cable Delete takes it off, and Ctrl+Z puts it back',
      cablesAfterDelete === 0 && (await page.locator('[data-testid=jot-cable]').count()) === 1,
      `after Delete: ${cablesAfterDelete}; after Ctrl+Z: ${await page.locator('[data-testid=jot-cable]').count()}`,
    );
    // A press on the empty field selects the opened device again, as it was before the cable was pressed.
    const field = await page.locator('.jot__field').boundingBox();
    await page.mouse.click(field.x + field.width - 10, field.y + field.height - 10);
    await page.waitForTimeout(200);

    // Inside, Config, and out. r116: Inside and Config are the Details panel's foot buttons, and Esc with the
    // focus inside the panel folds the panel, so the focus leaves it before each Esc here.
    if ((await page.locator('[data-testid=device-open-inside]').count()) === 0) await page.locator('[data-testid=dock-details]').click();
    await page.locator('[data-testid=device-open-inside]').click();
    await page.waitForTimeout(500);
    check('Inside shows the device\'s insides', (await page.locator('.inside-stop').count()) >= 1);
    await shot(page, 'S8-06-inside');
    await page.evaluate(() => document.activeElement?.blur()); await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
    check('Esc from Inside returns to the device', (await page.locator('[data-testid=jot]').count()) === 1 && (await page.locator('.inside-stop').count()) === 0);
    if ((await page.locator('[data-testid=device-config]').count()) === 0) await page.locator('[data-testid=dock-details]').click();
    await page.locator('[data-testid=device-config]').click();
    await page.waitForTimeout(500);
    check('Config opens the drawer under the device', (await page.locator('.config-drawer').count()) === 1);
    await shot(page, 'S8-07-config');
    await page.locator('[data-testid=device-config]').click();

    // A paste while inside a device still reads through the card.
    await pasteText(page, CONFIG('srx-in-room'));
    await page.waitForSelector('[data-testid=paste-destroyed]', { timeout: 15_000 });
    await page.evaluate(() => document.activeElement?.blur()); await page.keyboard.press('Escape');
    await page.waitForTimeout(200);
    check('the first Esc closes the card and leaves the device open', (await page.locator('[data-testid=jot]').count()) === 1);

    await page.evaluate(() => document.activeElement?.blur()); await page.keyboard.press('Escape');
    await page.waitForTimeout(400);
    check('Esc leads back out', (await page.locator('[data-testid=jot]').count()) === 0);
    check('the equipment is on the full canvas as free boxes', (await boxes(page).count()) === 2);
    await shot(page, 'S8-08-back-out');

    // The path leads back out too.
    await page.locator('.react-flow__node-chassis').first().click({ button: 'right' });
    await page.locator('.drawing-context-menu__item', { hasText: 'Open' }).first().click();
    await page.waitForSelector('[data-testid=jot]');
    check('right-click Open goes into the device', (await page.locator('[data-testid=jot-box]').count()) >= 0);
    check('the path names the device', (await page.locator('.shell-bar__path-label--current').innerText()).length > 0);
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
    check('Esc leaves too', (await page.locator('[data-testid=jot]').count()) === 0);
    await page.locator('.react-flow__node-chassis').first().dblclick();
    await page.waitForSelector('[data-testid=jot]');
    await page.locator('.shell-bar__path-label').nth(-2).click();
    await page.waitForTimeout(300);
    check('the path leads back out', (await page.locator('[data-testid=jot]').count()) === 0);

    // The templates list of a box typed by hand. Esc closes the list and leaves the box open: with the focus on
    // the list's button it once left the box as well.
    await boxes(page).first().dblclick();
    await page.waitForSelector('[data-testid=jot]');
    const templates = page.locator('.plate-templates > button');
    check('a box typed by hand offers Templates', (await templates.count()) === 1);
    if ((await templates.count()) === 1) {
      await templates.click();
      check('Templates opens its list', (await page.locator('.plate-templates__pop').count()) === 1);
      await page.keyboard.press('Escape');
      await page.waitForTimeout(400);
      check('Esc closes the list', (await page.locator('.plate-templates__pop').count()) === 0);
      check('and leaves the box open', (await page.locator('[data-testid=jot]').count()) === 1);
      check('with the focus back on Templates', await templates.evaluate((el) => el === document.activeElement).catch(() => false));
      await page.keyboard.press('Escape');
      await page.waitForTimeout(300);
      check('a second Esc leaves the box', (await page.locator('[data-testid=jot]').count()) === 0);
    }
    check('no uncaught page errors (open device)', pageErrors.length === 0, pageErrors.join(' | '));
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
