// The stops proof for drive-stops.mjs (ADR-0107 §2, §3), run inside drive-orders.mjs's harness:
// Ann, a Steward, turns on the hard stop on clashing work for the whole site and sets a change
// freeze over the Harbour plan's window, both signed in her browser. The plan panel holds the
// plan with its reason and the freeze warning; the Work tab marks the window; ending the freeze
// leaves the clash with Harbour Clinic's order holding it.
import { check } from './kit.mjs';

export async function runStops(browser, ctxA, seed, { signIn, password, shots }) {
  const A = await ctxA.newPage();
  A.on('pageerror', (e) => console.log(`[A pageerror] ${e}`));
  A.on('console', (m) => { if (m.type() === 'error') console.log(`[A console.error] ${m.text()}`); });
  const shot = (name, page = A) => page.screenshot({ path: `${shots}${name}.png`, fullPage: true });

  await signIn(A, seed.steward, password);
  await A.getByText('Untitled design').first().waitFor({ timeout: 30000 }).catch(() => undefined);
  await A.getByRole('button', { name: 'Northwind Networks' }).first().click();
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.getByRole('button', { name: 'Folders' }).first().click();
  const stop = A.getByTestId('folder-clash-stop').first();
  await stop.waitFor({ timeout: 20000 });
  await shot('s1-folder-rules');

  await stop.click();
  await A.waitForFunction(() => document.querySelector('[data-testid=folder-clash-stop]')?.checked === true, null, { timeout: 20000 });
  check('S1. Ann signs the hard stop on her top folder', await stop.isChecked());

  await A.getByTestId('folder-freezes-open').first().click();
  await A.getByTestId('folder-freezes').waitFor();
  await A.getByTestId('freeze-from').fill('2026-11-01T00:00');
  await A.getByTestId('freeze-to').fill('2026-12-31T23:00');
  await A.locator('[id$=-zone]').first().fill('Europe/London');
  await A.getByTestId('freeze-reason').fill('Year-end change freeze');
  await A.getByTestId('freeze-set').click();
  await A.getByTestId('folder-freeze').first().waitFor({ timeout: 20000 });
  const listed = await A.getByTestId('folder-freezes').innerText();
  check('S2. the freeze is signed and listed, in force, with its reason and zone', /In force/.test(listed) && /Year-end change freeze/.test(listed) && /Europe\/London/.test(listed), listed);
  await shot('s2-freeze-set');

  // The Harbour design's plan: held by the freeze, its window in the freeze.
  const openPlan = async () => {
    await A.getByRole('tab', { name: 'Designs' }).click();
    await A.waitForTimeout(500);
    await A.getByText(/Harbour/).first().click().catch(() => undefined);
    await A.locator('.drawing').waitFor({ timeout: 20000 }).catch(() => undefined);
    await A.getByRole('tab', { name: 'Diagram' }).first().click().catch(() => undefined);
    await A.waitForTimeout(3000);
    await A.getByText('edge-rt1', { exact: true }).first().click({ timeout: 15000 });
    await A.waitForTimeout(1500);
    await A.getByRole('button', { name: /^Details$/i }).first().click().catch(() => A.getByText('Details', { exact: true }).first().click());
    await A.waitForTimeout(1500);
    await A.getByRole('button', { name: /Move the uplinks on edge-rt1/ }).first().click({ timeout: 15000 });
    await A.getByTestId('plans-next').waitFor({ timeout: 20000 });
  };
  await openPlan();
  await A.getByTestId('plans-stop-why').waitFor({ timeout: 20000 });
  const why = await A.getByTestId('plans-stop-why').innerText();
  check('P1. the plan is held by the freeze in force, and says so', /change freeze is in force: Year-end change freeze/.test(why), why);
  check('P1. Start is off while it is held', await A.getByTestId('plans-start').isDisabled());
  const warn = await A.getByTestId('plans-freeze-warning').innerText().catch(() => '');
  check('P2. its window is said to fall in the freeze', /falls in a change freeze/.test(warn), warn);
  // Ann is a Steward, not a Maintenance tech: the emergency start is not hers to offer.
  check('P3. a Steward without the emergency start power is not offered one', (await A.getByTestId('plans-emergency').count()) === 0);
  await A.getByTestId('plans-approval').scrollIntoViewIfNeeded();
  await shot('p1-plan-held-by-freeze');

  // The Work tab marks the window.
  const home = async () => {
    await A.goto(new URL(A.url()).origin);
    await A.getByRole('button', { name: 'Northwind Networks' }).first().click({ timeout: 30000 });
  };
  await home();
  await A.getByRole('tab', { name: 'Work' }).last().click();
  await A.getByTestId('work-frozen').first().waitFor({ timeout: 30000 });
  check('W1. the Work tab marks the plan in the freeze', /In a change freeze: Year-end change freeze/.test(await A.getByTestId('work-frozen').first().innerText()));
  await shot('w1-work-frozen');

  // End the freeze: the clash with Harbour Clinic's order hold still holds the plan.
  await home();
  await A.getByRole('tab', { name: 'Steward' }).click();
  await A.getByRole('button', { name: 'Folders' }).first().click();
  await A.getByTestId('folder-freezes-open').first().click();
  await A.getByTestId('folder-freeze').first().getByRole('button', { name: 'End it' }).click();
  await A.getByTestId('folder-freeze').first().waitFor({ state: 'detached', timeout: 20000 });
  check('S3. ending the freeze takes it off the list', (await A.getByTestId('folder-freeze').count()) === 0);
  await openPlan();
  await A.getByTestId('plans-stop-why').waitFor({ timeout: 20000 });
  const clashWhy = await A.getByTestId('plans-stop-why').innerText();
  check('P4. with the freeze ended, the clash with the order holds it', /stops clashing work/.test(clashWhy), clashWhy);
  await A.getByTestId('plans-approval').scrollIntoViewIfNeeded();
  await shot('p2-plan-held-by-clash');

  // Dark.
  const storage = await ctxA.storageState();
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: 'dark', storageState: storage });
  const D = await ctx.newPage();
  await signIn(D, seed.steward, password).catch(() => undefined);
  await D.getByRole('button', { name: 'Northwind Networks' }).first().click({ timeout: 20000 }).catch(() => undefined);
  await D.getByRole('tab', { name: 'Steward' }).click();
  await D.getByRole('button', { name: 'Folders' }).first().click();
  await D.getByTestId('folder-freezes-open').first().click();
  await D.getByTestId('folder-freezes').waitFor();
  await shot('dark-folder-rules', D);
  await ctx.close();
}
