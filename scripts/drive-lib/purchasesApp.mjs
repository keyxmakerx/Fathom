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

/** Starts the built server on `port` and finishes first run. Answers the process, to be stopped. */
export async function startServer({ root, serverBin, port, runtimeUrl, migrateUrl, masterKey, chainKey, log, started }) {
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
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  started(proc);
  const out = createWriteStream(log);
  proc.stdout.pipe(out);
  proc.stderr.pipe(out);
  const health = await waitForHttp(`${url}/health`);
  check('the real fathom-server answers GET /health', health.status === 200);
  const firstRun = await new Promise((res) => {
    spawn('node', [`${root}/scripts/ci/first-operator-signin.mjs`, SETUP_PASSWORD, OPERATOR, url], { stdio: 'inherit' }).on('exit', res);
  });
  check('the operator finished first run', firstRun === 0, `exit ${firstRun}`);
  if (firstRun !== 0) throw new Error('first run did not complete');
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
