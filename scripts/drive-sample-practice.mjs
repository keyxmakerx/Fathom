// UI review r1, package 4 (sign-off ui-r1-sample A, H7, Admin), driven end to end in a real browser against the real
// server and built client: `node scripts/drive-sample-practice.mjs`. From a fresh install: one person with a real
// organisation presses Open sample and it opens in their Practice space, never the organisation; a second press
// reopens the same copy; Start again sits in the design's name menu; the bar's letters are the same on Home and on the
// canvas; Admin names people instead of ids, offers an account picker, and its Activity takes the page's width.
// Screenshots land in FATHOM_SHOTS. Builds neither; kills the server by PORT, never by name.

import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, writeFileSync, existsSync, rmSync, copyFileSync, chmodSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, URL } from 'node:url';
import { migrateUrl, runtimeUrl, superuserUrl } from './drive-lib/db.mjs';
import { applyDriveCpuThrottle } from './drive-lib/cpuThrottle.mjs';
import { base32Decode, totpCode } from './drive-lib/kit.mjs';

const ROOT = process.env.FATHOM_ROOT ?? fileURLToPath(new URL('..', import.meta.url));
// `CARGO_TARGET_DIR` is shared across worktrees in this project (NEXT.md
// ground rule 3), so the binary is not always under ./target.
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? join(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? join(TARGET_DIR, 'debug', 'fathom-server');
const PORT = 18197;
const SERVER_URL = `http://127.0.0.1:${PORT}`;
const DB_NAME = 'fathom_place_samplepractice';
const RUNTIME_URL = runtimeUrl(DB_NAME);
const MIGRATE_URL = migrateUrl(DB_NAME);
const CHROME = process.env.PW_CHROMIUM ?? '/opt/pw-browsers/chromium';
const PLAYWRIGHT = process.env.PW_PLAYWRIGHT ?? '/opt/node22/lib/node_modules/playwright/index.mjs';
const ADDRESS = 'owner@fathom.invalid';
// The length and shape ADR-0055 decision 10 requires, and the CI script's own.
const CREDENTIAL = 'harbour-lantern-copper-nine';
const SHOTS = `${process.env.FATHOM_SHOTS ?? join(tmpdir(), 'fathom-shots')}/`;
mkdirSync(SHOTS, { recursive: true });

const work = mkdtempSync(join(tmpdir(), 'fathom-samplepractice-'));
const MASTER_KEY_PATH = join(work, 'master.key');
const CHAIN_KEY_PATH = join(work, 'chain.key');
// The setup password the server is started with (ADR-0057), typed on the
// Welcome screen; not on `common-passwords.txt`'s eight-character floor.
const SETUP_PASSWORD = 'amber-kestrel-harbour-4471';

let failures = 0;
function check(what, ok, detail = '') {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}${detail ? ' — ' + detail : ''}`);
  if (!ok) failures += 1;
}

function sh(cmd, args, options = {}) {
  const r = spawnSync(cmd, args, { encoding: 'utf8', ...options });
  if (r.status !== 0 && !options.allowFailure) {
    throw new Error(`${cmd} ${args.join(' ')} failed:\n${r.stdout ?? ''}${r.stderr ?? ''}`);
  }
  return r;
}

function psql(sql, { allowFailure = false } = {}) {
  return sh('psql', ['-d', superuserUrl('postgres'), '-qc', sql], { allowFailure });
}

async function waitForHttp(url, attempts = 100) {
  for (let i = 0; i < attempts; i += 1) {
    try {
      return await fetch(url);
    } catch {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  throw new Error(`${url} never answered`);
}

let serverProc = null;
function stopServer() {
  // By PORT, never by process name: another agent's `cargo` or `node` must
  // not be caught by this.
  sh('fuser', ['-k', `${PORT}/tcp`], { allowFailure: true });
  if (serverProc) serverProc.kill('SIGTERM');
}

// --- the authenticator app, in Node (RFC 6238, as credentials.rs) ----------
// Verbatim from `scripts/drive-csp.mjs`.

const currentStep = () => Math.floor(Date.now() / 1000 / 30);

/** A code for a step this run has not spent yet: a code is accepted once. */
async function freshCode(secret, spentSteps) {
  for (;;) {
    const step = currentStep();
    if (!spentSteps.has(step)) {
      spentSteps.add(step);
      return totpCode(secret, step);
    }
    await new Promise((r) => setTimeout(r, 1000));
  }
}

async function main() {
  const dist = join(ROOT, 'client', 'dist', 'index.html');
  if (!existsSync(dist)) {
    throw new Error(`no built client at ${dist}. Run: cd client && npm ci --ignore-scripts && npm run build`);
  }
  if (!existsSync(SERVER_BIN)) {
    throw new Error(`no server binary at ${SERVER_BIN}. Run: cargo build -p fathom-server`);
  }

  // `TARGET_DIR` is shared; a concurrent build elsewhere could overwrite
  // this binary mid-run. Copied once, to a path only this run touches.
  const commit = sh('git', ['rev-parse', 'HEAD'], { cwd: ROOT }).stdout.trim();
  const dirty = sh('git', ['status', '--porcelain'], { cwd: ROOT }).stdout.trim().length > 0;
  console.log(`==> server binary is from commit ${commit}${dirty ? ' (plus uncommitted changes)' : ''}`);
  const privateServerBin = join(work, 'fathom-server');
  copyFileSync(SERVER_BIN, privateServerBin);
  chmodSync(privateServerBin, 0o755);

  console.log(`==> database ${DB_NAME}`);
  psql(`DROP DATABASE IF EXISTS ${DB_NAME} WITH (FORCE);`, { allowFailure: true });
  psql(`CREATE DATABASE ${DB_NAME} OWNER fathom_test;`);

  writeFileSync(MASTER_KEY_PATH, Buffer.alloc(32, 13), { mode: 0o600 });
  writeFileSync(CHAIN_KEY_PATH, Buffer.alloc(32, 17), { mode: 0o600 });

  console.log(`==> starting fathom-server on ${SERVER_URL} with the built client behind it`);
  const env = { ...process.env };
  delete env.DATABASE_URL;
  serverProc = spawn(privateServerBin, [], {
    cwd: ROOT,
    env: {
      ...env,
      DATABASE_URL: RUNTIME_URL,
      FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL,
      FATHOM_SCHEMA_ROOT: `${ROOT}/schema`,
      FATHOM_MASTER_KEY: `file://${MASTER_KEY_PATH}`,
      FATHOM_CHAIN_KEY: `file://${CHAIN_KEY_PATH}`,
      FATHOM_OPERATOR_NOTICE_ADDRESS: ADDRESS,
      FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
      FATHOM_CLIENT_ROOT: `${ROOT}/client/dist`,
      FATHOM_BIND: `127.0.0.1:${PORT}`,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let serverLog = '';
  serverProc.stdout.on('data', (d) => { serverLog += d.toString(); });
  serverProc.stderr.on('data', (d) => { serverLog += d.toString(); });

  try {
    const health = await waitForHttp(`${SERVER_URL}/health`);
    check('the real fathom-server answers GET /health', health.status === 200, String(health.status));
  } catch (error) {
    console.log(serverLog.slice(-4000));
    throw error;
  }

  const { chromium } = await import(PLAYWRIGHT);
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const tab = await context.newPage();
  await applyDriveCpuThrottle(tab);
  tab.on('console', (m) => { if (m.type() === 'error') console.log('[console error] ' + m.text()); });
  tab.on('pageerror', (e) => console.log('[pageerror] ' + e));

  try {
    await runDrive(tab);
  } catch (error) {
    console.log(serverLog.slice(-6000));
    throw error;
  } finally {
    await browser.close();
  }
}

const ULID = /\b[0-9A-HJKMNP-TV-Z]{26}\b/;

async function shot(tab, name, clip) {
  await tab.screenshot({ path: `${SHOTS}${name}.png`, ...(clip ? { clip } : {}) });
}

/** Admin's verification code, wherever the prompt shows; true when one was asked for. */
async function answerCode(tab, secret, spent) {
  const field = tab.locator('#console-verification-code');
  if ((await field.count()) === 0 || !(await field.first().isVisible())) return false;
  await field.first().fill(await freshCode(secret, spent));
  await field.first().press('Enter');
  await tab.waitForTimeout(2000);
  return true;
}

async function barLetters(tab) {
  return (await tab.locator('.shell-account').first().innerText()).trim().slice(0, 2);
}

async function backHome(tab) {
  await tab.locator('.shell-bar__brand').first().click();
  await tab.waitForSelector('.home', { timeout: 20000 });
  await tab.waitForTimeout(1200);
}

async function openSample(tab, secret, spent) {
  await tab.getByRole('button', { name: 'Open sample' }).click();
  await Promise.race([
    tab.locator('.drawing').waitFor({ timeout: 30000 }),
    tab.locator('#console-verification-code').first().waitFor({ timeout: 30000 }),
  ]);
  if ((await tab.locator('.drawing').count()) === 0 && (await answerCode(tab, secret, spent))) {
    await tab.getByRole('button', { name: 'Open sample' }).click();
  }
  await tab.locator('.drawing').waitFor({ timeout: 30000 });
  await tab.waitForTimeout(2000);
}

async function designNamesIn(tab, orgName, practice) {
  const row = practice
    ? tab.locator('.home__org-list').last().getByText(orgName, { exact: true })
    : tab.locator('.home__org-list').first().getByText(orgName, { exact: true });
  await row.first().click();
  await tab.waitForTimeout(1500);
  return (await tab.locator('.home__main, .home').first().innerText()).split('\n').map((l) => l.trim());
}

async function runDrive(tab) {
  await tab.bringToFront();

  // 1. First run, as drive-own-network.
  await tab.goto(`${SERVER_URL}/`, { waitUntil: 'networkidle' });
  await tab.waitForSelector('#firstrun-token', { timeout: 15000 });
  await tab.fill('#firstrun-token', SETUP_PASSWORD);
  await tab.click('form.signin__card button[type=submit]');
  await tab.waitForSelector('#firstrun-password', { timeout: 20000 });
  await tab.fill('#firstrun-password', CREDENTIAL);
  await tab.fill('#firstrun-password-again', CREDENTIAL);
  await tab.click('form.signin__card button[type=submit]');
  await tab.waitForSelector('.signin__section', { timeout: 25000 });
  if ((await tab.locator('[data-testid="totp-secret"]').count()) === 0) {
    await tab.click('.signin__section button.signin__submit');
  }
  await tab.waitForSelector('[data-testid="totp-secret"]', { timeout: 20000 });
  const spent = new Set();
  const secret = base32Decode((await tab.locator('[data-testid="totp-secret"]').innerText()).trim());
  await tab.fill('#account-code', await freshCode(secret, spent));
  await tab.click('form.signin__section:has(#account-code) button[type=submit]');
  await tab.waitForSelector('.authenticator__codes', { timeout: 25000 });
  await tab.locator('[role="checkbox"]').click();
  await tab.locator('.signin__section:has(.authenticator__codes) button.signin__submit').click();
  await tab.waitForSelector('#firstrun-code', { timeout: 20000 });
  await tab.fill('#firstrun-code', await freshCode(secret, spent));
  await tab.click('form.signin__card button[type=submit]');
  await tab.waitForSelector('.home', { timeout: 30000 });
  await tab.waitForTimeout(1500);
  check('1. first run landed on Home', (await tab.locator('.home').count()) === 1);

  // 2. H7: one set of letters. owner@fathom.invalid's name starts as the address, which the server reads as OF.
  const homeLetters = await barLetters(tab);
  check('2. Home: the bar says OF, the server\'s letters for this name', homeLetters === 'OF', homeLetters);
  const accountBox = await tab.locator('.shell-account').first().boundingBox();
  if (accountBox) await shot(tab, 'p4-initials-home', { x: accountBox.x - 60, y: 0, width: 120, height: accountBox.y + accountBox.height + 8 });

  // A real organisation of their own, as drive-own-network.
  const card = tab.locator('[data-testid="own-network"]');
  await tab.fill('#own-network-name', 'Home network');
  await card.getByRole('button', { name: 'Start drawing' }).click();
  await tab.waitForSelector('[data-testid="own-network-recovery-key"]', { timeout: 20000 });
  await card.locator('[role="checkbox"]').click();
  await card.getByRole('button', { name: 'Continue' }).click();
  await Promise.race([
    tab.locator('.drawing').waitFor({ timeout: 30000 }),
    tab.locator('[data-testid="own-network"] #console-verification-code').waitFor({ timeout: 30000 }),
  ]);
  if ((await tab.locator('.drawing').count()) === 0) {
    await answerCode(tab, secret, spent);
    await tab.locator('[data-testid="own-network"]').getByRole('button', { name: 'Continue' }).click();
  }
  await tab.locator('.drawing').waitFor({ timeout: 30000 });
  await tab.waitForTimeout(2500);
  const canvasLetters = await barLetters(tab);
  check('2. the canvas shows the same letters as Home', canvasLetters === homeLetters, `${homeLetters} / ${canvasLetters}`);

  // 3. ui-r1-sample A: with the real organisation selected, Open sample opens in the Practice space.
  await backHome(tab);
  const sampleCard = tab.locator('.home-sample');
  check('3. Home offers the sample beside a real organisation', (await sampleCard.count()) === 1);
  check('3. the card says it opens in the Practice space', /Practice space/.test(await sampleCard.innerText()), (await sampleCard.innerText()).slice(0, 200).replace(/\n/g, ' '));
  const cardBox = await sampleCard.boundingBox();
  if (cardBox) await shot(tab, 'p4-sample-card', { x: cardBox.x - 8, y: cardBox.y - 8, width: cardBox.width + 16, height: cardBox.height + 16 });
  await openSample(tab, secret, spent);
  const bar1 = await tab.locator('.shell-bar__path').innerText();
  check('3. the sample opened', /Sample home lab/i.test(bar1), bar1.replace(/\n/g, ' '));
  check('3. it opened in the Practice space, not Home network', !/Home network/.test(bar1), bar1.replace(/\n/g, ' '));
  await shot(tab, 'p4-sample-opened');

  // 4. The real organisation holds no sample; the Practice space holds one.
  await backHome(tab);
  const realLines = await designNamesIn(tab, 'Home network', false);
  check('4. Home network holds no sample', !realLines.some((l) => l.startsWith('Sample home lab')), realLines.filter((l) => /Sample/.test(l)).join(' | '));
  const practiceName = (await tab.locator('.home__org-list').last().locator('.home__org-row').first().innerText()).trim();
  const practiceLines = await designNamesIn(tab, practiceName, true);
  // The site row says how many designs the space holds ("1 design"); Recent repeats names, so names are not counted.
  const count = (lines) => Number((lines.find((l) => /^\d+ designs?$/.test(l)) ?? '0').split(' ')[0]);
  const copies1 = count(practiceLines);
  check('4. the Practice space holds the sample, once', copies1 === 1 && practiceLines.some((l) => l.startsWith('Sample home lab')), `${copies1} design(s)`);

  // 5. A second press, from the real organisation again, reopens the same copy.
  await tab.locator('.home__org-list').first().getByText('Home network', { exact: true }).first().click();
  await tab.waitForTimeout(1200);
  await openSample(tab, secret, spent);
  await backHome(tab);
  const practiceLines2 = await designNamesIn(tab, practiceName, true);
  const copies2 = count(practiceLines2);
  check('5. a second Open sample made no second copy', copies2 === copies1, `${copies1} then ${copies2}`);
  await shot(tab, 'p4-practice-one-copy');

  // 6. Start again is in the design's name menu.
  await tab.getByRole('button', { name: 'Open sample' }).click();
  await tab.locator('.drawing').waitFor({ timeout: 30000 });
  await tab.waitForTimeout(1500);
  await tab.locator('.shell-bar__path-caret').last().click();
  const again = tab.locator('[data-testid="shell-start-again"]');
  check('6. the design name menu offers Start again on the sample', (await again.count()) === 1);
  await again.click();
  await tab.waitForTimeout(300);
  const menu = tab.locator('.sample-chip__confirm');
  const menuBox = await menu.boundingBox();
  if (menuBox) await shot(tab, 'p4-start-again', { x: Math.max(0, menuBox.x - 220), y: 0, width: menuBox.width + 440, height: menuBox.y + menuBox.height + 16 });
  await tab.locator('[data-testid="shell-start-again-confirm"]').click();
  await tab.waitForTimeout(1500);
  check('6. Start again closed its menu without an error', (await tab.locator('.sample-chip__error').count()) === 0 && (await menu.count()) === 0);
  await tab.locator('[data-testid="sample-chip"]').click();
  await tab.waitForTimeout(300);
  check('6. the Sample chip points to Start again, and resets nothing itself', (await tab.locator('[data-testid="sample-reset"]').count()) === 0 && /Start again/.test(await tab.locator('.sample-chip').innerText()));
  await tab.keyboard.press('Escape');

  // 7. Admin.
  await backHome(tab);
  await tab.click('[data-testid="console-entry"]');
  await Promise.race([
    tab.locator('.console__section').waitFor({ timeout: 25000 }),
    tab.locator('[data-testid="console-code-prompt"]').waitFor({ timeout: 25000 }),
  ]);
  if ((await tab.locator('.console__section').count()) === 0) {
    await answerCode(tab, secret, spent);
    await tab.locator('.console__section').waitFor({ timeout: 25000 });
  }
  await tab.waitForTimeout(1500);
  // Admin opens on Health (ADR-0108); the forms below are under Accounts.
  await tab.click('[data-testid="console-tab-accounts"]');
  const who = await tab.locator('.console__who').innerText();
  check('7. Admin says who is signed in by name or address, not an id', !ULID.test(who) && who.includes(ADDRESS), who.replace(/\n/g, ' '));
  const banner = tab.locator('.console-banner');
  if ((await banner.count()) > 0) {
    const cls = (await banner.getAttribute('class')) ?? '';
    check('7. the notices are never danger red for a warning', !cls.includes('console-banner--danger'), cls);
  }
  check('7. Accounts: the invitation sentence says Admin does not mail it', /does not send it by\s+mail/.test(await tab.locator('.console__section').innerText()));
  const picker = tab.locator('select#console-reissue-id');
  check('7. Accounts: a picker of accounts, not a typed id', (await picker.count()) === 1);
  const options = await picker.locator('option').allInnerTexts();
  check('7. the picker lists this account by name and address', options.some((o) => o.includes(ADDRESS)), options.join(' | '));
  await shot(tab, 'p4-admin-accounts');
  await tab.locator('.console__who').screenshot({ path: `${SHOTS}p4-admin-who.png` });
  await tab.locator('.console-banner').screenshot({ path: `${SHOTS}p4-admin-notices.png` }).catch(() => {});
  await picker.selectOption({ index: 1 });
  await tab.locator('form.console__form:has(#console-reissue-id)').screenshot({ path: `${SHOTS}p4-admin-picker.png` });

  await tab.click('[data-testid="console-tab-history"]');
  await tab.locator('[data-testid="activity-table"]').waitFor({ timeout: 15000 });
  await tab.waitForTimeout(800);
  const widths = await tab.evaluate(() => {
    const t = document.querySelector('[data-testid="activity-table"]');
    const s = t?.closest('.console__section');
    return { table: t?.getBoundingClientRect().width ?? 0, section: s?.getBoundingClientRect().width ?? 1 };
  });
  check('7. Activity takes the page\'s width', widths.table >= widths.section * 0.95, `${Math.round(widths.table)} of ${Math.round(widths.section)}`);
  const whoCells = await tab.locator('[data-testid="activity-table"] tbody tr td:nth-child(3)').allInnerTexts();
  check('7. Activity\'s Who column shows no raw ids', whoCells.every((c) => !ULID.test(c)), whoCells.filter((c) => ULID.test(c)).slice(0, 3).join(' | '));
  check('7. a server admin\'s acts are marked so', whoCells.some((c) => /Server admin/.test(c)));
  const whatCells = await tab.locator('[data-testid="activity-table"] tbody tr td:nth-child(2)').allInnerTexts();
  check('7. events read in plain words: no "operator", no snake case', whatCells.every((c) => !/operator|_/.test(c)), whatCells.filter((c) => /operator|_/.test(c)).slice(0, 3).join(' | '));
  const dateLines = await tab.evaluate(() => {
    const td = document.querySelector('[data-testid="activity-table"] tbody td.console__when');
    if (!td) return 0;
    return Math.round(td.getBoundingClientRect().height / parseFloat(getComputedStyle(td).lineHeight || '20'));
  });
  check('7. a date sits on one line', dateLines <= 1, `${dateLines} lines`);
  await shot(tab, 'p4-admin-activity');
  await tab.locator('.console__activity').screenshot({ path: `${SHOTS}p4-admin-activity-table.png` });

  // 8. The same in dark.
  await tab.evaluate(() => document.documentElement.setAttribute('data-theme', 'dark'));
  await tab.waitForTimeout(400);
  await shot(tab, 'p4-admin-activity-dark');
  await tab.locator('.console__activity').screenshot({ path: `${SHOTS}p4-admin-activity-table-dark.png` });
  await tab.click('[data-testid="console-tab-accounts"]');
  await tab.waitForTimeout(400);
  await shot(tab, 'p4-admin-accounts-dark');
  await tab.locator('form.console__form:has(#console-reissue-id)').screenshot({ path: `${SHOTS}p4-admin-picker-dark.png` });
  await tab.locator('.console-banner').screenshot({ path: `${SHOTS}p4-admin-notices-dark.png` }).catch(() => {});
  await tab.click('[data-testid="home-designs"]');
  await tab.waitForTimeout(1200);
  const darkCard = await tab.locator('.home-sample').boundingBox();
  if (darkCard) await shot(tab, 'p4-sample-card-dark', { x: darkCard.x - 8, y: darkCard.y - 8, width: darkCard.width + 16, height: darkCard.height + 16 });
  await tab.evaluate(() => document.documentElement.removeAttribute('data-theme'));

  // 9. A phone.
  await tab.setViewportSize({ width: 390, height: 844 });
  await tab.waitForTimeout(1200);
  await shot(tab, 'p4-home-phone');
  check('9. the phone keeps the same letters', (await barLetters(tab)) === homeLetters || (await tab.locator('.shell-account').count()) === 0);
}

try {
  await main();
} catch (error) {
  failures += 1;
  console.error(error);
} finally {
  stopServer();
  psql(`DROP DATABASE IF EXISTS ${DB_NAME} WITH (FORCE);`, { allowFailure: true });
  rmSync(work, { recursive: true, force: true });
}

console.log(failures === 0 ? '\nALL CHECKS PASSED' : `\n${failures} CHECK(S) FAILED`);
process.exit(failures === 0 ? 0 : 1);
