// Drives MOD-9 (the rest of an OPNsense config.xml) through the real App in a real browser: the paste card reads the
// sanitised sample `corpus/dict/opnsense/samples/config-xml-full.xml` through the Rust reader compiled for the page
// and lists the interfaces with their addresses, the static routes and the firewall and NAT rule counts, and says
// what the gate destroyed in counts (MOD-12: and the device's DNS servers and forwarders). No credential of the sample is anywhere on the page. Add puts the device on the
// canvas; every save is loaded through a second real engine. Light and dark; PNGs (deviceScaleFactor 2) land in
// FATHOM_SHOTS, which defaults to /tmp/mod9-shots/. Usage: bash scripts/build-wasm.sh (once), then
// node scripts/drive-opnsense-paste.mjs. Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';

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
const PORT = 5362;
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = `${process.env.FATHOM_SHOTS ?? '/tmp/mod9-shots'}/`;
mkdirSync(SHOTS, { recursive: true });

const PREVIEW_HTML = CLIENT + '/drive.html';
const PREVIEW_TSX = CLIENT + '/src/drive.tsx';
const PREVIEW_SEED = CLIENT + '/src/drive-seed.ts';
const PREVIEW_CATALOGUE = CLIENT + '/public/drive-catalogue.json';

const WASM_ARTIFACT = CLIENT + '/public/engine/fathom_wasm.wasm';
if (!existsSync(WASM_ARTIFACT)) {
  console.log('==> building the wasm artefact (missing): bash scripts/build-wasm.sh');
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
check('the wasm artefact exists', existsSync(WASM_ARTIFACT), WASM_ARTIFACT);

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
    <title>Fathom drive preview (not shipped)</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/drive.tsx"></script>
  </body>
</html>
`,
);
mkdirSync(CLIENT + '/public', { recursive: true });
copyFileSync(DRIVE_LIB + '/harness.tsx', PREVIEW_TSX);
copyFileSync(DRIVE_LIB + '/seed.ts', PREVIEW_SEED);
copyFileSync(DRIVE_LIB + '/catalogue.json', PREVIEW_CATALOGUE);
check('drive.html written', existsSync(PREVIEW_HTML));

const XML = readFileSync(ROOT + '/corpus/dict/opnsense/samples/config-xml-full.xml', 'utf8');
// Every credential of the sample, by tag, at the length the box writes it. None may reach the page.
const SECRET_TAGS = ['password', 'apikeys', 'key', 'secret', 'otp_seed', 'ldap_bindpw', 'radius_secret', 'prv', 'privkey', 'psk', 'pre-shared-key', 'Key', 'privateKey', 'community', 'enckey', 'tls', 'shared_key', 'auth_pass', 'proxy_passwd', 'auth-gen-token-secret'];
const SECRETS = [];
for (const tag of SECRET_TAGS) {
  const re = new RegExp(`<${tag}>([^<]+)</${tag}>`, 'g');
  for (let m = re.exec(XML); m !== null; m = re.exec(XML)) {
    for (const line of m[1].trim().split('\n')) for (const part of line.split('|')) {
      if (part.length >= 8 && !part.startsWith('#') && !part.startsWith('-----')) SECRETS.push(part);
    }
  }
}

let viteProc = null;
let browser = null;

const pasteText = (page, text) =>
  page.evaluate((t) => {
    const data = new DataTransfer();
    data.setData('text/plain', t);
    document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
  }, text);

try {
  console.log(`==> starting the client dev server on port ${PORT}`);
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], {
    cwd: CLIENT,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });
  const up = await waitForServer(`${BASE}/drive.html`, 30_000);
  check('client dev server answers /drive.html', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const shot = async (page, name) => {
    // Let the card finish arriving, and keep the pointer off the canvas so no hover card sits on it.
    await page.mouse.move(1300, 880);
    await page.waitForTimeout(500);
    await page.screenshot({ path: SHOTS + name + '.png' });
    console.log('    wrote ' + SHOTS + name + '.png');
  };

  check(`the sample carries credentials to look for`, SECRETS.length > 25, String(SECRETS.length));
  for (const scheme of ['light', 'dark']) {
    const context = await browser.newContext({ viewport: { width: 1400, height: 900 }, deviceScaleFactor: 2, colorScheme: scheme });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/drive.html?scene=docker-paste`);
    await page.waitForSelector('.react-flow__pane', { timeout: 15_000 });
    await page.waitForTimeout(800);

    await pasteText(page, XML);
    const card = page.getByTestId('paste-card');
    await card.waitFor({ timeout: 15_000 });
    await card.getByTestId('paste-destroyed').waitFor({ timeout: 15_000 });
    const said = await card.innerText();
    check(`it reads the hostname and platform (${scheme})`, /granite/.test(said) && /opnsense/i.test(said), said.slice(0, 300));
    check(`the interfaces carry their addresses (${scheme})`, /192\.168\.1\.1\/24/.test(said) && /10\.10\.10\.1\/24/.test(said) && /2001:db8:10::1\/64/.test(said) && /198\.51\.100\.2\/29/.test(said), said.slice(0, 600));
    const routes = await card.getByTestId('paste-routes').innerText();
    check(`three static routes with their next hops (${scheme})`, /172\.16\.0\.0\/16\s+via 10\.10\.10\.254/.test(routes) && /10\.99\.0\.0\/24\s+via 198\.51\.100\.1/.test(routes) && /2001:db8:77::\/48\s+via 2001:db8:10::fe/.test(routes) && !/192\.0\.2\.0/.test(routes) && !/10\.77\.0\.0/.test(routes), routes);
    const rules = await card.getByTestId('paste-rules').innerText();
    check(`it counts the firewall and NAT rules (${scheme})`, /6 firewall rules, 9 NAT rules/.test(rules), rules);
    const gate = await card.getByTestId('paste-destroyed').innerText();
    check(`the gate's counts are by kind, never values (${scheme})`, /destroyed \d+ values/.test(gate) && /password/.test(gate) && /psk/.test(gate) && /cert-key/.test(gate), gate);
    const html = await page.content();
    check(`no credential of the sample is on the page (${scheme})`, SECRETS.every((s) => !html.includes(s)), SECRETS.find((s) => html.includes(s)) ?? '');
    check(`no rule's words are on the page (${scheme})`, !/IoT cannot reach the LAN|WireGuard in|Legacy: LAN/.test(html));
    await shot(page, `MOD9-01-preview-${scheme}`);

    await card.getByRole('button', { name: 'Add' }).click();
    await page.waitForTimeout(800);
    check(`Add closes the card (${scheme})`, (await page.getByTestId('paste-card').count()) === 0);
    check(`the device is on the canvas (${scheme})`, (await page.locator('.react-flow__node-freeBox', { hasText: 'granite' }).count()) >= 1);
    const after = await page.content();
    check(`still no credential on the page after Add (${scheme})`, SECRETS.every((s) => !after.includes(s)));
    await shot(page, `MOD9-02-added-${scheme}`);

    // MOD-12: the box's Unbound and dnsmasq servers came with the paste, on the new device's panel; the forwarders that
    // are on for every name are kept, and the per-domain forward, the DoT hostname and the disabled forwarder are not.
    await page.getByText(/^details$/i).last().click();
    const dnsFold = page.getByTestId('dns-fold');
    await dnsFold.waitFor({ timeout: 15_000 });
    const dnsSaid = (await dnsFold.innerText()).replace(/\s+/g, ' ');
    check(`the pasted box has its Unbound server and dnsmasq (${scheme})`, /DNS · Unbound · resolver/.test(dnsSaid) && /DNS · dnsmasq · resolver/.test(dnsSaid), dnsSaid);
    check(`Unbound's forwarders for every name are listed as outside the design (${scheme})`, /Forwards to 1\.1\.1\.1, 9\.9\.9\.9 · outside the design/.test(dnsSaid), dnsSaid);
    check(`the per-domain forward, the DoT hostname and the disabled forwarder are nowhere on the page (${scheme})`, !/192\.0\.2\.53|192\.0\.2\.54|203\.0\.113\.77|cloudflare-dns\.com|corp\.example/.test(await page.content()));
    await shot(page, `MOD12-06-paste-dns-${scheme}`);

    const failures = await page.evaluate(() => window.__saveLoadFailures__ ?? []);
    check(`every saved payload loaded through the engine (${scheme})`, failures.length === 0, failures.join(' | '));
    check(`no uncaught page errors (${scheme})`, pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }
} finally {
  if (browser) await browser.close().catch(() => {});
  if (viteProc) {
    viteProc.kill();
    try { execFileSync('fuser', ['-k', `${PORT}/tcp`]); } catch { /* nothing was listening */ }
  }
  for (const f of [PREVIEW_HTML, PREVIEW_TSX, PREVIEW_SEED, PREVIEW_CATALOGUE]) {
    if (existsSync(f)) rmSync(f);
  }
  check('drive.html removed', !existsSync(PREVIEW_HTML));
}

console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
