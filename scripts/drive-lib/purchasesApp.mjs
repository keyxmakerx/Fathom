// What the two Purchases drives share: a fresh database with a seed run against it, the real
// server started on it, and the few helpers over the Purchases screens.

import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createWriteStream, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { check, waitForHttp } from './kit.mjs';

export const DESK = { width: 1440, height: 1000 };
export const PHONE = { width: 390, height: 844 };
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const OPERATOR = 'operator@fathom.invalid';

export const sh = (cmd, args, opts = {}) => execFileSync(cmd, args, { encoding: 'utf8', ...opts });

/** Empties the database and forgets the two key files, so the seed makes new ones. */
export function emptyDatabase(migrateUrl, keys) {
  sh('psql', [migrateUrl, '-qc', 'DROP SCHEMA IF EXISTS vault CASCADE; DROP SCHEMA public CASCADE; CREATE SCHEMA public;']);
  for (const key of keys) rmSync(key, { force: true });
}

/** Runs a seed as a server test: `drive-lib/<name>.rs` copied under the crate for the run.
 * `replace` fills the `@@NAME@@` marks in it. */
export function runSeed({ root, name, replace = {}, env, migrateUrl, masterKey, chainKey, output }) {
  const from = join(root, 'scripts/drive-lib', `${name}.rs`);
  const to = join(root, 'crates/fathom-server/tests', `${name}.rs`);
  copyFileSync(from, to);
  let source = readFileSync(to, 'utf8');
  for (const [mark, value] of Object.entries(replace)) source = source.replaceAll(`@@${mark}@@`, value);
  writeFileSync(to, source);
  const all = { ...process.env };
  delete all.DATABASE_URL;
  Object.assign(all, {
    FATHOM_MIGRATE_DATABASE_URL: migrateUrl,
    FATHOM_MASTER_KEY: `file://${masterKey}`,
    FATHOM_CHAIN_KEY: `file://${chainKey}`,
    SEED_OUTPUT: output,
    ...env,
  });
  try {
    sh('cargo', ['test', '-p', 'fathom-server', '--locked', '--test', name, '--', '--nocapture'], { cwd: root, env: all, stdio: 'inherit' });
  } finally {
    rmSync(to, { force: true });
  }
}

/** Starts the built server on `port` and, unless this is a restart (`firstRun: false`), finishes first run. `env` is
 * added for both. Answers the process, to be stopped. */
export async function startServer({ root, serverBin, port, runtimeUrl, migrateUrl, masterKey, chainKey, log, started, env = {}, firstRun = true }) {
  const url = `http://127.0.0.1:${port}`;
  console.log('==> starting fathom-server on ' + url);
  const proc = spawn(serverBin, [], {
    cwd: root,
    env: {
      ...process.env,
      DATABASE_URL: runtimeUrl,
      FATHOM_MIGRATE_DATABASE_URL: migrateUrl,
      FATHOM_SCHEMA_ROOT: `${root}/schema`,
      FATHOM_CLIENT_ROOT: `${root}/client/dist`,
      FATHOM_MASTER_KEY: `file://${masterKey}`,
      FATHOM_CHAIN_KEY: `file://${chainKey}`,
      FATHOM_OPERATOR_NOTICE_ADDRESS: OPERATOR,
      FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
      FATHOM_BIND: `127.0.0.1:${port}`,
      ...env,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  started(proc);
  const out = createWriteStream(log, { flags: firstRun ? 'w' : 'a' });
  proc.stdout.pipe(out);
  proc.stderr.pipe(out);
  const health = await waitForHttp(`${url}/health`);
  check('the real fathom-server answers GET /health', health.status === 200);
  if (!firstRun) return;
  const exit = await new Promise((res) => {
    spawn('node', [`${root}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR, url], { stdio: 'inherit', env: { ...process.env, ...env } }).on('exit', res);
  });
  check('the operator finished first run', exit === 0, `exit ${exit}`);
  if (exit !== 0) throw new Error('first run did not complete');
}

export const field = (scope, label) => scope.locator('.org-field', { has: scope.page().locator('.org-field__label', { hasText: label }) }).first();
export const input = (scope, label) => field(scope, label).locator('input, select, textarea').first();
export const text = async (locator) => (await locator.innerText()).replace(/\s+/g, ' ');

export async function openPurchases(page) {
  await page.getByRole('tab', { name: 'Purchases' }).click();
  await page.getByTestId('purchase-list').locator('[data-testid=purchase-row], .empty-state').first().waitFor({ timeout: 15000 });
}

export async function openPurchase(page, name) {
  await page.getByTestId('purchase-row').filter({ hasText: name }).locator('button').first().click();
  await page.getByTestId('purchase-page').locator('.purchase__facts').waitFor({ timeout: 15000 });
}

/** The page, tall enough to hold all of what scrolls, then as it was. */
export async function tallShot(page, path, viewport) {
  await page.waitForTimeout(500);
  const height = await page.evaluate(() => {
    const over = (el) => (el ? el.scrollHeight - el.clientHeight : 0);
    const scrollers = ['.home__centre', '.home', '.inventory-place__main', '.inventory-place'].map((s) => over(document.querySelector(s)));
    return Math.max(...scrollers, over(document.documentElement), 0);
  });
  await page.setViewportSize({ width: viewport.width, height: viewport.height + Math.min(height, 2400) });
  await page.waitForTimeout(250);
  await page.screenshot({ path });
  await page.setViewportSize(viewport);
}

/** Home, from wherever the page is. A sole design opens itself at sign-in, which may still be on its way. */
export async function goHome(page) {
  const tabs = page.locator('.home-tabs');
  const brand = page.locator('.shell-bar__brand');
  await brand.or(tabs).first().waitFor({ timeout: 20000 });
  await page.waitForTimeout(1500);
  for (let go = 0; go < 4 && !(await tabs.isVisible()); go += 1) {
    await brand.click();
    await tabs.waitFor({ timeout: 5000 }).catch(() => {});
  }
  await tabs.waitFor({ timeout: 5000 });
}

/** The design's Inventory, Parts, On hand. */
export async function openOnHand(page) {
  const rail = page.locator('.inventory-place__rail');
  // A design still arriving can take the press with it.
  for (let go = 0; go < 4 && !(await rail.isVisible()); go += 1) {
    await page.locator('.shell-bar__tab', { hasText: 'Inventory' }).click({ timeout: 30000 });
    await rail.waitFor({ timeout: 5000 }).catch(() => {});
  }
  await rail.locator('button', { hasText: /^Parts/ }).first().click();
  await page.getByTestId('parts-switch').getByRole('button', { name: 'On hand' }).click();
  await page.getByTestId('stock-panel').waitFor({ timeout: 15000 });
}

/** One item added on the On hand panel. */
export async function addStock(page, { state, sort, model, count }) {
  await page.getByTestId('stock-add-open').click();
  const add = page.getByTestId('stock-add');
  await add.getByLabel('It is').selectOption(state);
  await add.locator('label.stock__field', { hasText: /^Sort/ }).locator('select').selectOption(sort);
  await add.getByLabel('Model or part no.').fill(model);
  await add.getByLabel('How many').fill(String(count));
  await add.getByRole('button', { name: 'Add to stock' }).click();
  await add.waitFor({ state: 'detached', timeout: 15000 });
}
