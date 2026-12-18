// Proves sign-off d86 (organisation-wide tags) against the real compiled client, and takes the
// pictures for its Sign-offs card: Steward › Tags beside the real Steward rail (light, dark and a
// phone), and Add tag offering the organisation's list first, this design's own next, then "Add
// “x” to this design only". A chip rename of an organisation tag is refused with where to go.
//
// Uses the shared throwaway harness (`scripts/drive-lib/harness.tsx` + `seed.ts` +
// `catalogue.json`) for the drawing, and `scripts/drive-lib/org-tags-page.tsx` for Steward ›
// Tags, all copied into `client/` and removed below. The organisation's list is answered by the
// harness from `window.__orgTags__`.
//
// Usage:
//   bash scripts/build-wasm.sh   # once, if the artefact is stale
//   node scripts/drive-org-tags.mjs
//
// Environment, all overridable: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
// Playwright is not a repo dependency (ADR-0032 gate zero), reached by absolute path.
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, waitForServer } from './drive-lib/kit.mjs';

const pw = await import(
  process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js'
);
const { chromium } = pw.default ?? pw;

const ROOT = process.env.FATHOM_ROOT
  || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const CLIENT = ROOT + '/client';
const DRIVE_LIB = ROOT + '/scripts/drive-lib';
// Not shared with any other `scripts/drive-*.mjs`.
const PORT = 18541;
const BASE = `http://127.0.0.1:${PORT}`;
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots')}/`;
mkdirSync(SHOTS, { recursive: true });

const html = (title, src) => `<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Fathom — ${title} (throwaway, not shipped)</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="${src}"></script>
  </body>
</html>
`;

const COPIES = [
  [CLIENT + '/drive.html', null, html('d86 drawing preview', '/src/drive.tsx')],
  [CLIENT + '/src/drive.tsx', DRIVE_LIB + '/harness.tsx'],
  [CLIENT + '/src/drive-seed.ts', DRIVE_LIB + '/seed.ts'],
  [CLIENT + '/public/drive-catalogue.json', DRIVE_LIB + '/catalogue.json'],
  [CLIENT + '/drive-org-tags.html', null, html('d86 Steward › Tags preview', '/src/drive-org-tags.tsx')],
  [CLIENT + '/src/drive-org-tags.tsx', DRIVE_LIB + '/org-tags-page.tsx'],
];

const WASM_ARTIFACT = CLIENT + '/public/engine/fathom_wasm.wasm';
if (!existsSync(WASM_ARTIFACT)) {
  console.log('==> building the wasm artefact (missing): bash scripts/build-wasm.sh');
  execFileSync('bash', [ROOT + '/scripts/build-wasm.sh'], { cwd: ROOT, stdio: 'inherit' });
}
check('the wasm artefact exists', existsSync(WASM_ARTIFACT), WASM_ARTIFACT);

for (const [to] of COPIES) {
  if (existsSync(to)) {
    console.error(`refusing to run: ${to} already exists (left from an earlier run?); remove it first`);
    process.exit(2);
  }
}
mkdirSync(CLIENT + '/public', { recursive: true });
for (const [to, from, text] of COPIES) {
  if (from) copyFileSync(from, to);
  else writeFileSync(to, text);
}
check('the throwaway pages are in place', COPIES.every(([to]) => existsSync(to)));

let viteProc = null;
let browser = null;

const ORG_TAGS = [
  { id: 't1', name: 'pci', meaning: 'In scope for card payments', createdBy: 'u1', was: [] },
  { id: 't2', name: 'critical', meaning: 'An outage stops a site', createdBy: 'u1', was: [] },
  { id: 't3', name: 'edge', meaning: 'Faces the internet', createdBy: 'u1', was: [] },
];

async function shot(page, name) {
  await page.screenshot({ path: SHOTS + name });
  console.log('    wrote ' + SHOTS + name);
}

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
  check('client dev server answers', up, up ? '' : viteLog.slice(-2000));
  if (!up) throw new Error('dev server did not come up');

  browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const pageErrors = [];

  // ---------------------------------------------------------------------------------------------
  // 1 — Steward › Tags, light, dark and a phone.
  // ---------------------------------------------------------------------------------------------
  for (const [label, opts, setup] of [
    ['light', { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2 }, null],
    ['dark', { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2, colorScheme: 'dark' }, 'dark'],
    ['phone', { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true }, null],
  ]) {
    const context = await browser.newContext(opts);
    const page = await context.newPage();
    page.on('pageerror', (e) => pageErrors.push(e.message));
    await page.goto(`${BASE}/drive-org-tags.html`);
    await page.waitForSelector('[data-testid="steward-tags"]', { timeout: 15_000 });
    if (setup === 'dark') await page.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
    await page.waitForTimeout(300);
    const text = await page.locator('.org__body').innerText();
    if (label === 'light') {
      check('Steward › Tags lists the organisation’s tags', ['pci', 'edge', 'critical'].every((t) => text.includes(t)), text.slice(0, 300));
      check('it shows each tag’s meaning', text.includes('In scope for card payments'));
      check('tags found only in designs are offered to join', text.includes('cctv') && text.includes('pci-dss'));
      check('a near match is offered as a merge', /Merge into pci/i.test(text), text);
      check('a rename that missed a design is offered to finish', /renamed to critical, not reached here yet/.test(text) && /Merge into critical/i.test(text), text);
      check('a tag found only in designs can be deleted everywhere', (await page.getByRole('button', { name: 'Delete tag cctv from every design' }).count()) === 1);
      const rail = await page.locator('.org-rail').innerText();
      check('the Steward rail carries Tags', (await page.locator('.org-rail').getByRole('button', { name: 'Tags', exact: true }).count()) === 1, rail);
      const colours = await page.evaluate(() => [...document.querySelectorAll('[data-testid="steward-tags"] [style]')].map((e) => e.getAttribute('style')).filter((s) => /colou?r|background/.test(s ?? '')));
      check('tags carry no colour of their own', colours.length === 0, colours.join(' | '));
    }
    await shot(page, `d86-steward-tags-${label}.png`);
    if (label === 'light') {
      // The delete confirmation, which says it reaches every design.
      await page.locator('[data-testid="steward-tags"] tr', { hasText: 'edge' }).getByRole('button', { name: /Delete/ }).click();
      await page.waitForTimeout(200);
      await shot(page, 'd86-steward-tags-delete.png');
      const confirm = await page.locator('.org__body').innerText();
      check('deleting says it reaches every design', /every design/i.test(confirm), confirm.slice(0, 600));
      await page.getByRole('button', { name: 'Keep' }).click();
      await page.getByRole('button', { name: 'Delete tag cctv from every design' }).click();
      await page.waitForTimeout(200);
      const loose = await page.locator('[data-testid="org-tags-loose"]').innerText();
      check('deleting a stray tag says how far it reaches', /Take “cctv” off 6 things in 1 design\?/.test(loose), loose);
      await shot(page, 'd86-steward-tags-clear.png');
    }
    await context.close();
  }

  // ---------------------------------------------------------------------------------------------
  // 2 — Add tag in a design: the organisation's first, this design's own next, then new.
  // ---------------------------------------------------------------------------------------------
  const context = await browser.newContext({ viewport: { width: 1440, height: 1200 }, deviceScaleFactor: 2 });
  await context.addInitScript((tags) => { window.__orgTags__ = tags; }, ORG_TAGS);
  const page = await context.newPage();
  page.on('pageerror', (e) => pageErrors.push(e.message));
  await page.goto(`${BASE}/drive.html?scene=tags`);
  await page.waitForSelector('.drawing', { timeout: 15_000 });
  await page.waitForFunction(() => document.querySelectorAll('.react-flow__node-chassis').length === 2, null, { timeout: 15_000 });
  // acc-01 carries no tag yet, so this design's own "core" is offered beside the organisation's.
  await page.locator('.react-flow__node-chassis', { hasText: 'acc-01' }).click();
  if (!(await page.locator('.drawing-editor__panel').isVisible())) await page.getByTestId('dock-details').click();
  await page.waitForSelector('.drawing-editor__panel', { timeout: 10_000 });
  await page.getByRole('tab', { name: 'Notes' }).click();

  const input = page.locator('.drawing-editor__panel .tag-chips__input');
  // Bring the field to the top of the panel so the whole list shows in the picture.
  await input.evaluate((el) => el.scrollIntoView({ block: 'start' }));
  await input.click();
  await input.fill('c');
  await page.waitForSelector('.drawing-editor__panel .tag-chips__suggestions', { timeout: 5_000 });
  await page.waitForTimeout(200);
  const listText = (await page.locator('.drawing-editor__panel .tag-chips__suggestions').innerText()).toLowerCase();
  const iOrg = listText.indexOf('the organisation’s');
  const iOwn = listText.indexOf('this design’s own');
  const iNew = listText.indexOf('add “c” to this design only');
  check('Add tag shows the organisation’s tags first', iOrg >= 0 && iOrg < iOwn, listText);
  check('then this design’s own', iOwn >= 0 && iOwn < iNew, listText);
  check('then "Add “c” to this design only"', iNew > 0, listText);
  check('an organisation tag shows its meaning', listText.includes('an outage stops a site'), listText);
  await shot(page, 'd86-add-tag-picker.png');

  await page.locator('.drawing-editor__panel .tag-chips__suggestion', { hasText: 'critical' }).first().click();
  await page.waitForTimeout(300);
  const chips = await page.locator('.drawing-editor__panel .tag-chip .tag-chip__name').allTextContents();
  check('picking an organisation tag puts it on the device', chips.includes('critical'), chips.join(', '));

  // A chip rename of the organisation's tag is refused, and says where it is renamed.
  await page.locator('.drawing-editor__panel .tag-chip__name', { hasText: 'critical' }).first().click();
  await page.waitForTimeout(300);
  const panelText = await page.locator('.drawing-editor__panel').innerText();
  const renameOpen = await page.locator('.drawing-editor__panel input.tag-chip__rename').count();
  if (renameOpen) {
    await page.locator('.drawing-editor__panel input.tag-chip__rename').fill('crit');
    await page.locator('.drawing-editor__panel input.tag-chip__rename').press('Enter');
    await page.waitForTimeout(300);
  }
  const afterRename = await page.locator('.drawing-editor__panel').innerText();
  check(
    'renaming an organisation tag from a chip is refused, pointing to Steward › Tags',
    /Steward › Tags/.test(afterRename) || /Steward › Tags/.test(panelText),
    afterRename.slice(0, 800),
  );
  await shot(page, 'd86-chip-rename-refused.png');
  // The refusal keeps the field open, like every other refused rename; Escape puts the name back
  // (and, as everywhere in the drawing today, also closes the panel, so select acc-01 again).
  if (renameOpen) await page.locator('.drawing-editor__panel input.tag-chip__rename').press('Escape');
  await page.waitForTimeout(200);
  if (!(await page.locator('.drawing-editor__panel').isVisible())) {
    await page.locator('.react-flow__node-chassis', { hasText: 'acc-01' }).click();
    if (!(await page.locator('.drawing-editor__panel').isVisible())) await page.getByTestId('dock-details').click();
    await page.waitForSelector('.drawing-editor__panel', { timeout: 10_000 });
    await page.getByRole('tab', { name: 'Notes' }).click();
  }
  const chipsAfter = await page.locator('.drawing-editor__panel .tag-chip .tag-chip__name').allTextContents();
  const panelOpen = await page.locator('.drawing-editor__panel').isVisible();
  check('the chip still reads "critical"', chipsAfter.includes('critical'), `panel open: ${panelOpen}; chips: ${chipsAfter.join(', ')}`);

  // ---------------------------------------------------------------------------------------------
  // 3 — tagging several devices at once offers the organisation's tags first too.
  // ---------------------------------------------------------------------------------------------
  // Two boxes on the canvas (the folder scene), the second added with Control, as React Flow does.
  await page.goto(`${BASE}/drive.html?scene=folder`);
  await page.waitForSelector('.drawing', { timeout: 15_000 });
  // Close the panel so both boxes are clear of it, then Shift adds the second (Drawing.tsx pressNode).
  await page.locator('.react-flow__node', { hasText: 'srx-edge' }).first().click();
  await page.keyboard.press('Escape');
  await page.mouse.move(300, 600);
  await page.mouse.wheel(0, 300);
  await page.waitForTimeout(300);
  await page.locator('.react-flow__node', { hasText: 'srx-edge' }).first().click();
  await page.locator('.react-flow__node', { hasText: 'nas-1' }).first().click({ modifiers: ['Shift'] });
  await page.waitForTimeout(300);
  const multi = page.locator('[data-testid="multi-panel"]');
  check('two devices selected show the several-devices panel', await multi.isVisible().catch(() => false));
  if (await multi.isVisible().catch(() => false)) {
    const multiInput = multi.locator('.tag-chips__input');
    await multiInput.click();
    await multiInput.fill('p');
    await page.waitForSelector('[data-testid="multi-panel"] .tag-chips__suggestions', { timeout: 5_000 });
    const multiList = (await multi.locator('.tag-chips__suggestions').innerText()).toLowerCase();
    check('several devices: the organisation’s tags come first', multiList.indexOf('the organisation’s') === 0 && multiList.includes('pci'), multiList);
    check('several devices: then a new tag for this design only', multiList.includes('add “p” to this design only'), multiList);
    await shot(page, 'd86-multi-device-picker.png');
  }

  check('no uncaught page errors', pageErrors.length === 0, pageErrors.join(' | '));
  await browser.close();
  browser = null;
} finally {
  if (browser) await browser.close().catch(() => {});
  if (viteProc) {
    viteProc.kill();
    try { execFileSync('fuser', ['-k', `${PORT}/tcp`]); } catch { /* nothing was listening */ }
  }
  for (const [to] of COPIES) if (existsSync(to)) rmSync(to);
  check('the throwaway pages are removed', COPIES.every(([to]) => !existsSync(to)));
}

console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
