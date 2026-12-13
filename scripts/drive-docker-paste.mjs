// Drives MOD-8 (Docker output pasted onto a server) through the real App in a real browser, fetch answered by the
// shared harness; every save is loaded through a second real engine, so a save the server would refuse fails.
// Scene `docker-paste`: blackopal (a server) and switch-1 on the canvas. Pastes a six-container `docker ps --format
// json` listing (its Command and Labels carry a secret) with the server selected: the card reads it through the Rust
// reader, one tick per container, the removed-values line; Add puts them on the host in one undo step, and the device
// panel lists them. A second paste adds what is new and offers the rest unticked under "Not in this paste". A compose
// file's environment never reaches the page. Light and dark; PNGs (deviceScaleFactor 2) land in FATHOM_SHOTS, which
// defaults to /tmp/mod8-shots/. Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-docker-paste.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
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
const PORT = 5361;
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = `${process.env.FATHOM_SHOTS ?? '/tmp/mod8-shots'}/`;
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

// Secrets as long as an image takes: they sit in Command, Labels and compose `environment`, and none may reach the page.
const TOKEN = 'Zk9mQ2xS8pLw4VnR7tYbQ3dF';
const PG = 'Tr0ub4dor&3xKq9Zm';
const ps = (o) => JSON.stringify({ Command: '"/init"', CreatedAt: '2026-11-02 09:14:03 +0000 UTC', ID: 'a1b2c3d4e5f6', Image: 'img:latest', Labels: '', LocalVolumes: '0', Mounts: '', Networks: 'bridge', Ports: '', RunningFor: '3 weeks ago', Size: '0B', State: 'running', Status: 'Up 3 weeks', ...o });
const PS = [
  ps({ Names: 'jellyfin', Networks: 'media_default', Ports: '0.0.0.0:8096->8096/tcp, [::]:8096->8096/tcp, 8920/tcp', Command: `"/entrypoint.sh --api-key=${TOKEN}"`, Labels: `com.example.token=${TOKEN},org.opencontainers.image.title=jellyfin` }),
  ps({ Names: 'postgres', Networks: 'media_default,backend', Ports: '5432/tcp' }),
  ps({ Names: 'plex', Networks: 'host' }),
  ps({ Names: 'web', Networks: 'bridge', Ports: '0.0.0.0:8000-8002->8000-8002/tcp, 127.0.0.1:8080->80/tcp, 0.0.0.0:5353->53/udp' }),
  ps({ Names: 'pihole', Networks: 'bridge', Ports: '0.0.0.0:53->53/tcp, 0.0.0.0:53->53/udp, :::53->53/tcp, :::53->53/udp' }),
  ps({ Names: 'grafana', Networks: 'backend', Ports: '0.0.0.0:3000->3000/tcp' }),
].join('\n');
const PS_SECOND = [
  ps({ Names: 'web', Networks: 'bridge', Ports: '127.0.0.1:8080->80/tcp, 0.0.0.0:9443->443/tcp' }),
  ps({ Names: 'vaultwarden', Networks: 'backend', Ports: '0.0.0.0:8222->80/tcp' }),
].join('\n');
const COMPOSE = `name: lab
services:
  db:
    image: postgres:16
    environment:
      POSTGRES_PASSWORD: ${PG}
    networks: [back]
  app:
    image: x
    environment:
      - SECRET_KEY=${TOKEN}
    ports:
      - "8080:80"
      - "\${METRICS}:9100"
networks:
  back:
    ipam:
      config:
        - subnet: 172.30.0.0/24
`;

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
    await page.mouse.move(1000, 850);
    await page.waitForTimeout(500);
    await page.screenshot({ path: SHOTS + name + '.png' });
    console.log('    wrote ' + SHOTS + name + '.png');
  };

  for (const scheme of ['light', 'dark']) {
    const context = await browser.newContext({ viewport: { width: 1400, height: 900 }, deviceScaleFactor: 2, colorScheme: scheme });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/drive.html?scene=docker-paste`);
    await page.waitForSelector('.react-flow__pane', { timeout: 15_000 });
    await page.waitForTimeout(800);

    // --- docker ps, with the server selected ---------------------------------
    await page.locator('.react-flow__node-freeBox', { hasText: 'blackopal' }).first().click();
    await pasteText(page, PS);
    const card = page.getByTestId('docker-card');
    await card.waitFor({ timeout: 10_000 });
    check(`docker ps output opens the Docker card, not the config card (${scheme})`, (await page.getByTestId('paste-card').count()) === 0);
    check(`the selected server is the host, no question asked (${scheme})`, (await card.locator('select').inputValue()) !== '');
    const said = await card.innerText();
    check(`one tick per container, all six ticked (${scheme})`, (await card.locator('[data-testid=docker-rows] input:checked').count()) === 6, said.slice(0, 400));
    check(`it names networks and ports (${scheme})`, /media_default/.test(said) && /127\.0\.0\.1:8080→80\/tcp/.test(said) && /8000→8000\/tcp/.test(said), said.slice(0, 600));
    check(`it says what was removed, in counts (${scheme})`, /Also removed unread: 2 labels, 6 commands/.test(await page.getByTestId('docker-destroyed').innerText()), await page.getByTestId('docker-destroyed').innerText());
    check(`no secret is anywhere on the page (${scheme})`, !(await page.content()).includes(TOKEN));
    check(`the button says how many (${scheme})`, (await card.getByRole('button', { name: 'Add 6 containers' }).count()) === 1);
    await shot(page, `MOD8-01-preview-${scheme}`);

    // Untick one, then add: one undo step takes the rest back.
    await card.locator('[data-testid=docker-rows] li', { hasText: 'grafana' }).locator('input').uncheck();
    await card.getByRole('button', { name: 'Add 5 containers' }).click();
    await page.waitForTimeout(700);
    check(`Add closes the card (${scheme})`, (await page.getByTestId('docker-card').count()) === 0);
    // The host is selected; its panel is under the rail's Details tab.
    await page.locator('button, [role=tab]', { hasText: /^details$/i }).first().click();
    // A sketch with no ports opens on its Ports tab; the Containers section is on the panel's own Details tab.
    await page.locator('[role=tab]', { hasText: /^details$/i }).click();
    const fold = page.getByTestId('containers-fold');
    await fold.waitFor({ timeout: 5_000 });
    await fold.locator('summary').click();
    const list = await page.getByTestId('containers-list').innerText();
    check(`the host's panel lists five containers, not grafana (${scheme})`, /jellyfin/.test(list) && /pihole/.test(list) && !/grafana/.test(list), list);
    check(`and their ports (${scheme})`, /8096→8096\/tcp/.test(list) && /127\.0\.0\.1:8080→80\/tcp/.test(list), list);
    await shot(page, `MOD8-02-added-${scheme}`);

    // --- a second paste: new things are added, the rest is offered unticked ---
    await pasteText(page, PS_SECOND);
    await card.waitFor({ timeout: 10_000 });
    const second = await card.innerText();
    check(`the second paste lists what the host has that it does not (${scheme})`, /Not in this paste/.test(second) && /jellyfin/.test(second) && /already here/.test(second), second.slice(0, 700));
    check(`those are unticked (${scheme})`, (await card.getByTestId('docker-not-in-paste').locator('input:checked').count()) === 0);
    await shot(page, `MOD8-03-second-paste-${scheme}`);
    await card.getByRole('button', { name: 'Add 2 containers' }).click();
    await page.waitForTimeout(600);
    const after = await page.getByTestId('containers-list').innerText();
    check(`the second paste added vaultwarden and removed nothing (${scheme})`, /vaultwarden/.test(after) && /jellyfin/.test(after) && /9443→443\/tcp/.test(after), after);

    // Two pastes, two undo steps; the first undo takes back only the second.
    await page.mouse.click(1100, 820);
    await page.keyboard.press('Control+z');
    await page.waitForTimeout(500);
    const undone = await page.getByTestId('containers-list').innerText().catch(() => '');
    check(`one undo takes back the second paste only (${scheme})`, !/vaultwarden/.test(undone) && /jellyfin/.test(undone), undone);
    await page.keyboard.press('Control+z');
    await page.waitForTimeout(500);
    check(`a second undo takes back the first, all five at once (${scheme})`, (await page.getByTestId('containers-fold').count()) === 0);

    // --- a compose file: its environment never reaches the page ---------------
    await page.locator('.react-flow__node-freeBox', { hasText: 'blackopal' }).first().click();
    await pasteText(page, COMPOSE);
    await card.waitFor({ timeout: 10_000 });
    const compose = await card.innerText();
    check(`a compose file opens the same card (${scheme})`, /compose file: 2 containers/.test(compose) && /lab_back/.test(compose), compose.slice(0, 500));
    check(`its two environment values are counted, not shown (${scheme})`, /2 environment values removed in your browser before anything was sent\./.test(compose));
    check(`the \${…} port is listed as left out (${scheme})`, /interpolation/.test(compose));
    const html = await page.content();
    check(`neither secret nor variable name reached the page (${scheme})`, !html.includes(PG) && !html.includes(TOKEN) && !html.includes('POSTGRES_PASSWORD') && !html.includes('SECRET_KEY'));
    await shot(page, `MOD8-04-compose-${scheme}`);
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
    check(`Esc closes it and stores nothing (${scheme})`, (await page.getByTestId('docker-card').count()) === 0 && (await page.getByTestId('containers-fold').count()) === 0);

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
