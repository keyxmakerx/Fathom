// Drives F5-2 and F5-3 (ADR-0093) on the real App over the `lb` scene: the load-balancer icon on the Diagram, the
// device panel's Virtual addresses section (the list and the form), and a trace from edge-fw to the virtual address
// that walks each pool member, one of which the design does not hold. Light and dark; a 390px phone shows the canvas
// only, because the phone field view (ADR-0075) has no side panels.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-load-balancer.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, withHarness } from './drive-lib/kit.mjs';

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const SHOTS = `${process.env.FATHOM_SHOTS ?? '/mnt/project-files/briefs/f5/shots'}/`;
mkdirSync(SHOTS, { recursive: true });
const VERDICT = /\b(permitted|denied|allowed|blocked|reachable|unreachable|reaches|reached)\b/i;

await withHarness(ROOT, 5362, async ({ browser, base }) => {
  for (const [scheme, viewport] of [['light', { width: 1440, height: 900 }], ['dark', { width: 1440, height: 900 }], ['phone', { width: 390, height: 844 }]]) {
    const context = await browser.newContext({ viewport, deviceScaleFactor: 2, colorScheme: scheme === 'dark' ? 'dark' : 'light' });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    await page.goto(`${base}/drive.html?scene=lb`);
    // A phone opens on Find; the canvas is its own tab.
    const canvasTab = page.locator('.phone-tabs button', { hasText: /canvas/i });
    if (scheme === 'phone') await canvasTab.click({ timeout: 15_000 }).catch(() => {});
    await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 });
    const fit = page.locator('button[aria-label="Fit to view"]');
    if ((await fit.count()) > 0) await fit.click();
    await page.waitForTimeout(800);
    await page.screenshot({ path: `${SHOTS}${scheme}-1-diagram.png` });
    if (scheme === 'phone') {
      // The phone field view (ADR-0075) folds the side panels away, so the section and the trace are not on a phone.
      check('[phone] the canvas draws the load balancer', (await page.locator('.react-flow__node-chassis', { hasText: 'f5-dmz' }).count()) === 1);
      check('[phone] no page errors', errors.length === 0, errors.join(' | '));
      await context.close();
      continue;
    }

    // The device panel: the section shows on the load balancer and lists the virtual address.
    await page.locator('.react-flow__node-chassis', { hasText: 'f5-dmz' }).first().click();
    await page.waitForTimeout(800);
    const details = page.getByRole('button', { name: 'Details', exact: true });
    if ((await details.count()) > 0) await details.first().click();
    await page.waitForTimeout(600);
    const fold = page.locator('[data-testid=virtual-addresses]');
    await fold.waitFor({ state: 'attached', timeout: 10_000 });
    await fold.locator('summary').click();
    await fold.scrollIntoViewIfNeeded();
    const rows = await fold.locator('[data-testid=lb-row]').allInnerTexts();
    check(`[${scheme}] the section lists virtual address web`, rows.length === 1 && /172\.16\.0\.10/.test(rows[0]), rows.join(' | '));
    await fold.screenshot({ path: `${SHOTS}${scheme}-2-panel.png` });
    await fold.getByRole('button', { name: 'Edit' }).first().click();
    await page.waitForSelector('[data-testid=lb-form]');
    await fold.scrollIntoViewIfNeeded();
    await fold.screenshot({ path: `${SHOTS}${scheme}-3-form.png` });
    await page.keyboard.press('Escape');

    // The trace: from edge-fw to the virtual address, port 443.
    await page.locator('.react-flow__node-chassis', { hasText: 'edge-fw' }).first().click({ button: 'right', position: { x: 20, y: 10 } });
    await page.locator('.drawing-context-menu__item', { hasText: 'Trace from here' }).click();
    await page.waitForSelector('[data-testid=trace-panel]', { timeout: 5_000 });
    await page.locator('[data-testid=trace-to]').fill('172.16.0.10');
    await page.locator('[data-testid=trace-flow]').fill('TCP 443');
    await page.waitForTimeout(900);
    const members = page.locator('[data-testid=trace-member]');
    const summaries = await members.locator('summary').allInnerTexts();
    check(`[${scheme}] three members are walked`, summaries.length === 3, summaries.join(' | '));
    check(`[${scheme}] web-1 and web-2 arrive, 10.50.0.23 does not`, !/could not/.test(summaries[0] ?? 'x') && !/could not/.test(summaries[1] ?? 'x') && /could not establish/.test(summaries[2] ?? ''), summaries.join(' | '));
    await members.first().locator('summary').click();
    await page.waitForTimeout(200);
    const text = await page.locator('[data-testid=trace-panel]').innerText();
    check(`[${scheme}] the pool hop is named`, /pool web \(3 members\)/.test(text), text.replace(/\s+/g, ' ').slice(0, 400));
    check(`[${scheme}] the member it cannot find says so`, /could not establish/i.test(text));
    check(`[${scheme}] no verdict word`, !VERDICT.test(text), (text.match(VERDICT) ?? [])[0]);
    await page.screenshot({ path: `${SHOTS}${scheme}-4-trace.png` });
    await page.locator('[data-testid=trace-members]').scrollIntoViewIfNeeded();
    await page.locator('[data-testid=trace-panel]').screenshot({ path: `${SHOTS}${scheme}-5-trace-panel.png` });
    // The Diagram look: the load balancer draws with its own icon.
    await page.keyboard.press('Escape');
    await page.waitForTimeout(400);
    await page.locator('[aria-label="Views"]').getByText('Diagram', { exact: true }).click();
    await page.waitForSelector('.drawing-diagram-box');
    await page.getByRole('button', { name: /^Look/ }).first().click();
    await page.locator('[data-testid=style-icons]').click();
    await page.keyboard.press('Escape');
    await page.waitForTimeout(600);
    if ((await fit.count()) > 0) await fit.click();
    await page.waitForTimeout(800);
    check(`[${scheme}] the Diagram draws the load-balancer icon`, (await page.locator('[data-icon=load_balancer]').count()) >= 1);
    await page.screenshot({ path: `${SHOTS}${scheme}-6-diagram-look.png` });
    check(`[${scheme}] no page errors`, errors.length === 0, errors.join(' | '));
    await context.close();
  }
});
console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
