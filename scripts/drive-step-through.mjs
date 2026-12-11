// Drives Step through on the path trace (research-floor-walk, approved 11 Dec 2026) on the real App: a trace from
// srv-01 to nas-01 over the `routing` scene, then Step through: Next and Back walk the hops, the camera frames each
// one, its canvas mark is filled, and the card shows what the engine read, its reason, and the explainer (served
// from the real corpus files). Then the `lb` scene: a walk that ends on a virtual address offers each pool member,
// and goes on into the member's walk and its reply. Light and dark. The phone field view (ADR-0075) has no side
// panels, so the trace and its steps are not on a phone.
// Usage: bash scripts/build-wasm.sh (once), then node scripts/drive-step-through.mjs.
// Overrides: FATHOM_ROOT, PW_CHROMIUM, PW_PLAYWRIGHT, FATHOM_SHOTS.
import { mkdirSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { check, fails, withHarness } from './drive-lib/kit.mjs';

const ROOT = process.env.FATHOM_ROOT || resolve(dirname(fileURLToPath(import.meta.url)), '..');
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots', 'step-through')}/`;
mkdirSync(SHOTS, { recursive: true });
const VERDICT = /\b(permitted|denied|allowed|blocked|reachable|unreachable|reaches|reached)\b/i;

// `GET /learn/explainers` from the corpus itself: the fields the step card reads (id, title, subject, terse), each
// entry unreviewed while its `reviewed_by` is the placeholder, as the server sends it.
function corpusExplainers(file) {
  const text = readFileSync(join(ROOT, 'corpus/explainers', file), 'utf8');
  return text
    .split(/\n(?=- id: )/)
    .slice(1)
    .map((chunk) => {
      const one = (re) => chunk.match(re)?.[1]?.trim() ?? null;
      const terse = chunk.match(/\n {2}terse: >\n([\s\S]*?)\n\s*\n/)?.[1]?.replace(/\s+/g, ' ').trim() ?? null;
      return {
        id: one(/^- id: (\S+)/),
        class: one(/\n {2}class: (\S+)/) ?? 'concept',
        title: one(/\n {2}title: "([^"]*)"/),
        subject: one(/\n {2}subject: \{ path: ([^ }]+) \}/),
        platforms: ['*'],
        tab: one(/\n {2}tab: "([^"]*)"/),
        terse,
        explained: null,
        teaching: null,
        breaks_if_wrong: null,
        reviewed_on: one(/\n {2}reviewed_on: (\S+)/),
        reviewed: !/\n {2}reviewed_by: </.test(chunk),
        sources: [],
      };
    });
}
const EXPLAINERS = JSON.stringify([...corpusExplainers('network-basics.yaml'), ...corpusExplainers('ipsec-concepts.yaml')]);

const camera = (page) => page.locator('.react-flow__viewport').first().getAttribute('style');

await withHarness(ROOT, 5363, async ({ browser, base }) => {
  for (const scheme of ['light', 'dark']) {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2, colorScheme: scheme });
    await context.route(/\/learn\/explainers$/, (route) => route.fulfill({ status: 200, contentType: 'application/json', body: EXPLAINERS }));
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    const tag = (s) => `[${scheme}] ${s}`;

    // A trace from srv-01 to nas-01.
    await page.goto(`${base}/drive.html?scene=routing`);
    await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 });
    await page.waitForTimeout(800);
    await page.locator('.react-flow__node-chassis', { hasText: 'srv-01' }).first().click({ button: 'right', position: { x: 20, y: 10 } });
    await page.locator('.drawing-context-menu__item', { hasText: 'Trace from here' }).click();
    await page.waitForSelector('[data-testid=trace-panel]', { timeout: 5_000 });
    await page.locator('[data-testid=trace-to]').fill('nas-01');
    await page.locator('.trace-suggest button', { hasText: 'nas-01' }).first().click();
    await page.waitForTimeout(2200);
    const hops = await page.locator('[data-testid=trace-hop]').allInnerTexts();
    check(tag('the trace lists its hops'), hops.length >= 3, hops.map((h) => h.split('\n')[0]).join(' | '));
    const start = page.locator('[data-testid=trace-step-start]');
    check(tag('Step through is offered'), (await start.count()) === 1);
    await page.screenshot({ path: `${SHOTS}${scheme}-1-trace.png` });

    // Step through: the first hop, Next focused.
    const before = await camera(page);
    await start.click();
    await page.waitForSelector('[data-testid=trace-steps]');
    await page.waitForTimeout(900);
    const heading = page.locator('[data-testid=trace-step-heading]');
    check(tag('the card opens on hop 1'), /^Hop 1 of \d+$/i.test(await heading.innerText()), await heading.innerText());
    check(tag('Next has the keyboard'), await page.evaluate(() => document.activeElement?.getAttribute('data-testid') === 'trace-step-next'));
    check(tag('Back waits on the first hop'), await page.locator('[data-testid=trace-step-back]').isDisabled());
    check(tag('the list of every hop gives way to the card'), (await page.locator('[data-testid=trace-hops]').count()) === 0);

    // Walk on, one hop at a time: the camera moves, the mark of the hop is filled, the card says what the engine read.
    const total = Number((await heading.innerText()).match(/of (\d+)/i)?.[1] ?? 0);
    let shots = 0;
    let learned = 0;
    let last = await camera(page);
    let moved = before !== last ? 1 : 0;
    for (let i = 2; i <= total; i += 1) {
      await page.keyboard.press('Enter');
      await page.waitForTimeout(900);
      const now = await heading.innerText();
      check(tag(`Next moves to hop ${i}`), new RegExp(`^Hop ${i} of ${total}$`, 'i').test(now), now);
      const cam = await camera(page);
      if (cam !== last) moved += 1;
      last = cam;
      check(tag(`hop ${i}'s mark is filled`), (await page.locator('.trace-dot--now').count()) === 1);
      const card = await page.locator('[data-testid=trace-steps]').innerText();
      check(tag(`hop ${i}: no verdict word`), !VERDICT.test(card), (card.match(VERDICT) ?? [])[0]);
      if ((await page.locator('[data-testid=trace-step-learn]').count()) > 0) {
        learned += 1;
        if (shots < 3) {
          shots += 1;
          await page.screenshot({ path: `${SHOTS}${scheme}-2-step-${shots}.png` });
          if (shots === 1) await page.locator('[data-testid=trace-panel]').screenshot({ path: `${SHOTS}${scheme}-3-card.png` });
        }
      }
    }
    check(tag('the camera moved for the hops'), moved >= 2, `${moved} moves over ${total} hops`);
    check(tag('hops link their explainer'), learned >= 2, String(learned));
    check(tag('the last hop says Done'), /^done$/i.test(await page.locator('[data-testid=trace-step-next]').innerText()));
    await page.screenshot({ path: `${SHOTS}${scheme}-4-last.png` });

    // Back, the arrow keys, the explainer, and Escape (out of the steps, then out of the trace).
    await page.locator('[data-testid=trace-step-back]').click();
    await page.waitForTimeout(500);
    check(tag('Back goes one hop back'), new RegExp(`^Hop ${total - 1} of`, 'i').test(await heading.innerText()), await heading.innerText());
    await page.keyboard.press('ArrowLeft');
    await page.waitForTimeout(500);
    check(tag('the left arrow goes back too'), new RegExp(`^Hop ${total - 2} of`, 'i').test(await heading.innerText()), await heading.innerText());
    const learn = page.locator('[data-testid=trace-step-learn] button').first();
    if ((await learn.count()) > 0) {
      await learn.click();
      await page.waitForTimeout(500);
      check(tag('Learn opens the explainer'), (await page.locator('.learn-entry, [data-testid=learn-entry]').count()) >= 1 || (await page.getByText('Unreviewed').count()) >= 1);
      await page.screenshot({ path: `${SHOTS}${scheme}-5-explainer.png` });
      await page.keyboard.press('Escape');
      await page.waitForTimeout(400);
    }
    if ((await page.locator('[data-testid=trace-steps]').count()) === 1) {
      await page.locator('[data-testid=trace-step-next]').focus();
      await page.keyboard.press('Escape');
      await page.waitForTimeout(900);
    }
    check(tag('Escape leaves the steps and keeps the trace'), (await page.locator('[data-testid=trace-steps]').count()) === 0 && (await page.locator('[data-testid=trace-hops]').count()) === 1);
    check(tag('... every mark showing again, none filled'), (await page.locator('.trace-dot--now').count()) === 0);

    // A walk that ends on a load balancer's virtual address: each member offered at the pool.
    await page.goto(`${base}/drive.html?scene=lb`);
    await page.waitForSelector('.react-flow__node-chassis', { timeout: 15_000 });
    await page.waitForTimeout(800);
    await page.locator('.react-flow__node-chassis', { hasText: 'edge-fw' }).first().click({ button: 'right', position: { x: 20, y: 10 } });
    await page.locator('.drawing-context-menu__item', { hasText: 'Trace from here' }).click();
    await page.waitForSelector('[data-testid=trace-panel]', { timeout: 5_000 });
    await page.locator('[data-testid=trace-to]').fill('172.16.0.10');
    await page.locator('[data-testid=trace-flow]').fill('TCP 443');
    await page.waitForTimeout(2200);
    await page.locator('[data-testid=trace-step-start]').click();
    await page.waitForSelector('[data-testid=trace-steps]');
    for (let i = 0; i < 20 && (await page.locator('[data-testid=trace-step-members]').count()) === 0; i += 1) {
      await page.locator('[data-testid=trace-step-next]').click();
      await page.waitForTimeout(500);
    }
    const offer = await page.locator('[data-testid=trace-step-members] button').allInnerTexts();
    check(tag('the pool offers each member'), offer.length === 3, offer.join(' | '));
    await page.waitForTimeout(500);
    await page.screenshot({ path: `${SHOTS}${scheme}-6-pool.png` });
    await page.locator('[data-testid=trace-step-members] button', { hasText: 'web-1' }).click();
    await page.waitForTimeout(900);
    check(tag('the member’s walk follows'), /web-1 · the walk to it · hop 1 of/i.test(await heading.innerText()), await heading.innerText());
    for (let i = 0; i < 20 && !/the reply/i.test(await heading.innerText()); i += 1) {
      await page.locator('[data-testid=trace-step-next]').click();
      await page.waitForTimeout(500);
    }
    check(tag('then its reply'), /the reply · hop 1 of/i.test(await heading.innerText()), await heading.innerText());
    await page.waitForTimeout(500);
    await page.screenshot({ path: `${SHOTS}${scheme}-7-reply.png` });
    const reply = await page.locator('[data-testid=trace-steps]').innerText();
    check(tag('the reply: no verdict word'), !VERDICT.test(reply), (reply.match(VERDICT) ?? [])[0]);
    check(tag('no page errors'), errors.length === 0, errors.join(' | '));
    await context.close();
  }
});
console.log(fails.length ? '\nFAILURES:\n  ' + fails.join('\n  ') : '\nALL CHECKS PASSED');
process.exit(fails.length ? 1 : 0);
