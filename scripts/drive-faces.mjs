// Drives the face editor (d62, ADR-0101) on the real App over the `faces` scene: open fw-01, Draw faces, take USB
// in hand (guides meet what they line up with), lay out the SFP+ group, save the drawing as a model, draw two empty
// boxes from it, redraw it as version 2 and update both boxes from the banner; then a free-standing tower's outline.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-faces.mjs. Overrides: FATHOM_ROOT, PW_CHROMIUM,
// PW_PLAYWRIGHT, FATHOM_SHOTS.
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
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots', 'faces')}/`;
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
  viteProc = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(PORT), '--strictPort'], { cwd: CLIENT, stdio: ['ignore', 'pipe', 'pipe'] });
  let viteLog = '';
  viteProc.stdout.on('data', (d) => { viteLog += d.toString(); });
  viteProc.stderr.on('data', (d) => { viteLog += d.toString(); });
  const up = await waitForServer(`${BASE}/${HARNESS.page}`, 30_000);
  check('client dev server answers', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const T = (page, id) => page.locator(`[data-testid=${id}]`);
  const settle = (page, ms = 400) => page.waitForTimeout(ms);
  async function open({ w = 1440, h = 900, dark = false, scale = 2, waitFor = '.react-flow__node-chassis' } = {}) {
    const context = await browser.newContext({ viewport: { width: w, height: h }, colorScheme: dark ? 'dark' : 'light', deviceScaleFactor: scale });
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/${HARNESS.page}?scene=faces`);
    await page.waitForSelector(waitFor, { timeout: 20_000 }).catch(async (e) => {
      await page.screenshot({ path: SHOTS + 'failed-to-open.png' });
      throw new Error(`the faces scene did not draw: ${pageErrors.join(' | ')} (${e.message.split('\n')[0]})`);
    });
    await settle(page, 1200);
    return { context, page, pageErrors };
  }
  const shot = async (page, name) => {
    await page.screenshot({ path: SHOTS + name + '.png' });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  async function openDevice(page, host) {
    const node = page.locator('.react-flow__node-chassis', { hasText: host }).first();
    // Away from the name, which a double-click renames.
    if ((await node.count()) > 0) {
      const b = await node.boundingBox();
      await node.dblclick({ position: { x: b.width * 0.7, y: b.height / 2 } });
    }
    else await page.locator('[data-device-chassis]', { hasText: host }).first().dblclick();
    await page.waitForSelector('[data-testid=jot]', { timeout: 10_000 }).catch(async (e) => {
      await shot(page, `failed-open-${host}`);
      throw e;
    });
    await settle(page);
  }
  async function drawFaces(page) {
    await T(page, 'draw-faces').click();
    await page.waitForSelector('[data-testid=face-editor]');
    await settle(page);
  }
  async function leave(page) {
    await page.getByRole('button', { name: 'Done' }).click();
    await settle(page, 300);
    await page.keyboard.press('Escape');
    await page.waitForSelector('[data-testid=jot]', { state: 'detached', timeout: 10_000 });
    await settle(page);
  }
  const summary = (page) => T(page, 'face-summary').innerText();
  const portOnFace = (page, label) => page.locator(`[data-testid=face-editor-plate] [data-jot-port][title^="${label} "]`);
  // The line check: every guide and gap line drawn starts and ends on a port, a mark, or the thing in hand.
  async function lineCheck(page) {
    return page.evaluate(() => {
      const things = [...document.querySelectorAll('[data-testid=face-editor-plate] [data-jot-port], .face-editor .face-mark__hit, .face-editor__ghost')].map((el) => el.getBoundingClientRect());
      const on = (x, y) => things.some((r) => x >= r.left - 1.5 && x <= r.right + 1.5 && y >= r.top - 1.5 && y <= r.bottom + 1.5);
      const out = [];
      for (const l of document.querySelectorAll('.face-editor__guide, .face-editor__gap > line:first-child')) {
        const m = l.getScreenCTM();
        const pt = (x, y) => ({ x: x * m.a + y * m.c + m.e, y: x * m.b + y * m.d + m.f });
        const a = pt(l.x1.baseVal.value, l.y1.baseVal.value);
        const b = pt(l.x2.baseVal.value, l.y2.baseVal.value);
        out.push({ a: on(a.x, a.y), b: on(b.x, b.y) });
      }
      return out;
    });
  }

  {
    const { context, page, pageErrors } = await open();
    await shot(page, 'faces-00-canvas');
    await openDevice(page, 'fw-01');
    check('[open] a hand-typed box offers Draw faces', (await T(page, 'draw-faces').count()) === 1);
    await drawFaces(page);
    const sides = await page.locator('.face-editor__top button[disabled]').allInnerTexts();
    check('[faces] rack gear has no sides', sides.join(',').toLowerCase() === 'left,right' && (await page.getByText('rack gear has no sides').count()) === 1, sides.join(','));
    check('[ruler] the ruler reads the rack width', (await page.locator('.face-ruler').innerHTML()).includes('482.6 mm'));
    await shot(page, 'faces-01-editor');

    // USB in hand, held level with the SFP+ cages: guides show what it lines up with, and meet it.
    await page.locator('[data-palette=usb]').click();
    const xe3 = await portOnFace(page, 'xe3').boundingBox();
    await page.mouse.move(xe3.x + xe3.width * 2.6, xe3.y + xe3.height / 2, { steps: 4 });
    await settle(page, 200);
    const guides = await lineCheck(page);
    check('[guides] holding a thing shows guides', guides.length > 0, `${guides.length}`);
    check('[line check] every guide starts and ends on a thing it names', guides.every((g) => g.a && g.b), JSON.stringify(guides));
    check('[hand] the hint says Esc drops it', (await page.locator('.face-editor__hint').innerText()).includes('Esc drops it'));
    await shot(page, 'faces-02-usb-in-hand');
    await page.mouse.down();
    await page.mouse.up();
    await settle(page);
    await page.keyboard.press('Escape');
    await settle(page, 200);
    check('[add] USB is added to the front', (await summary(page)).includes('usb'), await summary(page));
    check('[hand] Esc drops what was in hand', (await page.locator('.face-editor__hint').count()) === 0);

    // The SFP+ group, laid out two rows odd on top.
    for (const [i, l] of ['xe0', 'xe1', 'xe2', 'xe3'].entries()) await portOnFace(page, l).click({ modifiers: i === 0 ? [] : ['Shift'] });
    const sel = await T(page, 'face-selected').innerText();
    check('[group] four SFP+ selected', sel === '4 × SFP+ · xe0 – xe3', sel);
    await page.getByRole('button', { name: 'two rows, odd on top' }).click();
    await settle(page);
    const ys = await Promise.all(['xe0', 'xe1', 'xe2', 'xe3'].map(async (l) => Math.round((await portOnFace(page, l).boundingBox()).y)));
    check('[preset] odd on top: xe0 and xe2 share a row, xe1 and xe3 the next', ys[0] === ys[2] && ys[1] === ys[3] && ys[1] > ys[0], ys.join(','));
    await shot(page, 'faces-03-preset');
    await page.keyboard.press('Control+z');
    await settle(page);
    const back = await Promise.all(['xe0', 'xe1'].map(async (l) => Math.round((await portOnFace(page, l).boundingBox()).y)));
    check('[undo] one Ctrl Z takes the layout back', back[0] === back[1], back.join(','));
    await page.keyboard.press('Control+Shift+z');
    await settle(page);

    // A rear face, and a PSU bay drawn there.
    await page.getByRole('button', { name: 'Rear', exact: true }).click();
    await settle(page);
    await page.locator('[data-palette=psu_bay]').click();
    const face = await T(page, 'face-editor-face').boundingBox();
    await page.mouse.click(face.x + face.width * 0.8, face.y + face.height / 2);
    await page.keyboard.press('Escape');
    await settle(page);
    check('[bay] a PSU bay is drawn on the rear', (await summary(page)).includes('1 PSU bay'), await summary(page));
    await shot(page, 'faces-04-rear');

    // Save as a model: the citation box is washed while empty.
    await page.getByRole('button', { name: 'Save as a model…' }).click();
    await page.getByLabel('Name').fill('Edge 4');
    check('[save] no citation shows its wash', (await page.locator('.face-panel__field--wash').count()) === 1);
    await shot(page, 'faces-05-save');
    await page.getByLabel('Where the drawing comes from').fill('Vendor hardware guide, rev B, page 12');
    await page.getByRole('button', { name: 'Save', exact: true }).click();
    await page.waitForSelector('.face-panel__said');
    check('[save] saved to the catalogue, version 1', (await page.locator('.face-panel__said').innerText()).includes('Edge 4, version 1'));
    check('[save] the box says what it was drawn as', (await T(page, 'face-model').innerText()).includes('Edge 4'));
    check('[save] unvouched, and the maker is not offered Sign', (await T(page, 'face-model').innerText()).includes('Unvouched') && (await page.getByRole('button', { name: /to sign/ }).count()) === 0);
    await shot(page, 'faces-06-saved');
    await leave(page);

    // Two empty boxes drawn from the model.
    for (const host of ['fw-02', 'fw-03']) {
      await openDevice(page, host);
      await drawFaces(page);
      await page.getByRole('button', { name: 'Use it' }).click();
      await settle(page);
      const s = await summary(page);
      check(`[use] ${host} is drawn from Edge 4`, s.includes('8 RJ45') && s.includes('4 SFP+') && s.includes('usb'), s);
      if (host === 'fw-02') await shot(page, 'faces-07-used');
      await leave(page);
    }

    // Version 2: igc0 moves along, and fw-02 and fw-03 hear about it.
    await openDevice(page, 'fw-01');
    await drawFaces(page);
    const igc0 = await portOnFace(page, 'igc0').boundingBox();
    await page.mouse.move(igc0.x + igc0.width / 2, igc0.y + igc0.height / 2);
    await page.mouse.down();
    await page.mouse.move(igc0.x + 60, igc0.y + igc0.height / 2 + 30, { steps: 8 });
    const moving = await lineCheck(page);
    check('[line check] guides while moving meet what they name', moving.every((g) => g.a && g.b), JSON.stringify(moving));
    await shot(page, 'faces-08-moving');
    await page.mouse.up();
    await settle(page);
    check('[changed since] a box edited after its save no longer claims the version', (await T(page, 'face-model').innerText()).includes('Changed since'));
    // Version 2 is saved as though by someone else, so the drive's Steward may review and sign it.
    await page.evaluate(() => { window.__drawnByOther__ = true; });
    await page.getByRole('button', { name: 'Save as a model…' }).click();
    await page.getByRole('button', { name: 'Save', exact: true }).click();
    await page.waitForSelector('.face-panel__said');
    check('[version 2] saved as the next version', (await page.locator('.face-panel__said').innerText()).includes('version 2'));
    await page.getByRole('button', { name: 'Review version 2 to sign…' }).click();
    await settle(page, 200);
    const preview = await T(page, 'drawing-preview').innerText();
    check('[sign] the Sign view shows the catalogue version, with its citation', preview.includes('Version 2 as the catalogue holds it') && preview.includes('8 RJ45') && preview.includes('page 12'), preview);
    await shot(page, 'faces-08b-sign');
    await page.getByRole('button', { name: 'Sign version 2 as drawn here' }).click();
    await settle(page);
    check('[sign] signed, the box says it is vouched for', (await T(page, 'face-model').innerText()).includes('Vouched for by a Steward'), await T(page, 'face-model').innerText());
    await leave(page);

    await openDevice(page, 'fw-02');
    check('[banner] fw-02 says its model has a newer drawing', (await T(page, 'model-banner').count()) === 1);
    const words = await T(page, 'model-banner').innerText();
    check('[banner] says the newer version is vouched', /vouched for by a Steward/.test(words), words);
    check('[banner] offers this box, all, and what changes', /Update this box/i.test(words) && /Update all 2 boxes/i.test(words) && /See what changes/i.test(words), words);
    await page.getByRole('button', { name: 'See what changes' }).click();
    await settle(page, 200);
    check('[banner] names the moved port', (await T(page, 'model-banner-changes').innerText()).includes('igc0'));
    await shot(page, 'faces-09-banner');
    await page.getByRole('button', { name: 'Update all 2 boxes' }).click();
    await settle(page);
    check('[update all] the banner goes once both boxes are updated', (await T(page, 'model-banner').count()) === 0);
    await page.keyboard.press('Escape');
    await settle(page);
    await openDevice(page, 'fw-03');
    check('[update all] fw-03 was updated too', (await T(page, 'model-banner').count()) === 0);
    await page.keyboard.press('Escape');
    await settle(page);

    // A free-standing tower: every face offered, an outline drawn with a shape.
    await openDevice(page, 'tower-01');
    await drawFaces(page);
    check('[free] a free-standing box offers its sides', (await page.locator('.face-editor__top button[disabled]').count()) === 0);
    await page.getByRole('button', { name: 'Rear', exact: true }).click();
    await page.locator('[data-palette=rounded]').click();
    let f = await T(page, 'face-editor-face').boundingBox();
    await page.mouse.click(f.x + 4, f.y + 4, { modifiers: ['Control'] });
    await page.locator('[data-palette=fan]').click();
    f = await T(page, 'face-editor-face').boundingBox();
    await page.mouse.click(f.x + f.width / 2, f.y + f.height * 0.6);
    await page.keyboard.press('Escape');
    await settle(page);
    await shot(page, 'faces-10-tower-rear');
    check('no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));
    await context.close();
  }
  {
    const { context, page } = await open({ dark: true });
    await openDevice(page, 'fw-01');
    await drawFaces(page);
    await page.locator('[data-palette=console]').click();
    const xe = await portOnFace(page, 'xe0').boundingBox();
    await page.mouse.move(xe.x + 40, xe.y + xe.height / 2, { steps: 3 });
    await settle(page, 200);
    await shot(page, 'faces-11-dark');
    await context.close();
  }
  {
    const { context, page } = await open({ w: 390, h: 844, scale: 3, waitFor: '#root *' });
    await page.getByRole('button', { name: /canvas/i }).last().click();
    await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 });
    await settle(page, 800);
    await openDevice(page, 'fw-01').catch(() => {});
    await shot(page, 'faces-12-phone-open');
    // A phone shows the opened device without jot mode's tools (no Add port, no Arrange), so no Draw faces either.
    check('[phone] the opened device draws on a phone', (await T(page, 'jot-device').count()) === 1);
    check('[phone] drawing faces stays with the other plate tools, off a phone', (await T(page, 'draw-faces').count()) === 0);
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
