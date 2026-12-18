// Proves ADR-0062 against the real compiled client: the Inventory table windows 600 rows, edits a
// cell in place and Tabs to the next, adds a thing by name, defines a custom field and fills it,
// filters, pastes rows, bulk-tags, opens a page with tabs, and Show on canvas. Same harness as
// drive-tags.mjs. Usage: node scripts/drive-inventory.mjs  (FATHOM_SHOTS picks the screenshot dir)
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

// The filter line is folded behind the toolbar's Filter button until it is asked for (r30-small).
async function openFilter(p, label) {
  const line = p.getByLabel(label);
  if ((await line.count()) === 0) await p.getByRole('button', { name: 'Filter', exact: true }).click();
  return line;
}
// The name box opens from + Device (r30-small).
async function openAdder(p) {
  const box = p.getByLabel(/Name of the new/);
  if ((await box.count()) === 0) await p.getByRole('button', { name: '+ Device', exact: true }).click();
  return box;
}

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

// Step 1: copy the shared throwaway harness into `client/`.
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
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>Fathom — ADR-0062 proof preview (throwaway, not shipped)</title>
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

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await context.newPage();
  const pageErrors = [];
  page.on('pageerror', (e) => pageErrors.push(e.message));
  page.on('console', (m) => { if (m.type() === 'error') console.log('    console error: ' + m.text().slice(0, 300)); });
  const shot = async (name) => {
    await page.screenshot({ path: SHOTS + name });
    console.log('    wrote ' + SHOTS + name);
  };

  const SCENE = process.env.FATHOM_SCENE ?? 'estate';
  const WRITES = SCENE !== 'scale';
  const timings = {};
  // FATHOM_PROFILE_STEPS=1 profiles each timed step after the first list and prints its top self time when it ran over 300 ms.
  let stepCdp = null;
  const profileStep = async (name, ms, profile) => {
    if (ms < 300) return;
    const self = new Map();
    const byId = new Map(profile.nodes.map((n) => [n.id, n]));
    profile.samples.forEach((id, i) => {
      const f = byId.get(id).callFrame;
      const k = `${f.functionName || '(anon)'} ${f.url.split('/').slice(-2).join('/')}:${f.lineNumber}`;
      self.set(k, (self.get(k) ?? 0) + (profile.timeDeltas[i] ?? 0));
    });
    console.log(`    step "${name}" ${ms} ms, top self time (ms):\n` + [...self.entries()].sort((a, b) => b[1] - a[1]).slice(0, 14).map(([k, v]) => `      ${Math.round(v / 1000)}  ${k}`).join('\n'));
  };
  const timed = async (name, fn) => {
    const profiling = stepCdp != null && timings['first list'] !== undefined;
    if (profiling) {
      await stepCdp.send('Profiler.setSamplingInterval', { interval: 500 });
      await stepCdp.send('Profiler.start');
    }
    const t = Date.now();
    const r = await fn();
    timings[name] = Date.now() - t;
    if (profiling) await profileStep(name, timings[name], (await stepCdp.send('Profiler.stop')).profile);
    return r;
  };
  const hashOf = () => page.evaluate(() => window.location.hash);
  const railCount = async (word) => {
    const t = await page.locator('.inventory-place__rail').innerText();
    const m = new RegExp(word + '\\s*([\\d,]+)').exec(t);
    return m ? Number(m[1].replace(/,/g, '')) : null;
  };

  // FATHOM_PROFILE=1 prints where the first seconds go (top self time), for finding what is slow to open.
  let cdp = null;
  if (process.env.FATHOM_PROFILE_STEPS) {
    stepCdp = await context.newCDPSession(page);
    await stepCdp.send('Profiler.enable');
  }
  if (process.env.FATHOM_PROFILE) {
    cdp = await context.newCDPSession(page);
    await cdp.send('Profiler.enable');
    await cdp.send('Profiler.start');
  }
  await page.goto(`${BASE}/${HARNESS.page}?scene=${SCENE}&scale=${process.env.FATHOM_SCALE ?? '1'}`);
  await timed('canvas first paint (the app lands there)', () => page.waitForSelector('.drawing', { timeout: 240_000 }).catch(async (e) => {
    console.log('    page says: ' + (await page.evaluate(() => document.body.innerText.slice(0, 300)).catch(() => '(page is busy)')));
    throw e;
  }));
  // At estate size the canvas keeps the page busy after its first paint; the wait is part of the baseline.
  await timed('canvas busy until the Inventory tab answers', () => page.getByRole('tab', { name: 'Inventory', exact: true }).click({ timeout: 600_000 }));
  await timed('first list', () => page.waitForSelector('.inv-table__row', { timeout: 60_000 }));
  if (cdp) {
    const { profile } = await cdp.send('Profiler.stop');
    const self = new Map();
    const dt = profile.timeDeltas;
    const byId = new Map(profile.nodes.map((n) => [n.id, n]));
    profile.samples.forEach((id, i) => {
      const f = byId.get(id).callFrame;
      const k = `${f.functionName || '(anon)'} ${f.url.split('/').slice(-2).join('/')}:${f.lineNumber}`;
      self.set(k, (self.get(k) ?? 0) + (dt[i] ?? 0));
    });
    console.log('    top self time (ms):\n' + [...self.entries()].sort((a, b) => b[1] - a[1]).slice(0, 12).map(([k, v]) => `      ${Math.round(v / 1000)}  ${k}`).join('\n'));
  }
  const devicesAll = await railCount('Devices');
  const portsAll = await railCount('Ports');
  const cablesAll = await railCount('Cables');
  check('the rail counts devices, ports and cables', devicesAll > 100 && portsAll > devicesAll && cablesAll > 100, `devices=${devicesAll} ports=${portsAll} cables=${cablesAll}`);
  await shot('v5-01-list.png');

  // 1 — a page replaces the list; Back restores scroll, filter and the address.
  const line = (await openFilter(page, 'Filter devices'));
  await line.fill('role:server');
  await page.waitForTimeout(400);
  const switches = await page.locator('.inv-table__scroll').evaluate((el) => el.scrollHeight);
  await page.locator('.inv-table__scroll').evaluate((el) => { el.scrollTop = 900; });
  await page.waitForTimeout(200);
  const before = await page.locator('.inv-table__scroll').evaluate((el) => el.scrollTop);
  const firstName = await page.locator('.inv-table__row').first().locator('[role=gridcell]').nth(1).innerText();
  await timed('open a row', async () => {
    await page.locator('.inv-table__row').first().locator('[role=gridcell]').nth(1).click();
    await page.waitForSelector('.inv-page', { timeout: 10_000 });
  });
  check('opening a row replaces the list', (await page.locator('.inv-table__row').count()) === 0);
  check('the address names the open row', (await hashOf()).includes('o='), await hashOf());
  await shot('v5-02-page.png');
  await timed('Back to the list', async () => {
    await page.goBack();
    await page.waitForSelector('.inv-table__row', { timeout: 10_000 });
  });
  await page.waitForTimeout(300);
  const after = await page.locator('.inv-table__scroll').evaluate((el) => el.scrollTop);
  check('the browser Back restores the scroll', Math.abs(after - before) < 40, `before=${before} after=${after}`);
  check('Back keeps the filter line', (await line.inputValue()) === 'role:server');
  void switches;
  void firstName;
  await line.fill('');

  // 2 — the query line: operators, chips, reading in words, errors that name the term.
  await timed('filter: a two-term query', async () => {
    await line.fill('role:switch rack:LON1-A02');
    await page.waitForFunction(() => document.querySelectorAll('.inv-chip').length === 2);
  });
  const chips = await page.locator('.inv-chip').count();
  check('each condition is a chip', chips === 2, `chips=${chips}`);
  const reading = await page.locator('.inv-fq__reading').innerText();
  check('the line is read back in words', /Role is switch/i.test(reading) && /LON1-A02/.test(reading), reading);
  await page.waitForTimeout(350); // the address follows the line a moment after the last key
  check('the line is in the address', decodeURIComponent(await hashOf()).includes('q=role:switch'), await hashOf());
  await shot('v5-03-query.png');
  await line.fill('rak:LON1-A02');
  await page.waitForTimeout(300);
  check('a bad term is named', (await page.locator('.inv-fq__errors').innerText()).includes('rak'));
  await line.fill('');

  // 3 — Find anything.
  const find = page.getByLabel('Find anything');
  await timed('find: device and port', async () => {
    await find.fill('lon1-a02-tor1 ge-0/0/4');
    await page.waitForSelector('.inv-find__panel', { timeout: 5_000 });
  });
  const readingFind = await page.locator('.inv-find__reading').innerText();
  check('Find says how it read the clue', /port ge-0\/0\/4 on lon1-a02-tor1/.test(readingFind), readingFind);
  await shot('v5-04-find.png');
  await find.press('Enter');
  await page.waitForSelector('.inv-page', { timeout: 10_000 });
  check('Enter on exactly one match opens it', (await page.locator('.inv-page').innerText()).includes('ge-0/0/4'));
  check('Back says where it goes', (await page.getByTestId('inv-back').getAttribute('title')).includes('Back to Devices'));
  await page.getByTestId('inv-back').click();
  await page.waitForSelector('.inv-table__row', { timeout: 10_000 });
  // A fragment with no exact match (an exact one now opens, even beside partial ones).
  await find.fill('lon1-a0');
  await page.waitForSelector('.inv-find__group', { timeout: 5_000 });
  await find.press('Enter');
  check('Enter on many matches lists them instead of opening', (await page.locator('.inv-page').count()) === 0 && (await page.locator('.inv-find__hit').count()) > 1);
  await shot('v5-05-find-many.png');
  await find.fill('');
  await page.keyboard.press('Escape');
  check('clearing the box and Esc bring the list back', (await page.locator('.inv-find__panel').count()) === 0 && (await page.locator('.inv-table__row').count()) > 0);

  // 4 — the Where bar: counts follow it, Find says what it hides, Clear puts it back.
  await page.getByRole('button', { name: /^Devices/ }).first().click().catch(() => {});
  // One premises holds every site's racks (the closet model has one), so Where's rows tell the sites apart.
  await page.locator('.inv-where').getByLabel('Site').selectOption({ index: 1 });
  await timed('Where: pick a row', async () => {
    await page.locator('.inv-where').getByLabel('Row').selectOption('LON2 Row A');
    await page.waitForFunction((all) => !new RegExp('Devices\\s*' + all).test(document.querySelector('.inventory-place__rail')?.textContent?.replace(/,/g, '') ?? ''), devicesAll);
  });
  const devicesLon2 = await railCount('Devices');
  check('Where narrows the rail counts', devicesLon2 > 0 && devicesLon2 < devicesAll, `all=${devicesAll} LON2 Row A=${devicesLon2}`);
  await find.fill('lon1-a02-tor1');
  await page.waitForSelector('.inv-find__outside', { timeout: 5_000 });
  const outside = await page.locator('.inv-find__outside').innerText();
  check('Find says what Where hides', /1 more outside Northwind › LON2 Row A/.test(outside), outside);
  await shot('v5-06-where.png');
  await find.fill('');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: /^Clear/ }).first().click();
  await page.waitForTimeout(400);
  check('Clear restores the counts', (await railCount('Devices')) === devicesAll);

  // 5 — column menus, a second sort, footer totals.
  const rail = page.locator('.inventory-place__rail');
  await rail.getByRole('button', { name: /^Cables/ }).first().click();
  await page.waitForSelector('.inv-table__row', { timeout: 30_000 });
  await page.getByLabel('Sheath menu').click();
  const menu = page.locator('.inv-cm');
  await menu.waitFor();
  const menuText = await menu.innerText();
  check('a column menu lists its values with counts', /\d/.test(menuText) && /show only/i.test(menuText), menuText.replace(/\s+/g, ' ').slice(0, 120));
  await shot('v5-07-column-menu.png');
  await menu.getByRole('group', { name: 'Sheath values' }).getByRole('checkbox').first().check();
  await page.waitForTimeout(300);
  const cableLine = (await openFilter(page, 'Filter cables'));
  check('picking a value writes the filter line', /^sheath:/.test(await cableLine.inputValue()), await cableLine.inputValue());
  await page.keyboard.press('Escape');
  await cableLine.fill('');
  await cableLine.blur();
  await page.getByLabel('Label menu').click();
  const bigMenu = await page.locator('.inv-cm').innerText();
  check('a column with thousands of values asks for a typed condition', /too many to list/.test(bigMenu), bigMenu.replace(/\s+/g, ' ').slice(0, 140));
  await page.getByLabel('Label value').fill('C-1041');
  await page.getByRole('button', { name: 'Apply', exact: true }).click();
  await page.waitForTimeout(300);
  check('the typed condition is written into the line', (await cableLine.inputValue()) === 'name~C-1041', await cableLine.inputValue());
  await page.keyboard.press('Escape');
  await cableLine.fill('');
  await cableLine.blur();
  await timed('scroll: to the end of the cables', async () => {
    await page.locator('.inv-table__scroll').evaluate((el) => { el.scrollTop = el.scrollHeight; });
    await page.waitForFunction(() => {
      const el = document.querySelector('.inv-table__scroll');
      const rows = [...document.querySelectorAll('.inv-table__row')];
      const last = rows[rows.length - 1]?.getBoundingClientRect();
      return el && last && last.bottom <= el.getBoundingClientRect().bottom + 2 && last.bottom > el.getBoundingClientRect().top;
    });
  });
  await page.locator('.inv-table__scroll').evaluate((el) => { el.scrollTop = 0; });
  await timed('sort: cables by length', async () => {
    await page.getByRole('columnheader', { name: /Length/ }).getByRole('button').first().click();
    await page.waitForFunction(() => window.location.hash.includes('s=length'));
  });
  await page.getByRole('columnheader', { name: /Sheath/ }).getByRole('button').first().click({ modifiers: ['Shift'] });
  await page.waitForTimeout(300);
  check('shift-click adds a second sort', /s=length%3Aasc%2Csheath%3Aasc/.test(await hashOf()), await hashOf());
  const foot = await page.locator('.inv-foot').innerText();
  check('the footer counts the rows and adds up cable length', /cables/.test(foot) && /Cable length\s+[\d,]+ m/.test(foot), foot.replace(/\s+/g, ' '));
  await shot('v5-08-footer.png');

  // 6 — select all matching, then a bulk change with a preview, one Undo step.
  await rail.getByRole('button', { name: /^Devices/ }).first().click();
  await page.waitForSelector('.inv-table__row', { timeout: 30_000 });
  const devLine = (await openFilter(page, 'Filter devices'));
  await devLine.fill('role:server rack:LON1-A03');
  await page.waitForTimeout(300);
  const servers = Number(/(\d[\d,]*)(?: of [\d,]+)? devices/.exec(await page.locator('.inv-foot').innerText())?.[1].replace(/,/g, ''));
  await page.locator('.inv-table__row').first().getByRole('checkbox').check();
  await page.getByRole('button', { name: /^Select all [\d,]+ matching/ }).click();
  check('Select all N matching ticks every row the line matches', (await page.locator('.inv-bulk').innerText()).includes(`${servers.toLocaleString('en-GB')} selected`), `servers=${servers}`);
  await page.getByLabel('Column to set').selectOption('role');
  await page.getByLabel('Value').fill('other');
  await timed('bulk: preview a change', async () => {
    await page.getByRole('button', { name: 'Set', exact: true }).click();
    await page.waitForSelector('.inv-bulkpv');
  });
  const pv = await page.locator('.inv-bulkpv').innerText();
  check('the preview shows before and after and how many change', /Set Role to other/.test(pv) && /would change/.test(pv) && /server/.test(pv), pv.replace(/\s+/g, ' ').slice(0, 160));
  await shot('v5-09-bulk-preview.png');
  if (WRITES) {
    await page.getByRole('button', { name: /^Apply to/ }).click();
    await page.waitForTimeout(1500);
    check('nothing is a server any more', (await page.locator('.inv-table__row').count()) === 0);
    await page.getByRole('button', { name: 'Undo', exact: true }).last().click();
    await page.waitForTimeout(1500);
    check('Undo puts every row back in one step', new RegExp('^' + servers.toLocaleString('en-GB') + '( of [\\d,]+)? devices').test(await page.locator('.inv-foot').innerText()), (await page.locator('.inv-foot').innerText()).replace(/\s+/g, ' '));
  } else {
    // Every write saves the whole design through the harness's mock server, which at this size
    // blocks the page for a minute; the numbers that matter here are reads.
    await page.getByRole('button', { name: 'Cancel', exact: true }).click();
    // The worst case a person can ask for: every device in the design, previewed.
    await devLine.fill('');
    await page.waitForTimeout(300);
    if (!(await page.locator('.inv-bulk').count())) await page.locator('.inv-table__row').first().getByRole('checkbox').check();
    await page.getByRole('button', { name: /^Select all [\d,]+ matching/ }).click();
    await page.getByLabel('Column to set').selectOption('role');
    await page.getByLabel('Value').fill('other');
    await timed('bulk: preview a change to every device', async () => {
      await page.getByRole('button', { name: 'Set', exact: true }).click();
      await page.waitForSelector('.inv-bulkpv', { timeout: 60_000 });
    });
    await page.getByRole('button', { name: 'Cancel', exact: true }).click();
    await page.getByRole('button', { name: 'Clear', exact: true }).first().click();
  }
  await devLine.fill('');

  // 7 — pages: a cable's run through patch panels, a device's "Plugged into" and port map, a rack.
  await rail.getByRole('button', { name: /^Cables/ }).first().click();
  await page.waitForSelector('.inv-table__row', { timeout: 30_000 });
  const cabLine2 = (await openFilter(page, 'Filter cables'));
  await cabLine2.fill('device:lon1-a02-pp1 device:lon1-a01-cpp1');
  await page.waitForTimeout(400);
  await page.locator('.inv-table__row').first().locator('[role=gridcell]').nth(1).click();
  await page.waitForSelector('.inv-path', { timeout: 10_000 });
  const run = await page.locator('.inv-path').innerText();
  check('a cable page shows its run through two patch panels', /3 cables through 2 patch panels/i.test(run) && (run.match(/patch panel/gi) ?? []).length >= 2, run.replace(/\s+/g, ' ').slice(0, 200));
  check('each stop says site, row, rack and unit', /Northwind › LON1 Row A › LON1-A0\d › U\d+/.test(run));
  check('the run shows front and rear', /front/.test(run) && /rear/.test(run));
  check('the run carries a Last traced stamp', /Last traced:/.test(run));
  await shot('v5-10-cable-page.png');
  await page.getByTestId('inv-back').click();
  await cabLine2.fill('');
  await cabLine2.blur();
  await find.fill('lon1-a02-tor1');
  await find.press('Enter');
  // What a device is plugged into sits on its Ports tab (the device panel's tabs); the page opens on Details.
  await page.waitForSelector('.inv-plug', { state: 'attached', timeout: 10_000 });
  await page.getByRole('tab', { name: /^Ports/ }).click();
  const plug = await page.locator('.inv-plug').innerText();
  check('a device page says what it is plugged into', /Plugged into/i.test(plug) && /lon1-srv/.test(plug), plug.replace(/\s+/g, ' ').slice(0, 160));
  await shot('v5-11-device-page.png');
  await find.fill('lon1-a02-pp1');
  await find.press('Enter');
  await page.waitForSelector('.inv-page', { timeout: 10_000 });
  await page.getByRole('tab', { name: /^Ports/ }).click();
  await page.waitForSelector('.inv-pm', { timeout: 5_000 });
  check('a patch panel gets a port map', (await page.locator('.inv-pm__col').count()) === 6, String(await page.locator('.inv-pm__col').count()));
  await shot('v5-12-port-map.png');
  await find.fill('rack LON1-A02');
  await find.press('Enter');
  await page.waitForSelector('.inv-rackp', { timeout: 10_000 });
  const rackText = await page.locator('.inv-rackp').innerText();
  check('a rack page lists what is in it and the cables touching it', /In this rack/i.test(rackText) && /Cables touching this rack/i.test(rackText), rackText.replace(/\s+/g, ' ').slice(0, 120));
  await shot('v5-13-rack-page.png');
  await page.getByRole('button', { name: 'Set Where to this rack' }).click();
  await page.waitForTimeout(300);
  check('Set Where to this rack fills the Where bar', (await page.locator('.inv-where').getByLabel('Rack').inputValue()) === 'LON1-A02');
  await page.locator('.inv-where').getByRole('button', { name: /^Clear/ }).click();

  await page.getByTestId('inv-back').click();
  await rail.getByRole('button', { name: /^Devices/ }).first().click();
  await page.waitForSelector('.inv-table__row', { timeout: 30_000 });

  // 8 — a link inside a page is a history entry: the browser's Back works, Back says where it goes,
  // the title is the name, and a device reached by a link still has its Notes and History.
  await find.fill('lon1-a02-tor1');
  await find.press('Enter');
  await page.waitForSelector('.inv-plug', { state: 'attached', timeout: 10_000 });
  await page.getByRole('tab', { name: /^Ports/ }).click();
  await page.waitForTimeout(400); // the address follows a tab a moment after the click
  const deviceAddress = await hashOf();
  await page.locator('.inv-plug li button').first().click();
  await page.waitForSelector('.inv-page', { timeout: 10_000 });
  check('a link in a page is a new address', (await hashOf()) !== deviceAddress && (await hashOf()).includes('o=cable'), await hashOf());
  const linkTitle = await page.locator('.inv-page__title').innerText();
  check('the page title is the name, not an id fragment', linkTitle.length > 0 && !/^cable\s+[A-Z0-9]{4,}$/i.test(linkTitle) && !/[A-Z0-9]{20,}/.test(linkTitle), linkTitle);
  check('Back names the page it goes back to', (await page.getByTestId('inv-back').getAttribute('title')).includes('Back to lon1-a02-tor1'), await page.getByTestId('inv-back').getAttribute('title'));
  await page.goBack();
  await page.waitForSelector('.inv-plug', { state: 'attached', timeout: 10_000 });
  check('the browser Back returns to the page the link was on', (await hashOf()) === deviceAddress);
  await find.fill('rack LON1-A02');
  await find.press('Enter');
  await page.waitForSelector('.inv-rackp', { timeout: 10_000 });
  await page.locator('.inv-rackp .inv-page__list--rack button').first().click();
  await page.waitForSelector('.inv-plug', { state: 'attached', timeout: 10_000 });
  await page.getByRole('tab', { name: /^Notes/ }).click();
  check('a device reached by a link still has its Notes', (await page.locator('textarea[placeholder="Add a note"]').count()) === 1);
  await page.getByRole('tab', { name: /^History/ }).click();
  check('and its History', (await page.locator('.inv-page__body').innerText()).length > 0);
  await page.waitForTimeout(400); // the address follows a tab a moment after the click
  check('the tab is in the address', (await hashOf()).includes('t=history'), await hashOf());
  await page.goBack();
  await page.waitForSelector('.inv-rackp', { timeout: 10_000 });
  await page.getByRole('button', { name: 'Set Where to this rack' }).click();
  await page.waitForTimeout(300);
  // One step back is the page the rack was reached from, as the button says.
  check('Back from the rack names the device it came from', (await page.getByTestId('inv-back').getAttribute('title')).includes('Back to lon1-a02-tor1'));
  await page.getByTestId('inv-back').click();
  await page.waitForSelector('.inv-plug', { state: 'attached', timeout: 10_000 });
  check('a Where set while a page was open survives Back', (await page.locator('.inv-where').getByLabel('Rack').inputValue()) === 'LON1-A02');
  await page.locator('.inv-where').getByRole('button', { name: /^Clear/ }).click();
  await page.getByTestId('inv-back').click();
  await page.waitForSelector('.inv-table__row', { timeout: 10_000 });

  // 9 — scroll and ticks come back after Find, and after a reload.
  await page.waitForSelector('.inv-table__row', { timeout: 30_000 });
  if (await page.locator('.inv-bulk').count()) await page.getByRole('button', { name: 'Clear', exact: true }).first().click();
  await page.locator('.inv-table__scroll').evaluate((el) => { el.scrollTop = 600; });
  await page.waitForTimeout(400);
  // A row well inside the window: the first few rows are only drawn as spare above it.
  await page.locator('.inv-table__row').nth(10).getByRole('checkbox').check();
  const tickedTop = await page.locator('.inv-table__scroll').evaluate((el) => el.scrollTop);
  check('the list is scrolled and a row ticked', tickedTop >= 560 && (await page.locator('.inv-bulk').innerText()).includes('1 selected'), `top=${tickedTop}`);
  await find.fill('lon1-a02-tor1');
  await find.press('Enter');
  await page.waitForSelector('.inv-plug', { state: 'attached', timeout: 10_000 });
  await page.getByTestId('inv-back').click();
  await page.waitForSelector('.inv-table__row', { timeout: 10_000 });
  await page.waitForTimeout(300);
  const restoredTop = await page.locator('.inv-table__scroll').evaluate((el) => el.scrollTop);
  check('Back after Find restores the scroll', Math.abs(restoredTop - tickedTop) < 40, `top=${restoredTop}`);
  check('and the ticked row', (await page.locator('.inv-bulk').innerText()).includes('1 selected'));
  // A reload lands on the same list, scrolled to the same place (the ticks too, when the rows have the same keys).
  await page.waitForTimeout(400);
  await page.reload();
  await page.waitForSelector('.drawing, .inv-table__row', { timeout: 240_000 });
  if (!(await page.locator('.inv-table__row').count())) await page.getByRole('tab', { name: 'Inventory', exact: true }).click({ timeout: 600_000 });
  await page.waitForSelector('.inv-table__row', { timeout: 60_000 });
  await page.waitForTimeout(500);
  const reloadedTop = await page.locator('.inv-table__scroll').evaluate((el) => el.scrollTop);
  check('a reload keeps the scroll', Math.abs(reloadedTop - tickedTop) < 40, `top=${reloadedTop} was ${tickedTop} hash=${await hashOf()}`);
  if (await page.locator('.inv-bulk').count()) await page.getByRole('button', { name: 'Clear', exact: true }).first().click();

  // 10 — pasted text goes through the gate; typed text is stored as typed.
  const adder = await openAdder(page);
  const SECRET = 'Sup3rS3cret!';
  await adder.focus();
  await page.evaluate((text) => {
    const el = document.activeElement;
    const dt = new DataTransfer();
    dt.setData('text/plain', text);
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
  }, `enable secret ${SECRET}`);
  await page.waitForFunction(() => document.activeElement && document.activeElement.value !== '', null, { timeout: 5_000 });
  const pasted = await adder.inputValue();
  check('a paste into a box is gated: the secret never lands', pasted.length > 0 && !pasted.includes(SECRET), pasted);
  await adder.fill('');
  await adder.pressSequentially(`enable secret ${SECRET}`);
  check('typed text is kept as typed', (await adder.inputValue()) === `enable secret ${SECRET}`);
  await adder.fill('');
  // The same boundary covers the table's own cell editor.
  if (WRITES) {
    await page.locator('.inv-table__row').first().locator('[role=gridcell]').nth(6).dblclick();
    const cellEditor = page.locator('.inv-table__editor');
    await cellEditor.waitFor({ timeout: 5_000 });
    await page.evaluate((text) => {
      const el = document.activeElement;
      const dt = new DataTransfer();
      dt.setData('text/plain', text);
      el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
    }, `enable secret ${SECRET}`);
    await page.waitForFunction(() => document.querySelector('.inv-table__editor')?.value !== '', null, { timeout: 5_000 });
    const inCell = await cellEditor.inputValue();
    check('a paste into a table cell is gated too', inCell.length > 0 && !inCell.includes(SECRET), inCell);
    await page.keyboard.press('Escape');
  }

  // 11 — a big bulk change shows a progress line and is one undo step; the notice Undo goes when the header Undo has run.
  if (WRITES) {
    await page.locator('.inv-table__scroll').evaluate((el) => { el.scrollTop = 0; });
    // Step 10's Escape folds the filter line away again: open it before typing.
    await openFilter(page, 'Filter devices');
    await devLine.fill('role:server');
    await page.waitForTimeout(400);
    const countOf = async () => /^([\d,]+)/.exec(await page.locator('.inv-foot').innerText())?.[1];
    const serverCount = await countOf();
    await devLine.fill('');
    await page.waitForTimeout(300);
    await page.getByLabel('Select all rows').check();
    const everyone = await page.locator('.inv-bulk b').innerText();
    await page.getByLabel('Column to set').selectOption('role');
    await page.getByLabel('Value').fill('other');
    await page.getByRole('button', { name: 'Set', exact: true }).click();
    await page.evaluate(() => {
      window.__changing = [];
      new MutationObserver(() => {
        const m = /Changing [\d,]+ of [\d,]+…/.exec(document.querySelector('.inv-toolbar')?.innerText ?? '');
        if (m) window.__changing.push(m[0]);
      }).observe(document.body, { subtree: true, childList: true, characterData: true });
    });
    await page.getByRole('button', { name: /^Apply to/ }).click();
    await page.waitForSelector('.inv-toolbar__undo', { timeout: 60_000 });
    const progress = await page.evaluate(() => window.__changing);
    check('a change over 200 rows shows a progress line', progress.length > 0 && /of \d+/.test(progress.at(-1)), `${everyone}; ${progress.slice(0, 3).join(' | ')}`);
    await page.getByRole('button', { name: 'Undo', exact: true }).first().click();
    await page.waitForTimeout(1500);
    check('after the header Undo the notice has no Undo of its own', (await page.locator('.inv-toolbar__undo').count()) === 0);
    await openFilter(page, 'Filter devices');
    await devLine.fill('role:server');
    await page.waitForTimeout(400);
    check('one Undo put every row back', (await countOf()) === serverCount, `${await countOf()} vs ${serverCount}`);
    await devLine.fill('');
    await page.getByRole('button', { name: 'Clear', exact: true }).first().click().catch(() => {});
  }

  // A save writes the whole estate through the real engine: proof the made-up document is a real one.
  if (WRITES) {
    await (await openAdder(page)).fill('v5-added');
    await page.getByRole('button', { name: 'Add', exact: true }).click();
    await page.waitForSelector('.inv-page', { timeout: 30_000 });
    await page.waitForFunction(() => (window.__saveCount__ ?? 0) > 0, null, { timeout: 60_000 });
  }

  // 12 — a phone (390 x 844): the list, the filter line and a page fit the width; nothing runs off the side.
  {
    const phoneCtx = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true });
    const ph = await phoneCtx.newPage();
    try {
      ph.on('pageerror', (e) => pageErrors.push(e.message));
      const phShot = async (name) => {
        await ph.screenshot({ path: SHOTS + name });
        console.log('    wrote ' + SHOTS + name);
      };
      // Only the Inventory is judged: the shell's top bar is the shell's own business.
      const overflow = () => ph.evaluate(() => {
        const root = document.querySelector('.inventory-place');
        const edge = root.getBoundingClientRect().right;
        const wide = [...root.querySelectorAll('*')].filter((el) => {
          const r = el.getBoundingClientRect();
          return !el.closest('.inv-table__scroll, .inv-fp__vals, .inv-toolbar__kinds') && r.width > 0 && r.right > edge + 1;
        });
        return { scrollW: root.scrollWidth, w: root.clientWidth, wide: wide.slice(0, 4).map((el) => `${el.className || el.tagName}:${Math.round(el.getBoundingClientRect().right)}>${Math.round(edge)}`) };
      });
      await ph.goto(`${BASE}/${HARNESS.page}?scene=${SCENE}&scale=${process.env.FATHOM_SCALE ?? '1'}`);
      // A phone lands on Find (Inventory) itself, not the canvas (ADR-0075).
      await ph.waitForSelector('.drawing, .inv-table__row', { timeout: 240_000 });
      if (!(await ph.locator('.inv-table__row').count())) await ph.getByRole('tab', { name: 'Inventory', exact: true }).click();
      await ph.waitForSelector('.inv-table__row', { timeout: 60_000 });
      await phShot('v5-phone-list.png');
      const o1 = await overflow();
      check('phone: the list fits the width', o1.scrollW <= o1.w + 1 && o1.wide.length === 0, JSON.stringify(o1));
      // INV-6: Filter shows on a phone now, so the line is opened by a tap, as a person would.
      check('phone: the toolbar offers Filter', await ph.getByRole('button', { name: 'Filter', exact: true }).isVisible());
      await ph.getByRole('button', { name: 'Filter', exact: true }).click();
      await ph.getByLabel('Filter devices').fill('role:switch rack:LON1-A02');
      await ph.getByLabel('Filter devices').press('Enter');
      await ph.waitForSelector('.inv-chip', { timeout: 10_000 });
      await ph.waitForTimeout(500);
      await phShot('v5-phone-filter.png');
      const o2 = await overflow();
      check('phone: the filter line and its chips fit', o2.scrollW <= o2.w + 1 && o2.wide.length === 0, JSON.stringify(o2));
      await ph.getByRole('button', { name: 'Filters ▾' }).click();
      await ph.waitForTimeout(300);
      await phShot('v5-phone-panel.png');
      const o3 = await overflow();
      check('phone: the Filters panel fits', o3.scrollW <= o3.w + 1 && o3.wide.length === 0, JSON.stringify(o3));
      await ph.getByRole('button', { name: /^Filters/ }).click();
      await ph.locator('.inv-table__row').first().locator('[role=gridcell]').nth(1).click();
      await ph.waitForSelector('.inv-page', { timeout: 10_000 });
      await phShot('v5-phone-page.png');
      const o4 = await overflow();
      check('phone: a page fits', o4.scrollW <= o4.w + 1 && o4.wide.length === 0, JSON.stringify(o4));
      await ph.getByTestId('inv-back').click();
      await ph.waitForSelector('.inv-table__row', { timeout: 10_000 });
      await ph.getByLabel('Find anything').fill('lon1-a02');
      await ph.waitForSelector('.inv-find__panel', { timeout: 5_000 });
      await phShot('v5-phone-find.png');
      const o5 = await overflow();
      check('phone: Find and its results fit', o5.scrollW <= o5.w + 1 && o5.wide.length === 0, JSON.stringify(o5));
    } catch (e) {
      // A phone defect should not hide the desktop timings: say where it stopped and go on.
      await ph.screenshot({ path: SHOTS + 'v5-phone-stopped-here.png' }).catch(() => {});
      check('phone: the drive reaches the end', false, String(e.message).split('\n')[0] + ' (see v5-phone-stopped-here.png)');
    }
    await phoneCtx.close();
  }

  console.log('timings (ms): ' + JSON.stringify(timings));

  const saveCount = await page.evaluate(() => window.__saveCount__ ?? 0);
  if (WRITES) check('the scene saved', saveCount > 0, `saveCount=${saveCount}`);
  const saveLoadFailures = await page.evaluate(() => window.__saveLoadFailures__ ?? []);
  check('every saved payload loaded through the engine', saveLoadFailures.length === 0, saveLoadFailures.join(' | '));
  check('no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));
  await browser.close();
  browser = null;
} catch (e) {
  // Keep a picture of where it stopped: the UI drifts, and the message alone rarely says how.
  if (browser) {
    for (const ctx of browser.contexts()) for (const p of ctx.pages()) await p.screenshot({ path: SHOTS + 'v5-stopped-here.png' }).catch(() => {});
    console.log('    wrote ' + SHOTS + 'v5-stopped-here.png');
  }
  throw e;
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
  check('drive.tsx removed', !existsSync(PREVIEW_TSX));
  check('drive-seed.ts removed', !existsSync(PREVIEW_SEED));
  check('drive-catalogue.json removed', !existsSync(PREVIEW_CATALOGUE));
}

console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
