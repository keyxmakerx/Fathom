// Proves INV-4 (#377) against the real compiled client over the `spare-firmware` scene (the firmware scene with four
// spares): a spare's On hand row says its firmware and whether it is behind its model's chosen version; the model
// page lists its spares under its devices; the Firmware list's foot counts spares behind; typing the new version on
// a spare clears it; the Checks panel flags the same spares. Light, dark and phone. Firmware routes are stubbed as in
// drive-firmware.mjs. Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-spare-firmware.mjs.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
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

// ---------------------------------------------------------------------------------------------------------------
// The stubbed server. Image ids and hashes match `seedFirmwareScene` in drive-lib/seed.ts.
const ORG = 'org-drive';
const SCOPE = 'scope-drive';
const fwId = (n) => `01K8FW${String(n).padStart(20, '0')}`;
const SHA = {
  1: '9f2c4b7d1e8a3055c6d9e0f1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3a41e',
  2: '17be6a02c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c03d9',
  3: '44d1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3b2f0',
  4: 'e83a5f4e3d2c1b0a99887766554433221100ffeeddccbbaa99887766554f5c6b',
  5: '2b70c9d8e7f6a5b4c3d2e1f0091827364554637281900a1b2c3d4e5f6a7b91aa',
};
const FETCH_URL = 'https://fathom.example/fw/fetch/Zk3Jq9XvT2mP7sLw4NcR8tYb';

const INSTALL_NOTE = "ADR-0045 §4.4: Fathom stages and verifies and never installs. This line is here so you can copy it, not so that anything runs it.";
// The step lists, as firmware_commands.rs writes them (titles and commands verbatim; notes shortened).
function stepsFor(family, filename, src) {
  const mk = (list) => list.map(([step, command, note], i) => ({ order: i + 1, step, command, note, run_by: 'operator' }));
  if (family === 'junos') {
    const p = `/var/tmp/${filename}`;
    return mk([
      ['check space first', 'show system storage', '/var is the partition that fills.'],
      ['make room BEFORE the copy', 'request system storage cleanup', 'TRAP 1: cleanup can delete the image you just copied. Run it before the copy, never after.'],
      ['take the first snapshot', 'request system snapshot', 'Copies the running system to alternate media.'],
      ['have the device pull the image', `file copy ${src} ${p}`, 'The device uses its own transfer stack, so the SCP-versus-SFTP question does not arise.'],
      ['prove the whole file arrived', `file checksum sha-256 ${p}`, 'TRAP 2, and the reason this feature exists. The answer must equal the expected_sha256 in this response.'],
      ['prove Juniper made it', `request system software validate ${p}`, 'Checks the vendor signature against a Juniper root certificate.'],
      ['install -- yours to run, not Fathom\'s', `request system software add ${p}`, INSTALL_NOTE],
      ['and the second snapshot, after it comes back', 'request system snapshot', 'TRAP 5: skip this and the alternate boot media stays out of step with the primary.'],
    ]);
  }
  if (family === 'ios-xe') {
    return mk([
      ['check space first', 'dir bootflash:', "Cisco's Catalyst 9300 guide asks for 1 GB to 1.5 GB free for the image to expand."],
      ['make room BEFORE the copy', 'install remove inactive', 'Install mode (IOS XE 16.6.2 and later).'],
      ['have the device pull the image', `copy ${src} bootflash:${filename}`, "Cisco's HTTPS client page documents copy https://<url> <destination>."],
      ['prove the whole file arrived', `verify /sha512 bootflash:${filename}`, 'IOS XE\'s verify takes /md5 or /sha512. This output is NOT comparable with expected_sha256: compare it with the SHA-512 Cisco shows for this file.'],
      ['check Cisco signed it', `show software authenticity file bootflash:${filename}`, 'Shows the signer and image type from the file\'s signature.'],
      ['install -- yours to run, not Fathom\'s', `install add file bootflash:${filename} activate commit`, INSTALL_NOTE],
      ['check after it comes back', 'show version', 'Confirm the version is the release you meant.'],
    ]);
  }
  if (family === 'nx-os') {
    return mk([
      ['check space first', 'dir bootflash:', 'Read 2026-10-10.'],
      ['have the device pull the image', `copy ${src} bootflash:${filename} vrf management`, ''],
      ['prove the whole file arrived', `show file bootflash:${filename} sha256sum`, ''],
      ['install -- yours to run, not Fathom\'s', `install all nxos bootflash:${filename}`, INSTALL_NOTE],
    ]);
  }
  return mk([
    ['check space first', 'dir flash:', ''],
    ['have the device pull the image', `copy ${src} flash:/${filename}`, ''],
    ['prove the whole file arrived', `bash sha256sum /mnt/flash/${filename}`, ''],
    ['point the switch at it -- yours to run, not Fathom\'s', `boot system flash:/${filename}`, INSTALL_NOTE],
    ['reload -- yours to run, not Fathom\'s', 'reload', INSTALL_NOTE],
  ]);
}
const NOT_ESTABLISHED = {
  junos: ['whether Junos verifies TLS certificates on an https:// source', 'whether Juniper publishes SHA-256 or a detached signature beside images today'],
  'ios-xe': ['an on-device SHA-256 command on IOS XE (verify offers /md5 and /sha512)', 'whether the HTTPS copy validates the server certificate chain', 'a rollback command, from the pages read'],
  'nx-os': ['that copy accepts an https:// source on every NX-OS release', 'a rollback command, from the pages read'],
  eos: ["that copy accepts an https:// source (Arista's page lists http, ftp, scp, usb)", 'a rollback command, from the pages read'],
};
function commandsFor(platform, filename, sha, url) {
  const family = platform === null || platform.startsWith('junos') ? 'junos' : platform;
  const ios = family === 'ios-xe';
  return {
    expected_sha256: sha,
    platform,
    family,
    device_path: family === 'junos' ? `/var/tmp/${filename}` : ios ? `bootflash:${filename}` : family === 'eos' ? `flash:/${filename}` : `bootflash:${filename}`,
    steps: stepsFor(family, filename, url ?? '<the fetch URL, from POST .../fetch-urls: Fathom keeps only its hash and cannot show you one it already issued>'),
    device_hash: ios ? { algorithm: 'sha512', compares_with: 'vendor_published_sha512' } : { algorithm: 'sha256', compares_with: 'expected_sha256' },
    sourced: family === 'junos' ? 'summary' : 'vendor_docs',
    sourced_note: family === 'junos'
      ? 'juniper.net was unreachable when these were researched (2026-09-14), so these are search summaries describing Juniper\'s documentation rather than verbatim reads of it.'
      : 'Read on 2026-10-10: the vendor\'s own upgrade guide for the platform.',
    could_not_establish: NOT_ESTABLISHED[family] ?? [],
    fathom_runs_none_of_these: true,
  };
}
const NOW = Math.floor(Date.now() / 1000);
function image(n, filename, bytes, platform, version, models) {
  return {
    image_id: fwId(n), filename, byte_length: bytes, state: 'staged', failed_reason: null,
    created_at_unix: NOW - 86400 * (7 - n), staged_at_unix: NOW - 86400 * (7 - n) + 600, sha256: SHA[n],
    platform, version, models, commands: commandsFor(platform, filename, SHA[n], null),
  };
}
const freshImages = () => [
  image(1, 'junos-arm-32-23.4R2.tgz', 418_000_000, 'junos-ex', '23.4R2', ['EX2300-24P', 'EX2300-48P']),
  image(2, 'junos-arm-32-21.4R3-S5.tgz', 392_000_000, 'junos-ex', '21.4R3-S5', ['EX2300-24P']),
  image(3, 'cat9k_iosxe.17.09.04.SPA.bin', 1_187_000_000, 'ios-xe', '17.9.4', ['C9300-48P']),
  image(4, 'nxos64-cs.10.4.3.F.bin', 1_920_000_000, 'nx-os', '10.4.3', ['N9K-C93180YC-FX']),
  image(5, 'EOS64-4.30.2F.swi', 905_000_000, 'eos', '4.30.2F', ['DCS-7050SX3-48YC8']),
];

/** Installs the stub on a page. `mode`: 'on' serves the list; 'off' answers the bare 404 a server without firmware gives. */
async function stub(page, { mode = 'on', steward = true } = {}) {
  const state = { images: freshImages(), declared: [], uploads: 0, links: 0, modelsPuts: [] };
  const reply = (route, status, obj) => route.fulfill({ status, contentType: 'application/json', body: obj === undefined ? '' : JSON.stringify(obj) });
  await page.route(/\/(organisations\/[^/]+\/scopes\/[^/]+\/firmware|organisations\/[^/]+\/firmware\/.*|firmware-upload\/.*)$/, async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    const method = req.method();
    if (mode === 'off') return reply(route, 404);
    if (path.endsWith(`/scopes/${SCOPE}/firmware`)) {
      if (method === 'GET') return reply(route, 200, state.images);
      if (method === 'POST') {
        if (!steward) return route.fulfill({ status: 403, body: 'only a steward can do this\n' });
        const id = fwId(40 + state.declared.length);
        state.declared.push({ id, body: req.postDataBuffer()?.toString('latin1') ?? '' });
        return reply(route, 200, { image_id: id, upload_path: `/firmware-upload/${id}`, upload_token: 'tok-single-use', upload_token_header: 'fathom-firmware-upload-token', upload_token_expires_at_unix: NOW + 900 });
      }
    }
    if (path.startsWith('/firmware-upload/') && method === 'POST') {
      const id = path.split('/').pop();
      state.uploads += 1;
      const n = 40 + state.uploads - 1;
      SHA[n] = SHA[n] ?? 'a'.repeat(63) + 'b';
      const img = image(1, 'uploaded.tgz', 4096, 'junos-ex', '23.4R2-S1', ['EX2300-24P']);
      img.image_id = id; img.sha256 = SHA[n]; img.commands = commandsFor('junos-ex', 'uploaded.tgz', SHA[n], null);
      state.images.push(img);
      return reply(route, 200, img);
    }
    const models = /\/firmware\/([^/]+)\/models$/.exec(path);
    if (models && method === 'PUT') {
      const sent = JSON.parse(req.postDataBuffer()?.toString('utf8') ?? '{}');
      state.modelsPuts.push(sent);
      const hit = state.images.find((i) => i.image_id === models[1]);
      if (hit) hit.models = sent.models;
      return reply(route, 200, { image_id: models[1], models: sent.models, changed: true, changed_seq: 9 });
    }
    const fetchUrl = /\/firmware\/([^/]+)\/fetch-urls$/.exec(path);
    if (fetchUrl && method === 'POST') {
      if (!steward) return route.fulfill({ status: 403, body: 'only a steward can do this\n' });
      const hit = state.images.find((i) => i.image_id === fetchUrl[1]);
      if (!hit) return route.fulfill({ status: 404, body: 'no such image\n' });
      state.links += 1;
      return reply(route, 200, {
        image_id: hit.image_id, filename: hit.filename, sha256: hit.sha256, fetch_url: FETCH_URL,
        fetch_url_expires_at_unix: NOW + 900, commands: commandsFor(hit.platform, hit.filename, hit.sha256, FETCH_URL),
      });
    }
    return route.fulfill({ status: 404, body: 'not stubbed\n' });
  });
  return state;
}

// ---------------------------------------------------------------------------------------------------------------
// Step 0: the wasm artefact.
const WASM_ARTIFACT = CLIENT + '/public/engine/fathom_wasm.wasm';
if (!existsSync(WASM_ARTIFACT)) {
  console.log('==> building the wasm artefact (missing): bash scripts/build-wasm.sh');
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
check('the wasm artefact exists', existsSync(WASM_ARTIFACT), WASM_ARTIFACT);

// Step 1: copy the shared throwaway harness into `client/`. The catalogue gains the models this scene names that the
// shared fixture lacks (EX2300-24P as the 48P's front ports cut to 24, a Cisco C9300-48P shaped like a 48-port switch).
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
{
  const cat = JSON.parse(readFileSync(DRIVE_LIB + '/catalogue.json', 'utf8'));
  const clone = (from, vendor, model) => {
    const m = JSON.parse(JSON.stringify(cat.models[from]));
    m.model = model;
    m.vendor = vendor;
    cat.models[`${vendor}/${model}`] = m;
    cat.list.push({ model, rack_units: m.rack_units, vendor });
    return m;
  };
  const ex24 = clone('juniper/EX2300-48P', 'juniper', 'EX2300-24P');
  for (const f of ex24.faceplates) {
    f.ports = f.ports.filter((p) => !(String(p.kind).toUpperCase() === 'RJ45' && p.number >= 24 && p.role === 'access'));
    f.port_count = f.ports.length;
  }
  clone('ubiquiti/USW-48-PoE', 'cisco', 'C9300-48P');
  writeFileSync(PREVIEW_CATALOGUE, JSON.stringify(cat));
}
check('drive harness files written', [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE].every(existsSync));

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

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const shot = async (page, name, opts = {}) => {
    await page.screenshot({ path: SHOTS + name + '.png', ...opts });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  async function open({ w = 1400, h = 900, dark = false, read = false, mode = 'on', steward = true, scene = 'spare-firmware' } = {}) {
    const context = await browser.newContext({ viewport: { width: w, height: h }, colorScheme: dark ? 'dark' : 'light' });
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    const server = await stub(page, { mode, steward: steward && !read });
    await page.goto(`${BASE}/${HARNESS.page}?scene=${scene}${read ? '&capability=read' : ''}`);
    // A phone opens on Find, with no canvas pane on screen.
    await page.waitForSelector('.react-flow__pane, .inventory-place, .drawing', { state: 'attached', timeout: 15_000 });
    await page.waitForTimeout(1500);
    return { context, page, pageErrors, server };
  }
  const T = (page, id) => page.locator(`[data-testid=${id}]`);
  const settle = (page, ms = 600) => page.waitForTimeout(ms);
  const goKind = async (page, kind) => {
    if (!(await page.locator('.inventory-place').count())) await page.getByRole('tab', { name: 'Inventory', exact: true }).click();
    await settle(page, 500);
    const btn = page.getByRole('button', { name: new RegExp(`^${kind}\\b`) }).first();
    if (await btn.isVisible().catch(() => false)) await btn.click();
    else {
      // A phone has no kinds sidebar on screen: go by the address, as a link would.
      console.log(`    (no ${kind} button on screen at this width; going by the address)`);
      await page.evaluate((k) => { location.hash = `inventory?k=${k}`; }, kind.toLowerCase());
    }
    await settle(page, 700);
  };
  const openModelRow = (page, model) => page.locator('.inv-table__row', { hasText: model }).getByText(model, { exact: true }).first().click();
  const noOverflow = (page, sel) => page.evaluate((s) => {
    const e = document.querySelector(s);
    return e && e.scrollWidth > e.clientWidth + 1 ? `${e.scrollWidth}>${e.clientWidth}` : '';
  }, sel);
  const rowTexts = (page) => T(page, 'firmware-row').evaluateAll((els) => els.map((e) => e.innerText.replace(/\s+/g, ' ').trim()));
  const openChecks = async (page) => {
    if ((await T(page, 'checks-panel').count()) === 0) await T(page, 'dock-checks').click();
    await page.waitForSelector('[data-testid=checks-panel]', { timeout: 8_000 });
    await settle(page, 800);
    return (await T(page, 'checks-row').allInnerTexts()).map((t) => t.replace(/\s+/g, ' '));
  };


  const onHand = async (page) => {
    await goKind(page, 'Parts');
    const btn = page.getByRole('button', { name: 'On hand', exact: true });
    if (await btn.count()) await btn.click();
    await page.waitForSelector('.stock__chips', { timeout: 10_000 });
    await settle(page, 400);
  };
  const stockRow = (page, serial) => page.locator('.stock__row', { hasText: serial }).first();

  for (const scheme of ['light', 'dark']) {
    const dark = scheme === 'dark';
    const tag = dark ? '-dark' : '';
    const { context, page, pageErrors } = await open({ w: 1280, h: 900, dark });

    // 1. On hand: each spare says what it carries.
    await onHand(page);
    const behindRow = (await stockRow(page, 'HW0218AF0101').innerText()).replace(/\s+/g, ' ');
    check(`[${scheme}] a spare behind says so, with both versions`, /Firmware 21\.4R3-S5, behind 23\.4R2/.test(behindRow), behindRow);
    check(`[${scheme}] behind is in the caution colour`, (await stockRow(page, 'HW0218AF0101').locator('.stock__fw--behind').count()) === 1);
    check(`[${scheme}] a spare on the chosen version says up to date`, /Firmware 23\.4R2, up to date/.test(await stockRow(page, 'HW0218AF0102').innerText()));
    check(`[${scheme}] a spare with no version says not known`, /Firmware not known/.test(await stockRow(page, 'HW0218AF0103').innerText()));
    check(`[${scheme}] the Cisco spare is behind 17.9.4`, /Firmware 17\.9\.3, behind 17\.9\.4/.test(await stockRow(page, 'FOC2231X0AB').innerText()));
    await shot(page, `inv4-01-on-hand${tag}`);

    // 2. The model page lists the spares under the devices; its foot counts them.
    await goKind(page, 'Models');
    await openModelRow(page, 'EX2300-24P');
    await T(page, 'firmware-model').waitFor({ timeout: 8_000 });
    await settle(page, 500);
    const spares = (await T(page, 'firmware-spares').innerText()).replace(/\s+/g, ' ');
    check(`[${scheme}] the model page lists three spares`, (await T(page, 'firmware-spares').locator('.fw-row:not(.fw-row--head)').count()) === 3, spares);
    check(`[${scheme}] with Behind, On chosen and Not known`, /21\.4R3-S5\s*Behind/.test(spares) && /23\.4R2\s*On chosen/.test(spares) && /not known\s*Not known/.test(spares), spares);
    const foot = (await page.locator('.fw-foot').last().innerText()).replace(/\s+/g, ' ');
    check(`[${scheme}] the foot counts the spare too`, /behind the chosen version, and 1 spare is\./.test(foot), foot);
    check(`[${scheme}] the model page does not overflow sideways`, (await noOverflow(page, '[data-testid=firmware-model]')) === '');
    await T(page, 'firmware-spares').scrollIntoViewIfNeeded();
    await shot(page, `inv4-02-model-page${tag}`);

    // 3. The Firmware list's foot: spares behind, by model.
    await goKind(page, 'Firmware');
    await T(page, 'firmware-list').waitFor({ timeout: 8_000 });
    await settle(page, 500);
    const line = (await T(page, 'firmware-spares-behind').innerText()).replace(/\s+/g, ' ');
    check(`[${scheme}] the Firmware list says two spares are behind, by model`, /2 spares are behind their model.s chosen version: C9300-48P, EX2300-24P/.test(line), line);
    await T(page, 'firmware-spares-behind').scrollIntoViewIfNeeded();
    await shot(page, `inv4-03-firmware-list${tag}`);

    // 4. The Checks panel flags the same two spares.
    const checks = await openChecks(page);
    const spareFindings = checks.filter((t) => /spare carries older firmware/i.test(t));
    check(`[${scheme}] Checks flags the two spares behind`, spareFindings.length === 2, checks.join(' | '));
    await shot(page, `inv4-04-checks${tag}`);

    // 5. Upgraded on the bench: type the new version, and both the row and the check clear.
    await onHand(page);
    await stockRow(page, 'HW0218AF0101').locator('.stock__row-head').click();
    const detail = page.getByTestId('stock-item-detail');
    await detail.getByLabel('Firmware').fill('23.4R2');
    await shot(page, `inv4-05-type-version${tag}`);
    await detail.getByRole('button', { name: 'Save', exact: true }).first().click();
    await settle(page, 500);
    check(`[${scheme}] after typing 23.4R2 it is up to date`, /Firmware 23\.4R2, up to date/.test(await stockRow(page, 'HW0218AF0101').innerText()));
    const after = await openChecks(page);
    check(`[${scheme}] and Checks flags only the Cisco spare`, after.filter((t) => /spare carries older firmware/i.test(t)).length === 1, after.join(' | '));
    check(`[${scheme}] no uncaught page errors`, pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }

  // 6. A phone: the On hand rows and the model page.
  {
    const { context, page, pageErrors } = await open({ w: 390, h: 844 });
    await onHand(page);
    check('[phone] the behind spare says so', /behind 23\.4R2/.test(await stockRow(page, 'HW0218AF0101').innerText()));
    await shot(page, 'inv4-06-phone-on-hand');
    await page.evaluate(() => { location.hash = 'inventory?k=models'; });
    await settle(page, 700);
    await openModelRow(page, 'EX2300-24P').catch(() => {});
    await settle(page, 700);
    if (await T(page, 'firmware-spares').count()) {
      await T(page, 'firmware-spares').scrollIntoViewIfNeeded();
      check('[phone] the model page does not overflow sideways', (await noOverflow(page, '[data-testid=firmware-model]')) === '');
      await shot(page, 'inv4-07-phone-model');
    } else check('[phone] the model page opens', false, 'no spares table at phone width');
    check('[phone] no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }

  await browser.close();
  browser = null;
} finally {
  if (browser) await browser.close().catch(() => {});
  if (viteProc) {
    viteProc.kill();
    try { execFileSync('fuser', ['-k', `${PORT}/tcp`]); } catch { /* nothing was listening */ }
  }
  for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
    if (existsSync(f)) rmSync(f);
  }
  check('harness files removed', ![PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE].some(existsSync));
}

console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
