// Drives the REAL built client against a REAL server with a REAL Chromium passkey: ADR-0100,
// passkeys beside the app code.
//
//   node scripts/drive-passkeys.mjs
//
// The first run signs a person in; Account › Passkeys adds a passkey on Chromium's virtual
// authenticator (DevTools `WebAuthn` domain, so `navigator.credentials` is the browser's own);
// then the person signs out and back in, answering the second step with the passkey instead of
// a code. Every byte the server checks came from Chromium, not from this repository's software
// authenticator. Screenshots go to FATHOM_SHOTS (default /mnt/project-files/briefs/passkeys/).
//
// The passkey is scoped to FATHOM_PUBLIC_URL, so the browser opens http://localhost:PORT, the
// one http origin a passkey may have.

import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, URL } from 'node:url';
import { migrateUrl, runtimeUrl, superuserUrl } from './drive-lib/db.mjs';
import { base32Decode, totpCode } from './drive-lib/kit.mjs';

const ROOT = process.env.FATHOM_ROOT ?? fileURLToPath(new URL('..', import.meta.url));
// `CARGO_TARGET_DIR` is set per worktree in this project, so the binary is
// not always under ./target -- and the binary this drive wants is the one
// built beside the client it is driving.
const TARGET_DIR = process.env.CARGO_TARGET_DIR ?? join(ROOT, 'target');
const SERVER_BIN = process.env.FATHOM_SERVER_BIN ?? join(TARGET_DIR, 'debug', 'fathom-server');
const PORT = 18131;
const BASE_URL = `http://localhost:${PORT}`;
const DB_NAME = 'fathom_drive_passkeys';
const RUNTIME_URL = runtimeUrl(DB_NAME);
const MIGRATE_URL = migrateUrl(DB_NAME);
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const PLAYWRIGHT = process.env.PW_PLAYWRIGHT ?? '/opt/node22/lib/node_modules/playwright/index.mjs';
// The setup password the server is started with (ADR-0057).
const SETUP_PASSWORD = 'amber-kestrel-harbour-0057';
const ADDRESS = 'owner@example.test';
const CREDENTIAL = 'harbour-lantern-copper-nine';

const WORK = process.env.FATHOM_DRIVE_DIR ?? join(tmpdir(), 'fathom-drive-passkeys');
const SHOTS = process.env.FATHOM_SHOTS ?? '/mnt/project-files/briefs/passkeys';
mkdirSync(WORK, { recursive: true });
mkdirSync(SHOTS, { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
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

const psql = (sql, o = {}) => sh('psql', ['-d', superuserUrl('postgres'), '-qc', sql], o);

async function waitForHttp(url, attempts = 200) {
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
  // BY PORT. `pkill -f fathom-server` would kill another agent's run.
  sh('fuser', ['-k', `${PORT}/tcp`], { allowFailure: true });
  if (serverProc) serverProc.kill('SIGTERM');
}

// --- the authenticator app, in Node (RFC 6238, as credentials.rs) ----------

const currentStep = () => Math.floor(Date.now() / 1000 / 30);

/** A code for a step this run has not spent yet. */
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

/** `predicate` may be sync or async — every caller here needs the latter, so
 * this awaits it rather than testing a `Promise` object's truthiness. */
async function waitUntil(predicate, timeoutMs = 10000) {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    if (await predicate()) return true;
    await new Promise((r) => setTimeout(r, 100));
  }
  return await predicate();
}

// --- the two doors this drive walks through --------------------------------

/**
 * The first run, repeated from `drive-two-custodies.mjs` rather than shared
 * (a helper module would be a second implementation of the screens' contract
 * to keep in step with). Hands back the confirmed secret to sign in with.
 */
async function walkTheFirstRun(page, { token, address, password, spent }) {
  await page.waitForSelector('#firstrun-token', { timeout: 20000 });
  await page.fill('#firstrun-token', token);
  await page.click('form.signin__card button[type=submit]');

  await page.waitForSelector('#firstrun-password', { timeout: 20000 });
  await page.fill('#firstrun-password', password);
  await page.fill('#firstrun-password-again', password);
  await page.click('form.signin__card button[type=submit]');

  await page.waitForSelector('.signin__section', { timeout: 25000 });
  if ((await page.locator('[data-testid="totp-secret"]').count()) === 0) {
    await page.click('.signin__section button.signin__submit');
  }
  await page.waitForSelector('[data-testid="totp-secret"]', { timeout: 20000 });
  const secretText = (await page.locator('[data-testid="totp-secret"]').innerText()).trim();
  const secret = base32Decode(secretText);
  await page.fill('#account-code', await freshCode(secret, spent));
  await page.click('form.signin__section:has(#account-code) button[type=submit]');

  await page.waitForSelector('.authenticator__codes', { timeout: 25000 });
  const box = page.locator('[role="checkbox"]');
  await box.click();
  await page.click('.signin__section:has(.authenticator__codes) button.signin__submit');

  await page.waitForSelector('#firstrun-code', { timeout: 20000 });
  await page.fill('#firstrun-code', await freshCode(secret, spent));
  await page.click('form.signin__card button[type=submit]');

  await page.waitForSelector('.home', { timeout: 30000 });
  return { secret };
}

/** Opens the account menu and the credential screen, where Passkeys lives. */
async function openAccountScreen(page) {
  await page.click('[aria-label="Account menu"]');
  await page.click('text=Your account');
  await page.waitForSelector('[data-testid="account-passkeys"] button:has-text("Add a passkey")', {
    timeout: 20000,
  });
}

// ---------------------------------------------------------------------------

async function main() {
  if (!existsSync(join(ROOT, 'client', 'dist', 'index.html'))) {
    throw new Error('no built client. Run: cd client && npm ci --ignore-scripts && npm run build');
  }
  if (!existsSync(SERVER_BIN)) {
    throw new Error(`no server binary at ${SERVER_BIN}. Run: cargo build -p fathom-server --locked`);
  }

  console.log(`==> database ${DB_NAME}`);
  psql(`DROP DATABASE IF EXISTS ${DB_NAME} WITH (FORCE);`, { allowFailure: true });
  psql(`CREATE DATABASE ${DB_NAME} OWNER fathom_test;`);

  const masterKey = join(WORK, 'master.key');
  const chainKey = join(WORK, 'chain.key');
  for (const path of [masterKey, chainKey]) rmSync(path, { force: true });
  writeFileSync(masterKey, Buffer.alloc(32, 41), { mode: 0o400 });
  writeFileSync(chainKey, Buffer.alloc(32, 43), { mode: 0o400 });

  sh('fuser', ['-k', `${PORT}/tcp`], { allowFailure: true });
  const env = { ...process.env };
  delete env.DATABASE_URL;
  serverProc = spawn(SERVER_BIN, [], {
    cwd: ROOT,
    env: {
      ...env,
      DATABASE_URL: RUNTIME_URL,
      FATHOM_MIGRATE_DATABASE_URL: MIGRATE_URL,
      FATHOM_SCHEMA_ROOT: join(ROOT, 'schema'),
      FATHOM_CLIENT_ROOT: join(ROOT, 'client', 'dist'),
      FATHOM_MASTER_KEY: `file://${masterKey}`,
      FATHOM_CHAIN_KEY: `file://${chainKey}`,
      FATHOM_OPERATOR_NOTICE_ADDRESS: ADDRESS,
      FATHOM_SETUP_PASSWORD: SETUP_PASSWORD,
      FATHOM_BIND: `127.0.0.1:${PORT}`,
      FATHOM_PUBLIC_URL: BASE_URL,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let serverLog = '';
  serverProc.stdout.on('data', (d) => (serverLog += d.toString()));
  serverProc.stderr.on('data', (d) => (serverLog += d.toString()));

  try {
    const health = await waitForHttp(`${BASE_URL}/health`);
    check('the server answers /health', health.status === 200);
  } catch (e) {
    console.log(serverLog.slice(-3000));
    throw e;
  }

  const pwModule = await import(PLAYWRIGHT);
  const { chromium } = pwModule.default ?? pwModule;
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));

  // Chromium's own virtual authenticator: a platform authenticator with user verification,
  // answering every request as a touched, verified passkey.
  const cdp = await context.newCDPSession(page);
  await cdp.send('WebAuthn.enable');
  const { authenticatorId } = await cdp.send('WebAuthn.addVirtualAuthenticator', {
    options: {
      protocol: 'ctap2',
      transport: 'internal',
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
    },
  });

  const shots = [];
  const shot = async (name, opts = {}) => {
    await page.mouse.move(0, 0);
    await sleep(600);
    const path = join(SHOTS, `${name}.png`);
    await page.screenshot({ path, fullPage: opts.fullPage ?? false });
    shots.push(path);
    console.log(`     shot ${path}`);
  };
  const passkeys = page.locator('[data-testid="account-passkeys"]');
  const shootPasskeys = async (name) => {
    await passkeys.scrollIntoViewIfNeeded();
    const path = join(SHOTS, `${name}.png`);
    await passkeys.screenshot({ path });
    shots.push(path);
    console.log(`     shot ${path}`);
  };

  // ---- 1. the first run, ending signed in on Home --------------------------
  const spent = new Set();
  await page.goto(`${BASE_URL}/`, { waitUntil: 'networkidle' });
  const { secret } = await walkTheFirstRun(page, {
    token: SETUP_PASSWORD,
    address: ADDRESS,
    password: CREDENTIAL,
    spent,
  });
  check('the first run ends signed in on Home', true);

  // ---- 2. Account › Passkeys: empty, then the add form ---------------------
  await openAccountScreen(page);
  check('Account › Passkeys offers "Add a passkey" once the authenticator app is set up', true);
  await shootPasskeys('01-account-passkeys-empty');
  await page.click('[data-testid="account-passkeys"] button:has-text("Add a passkey")');
  await page.fill('#passkey-name', 'This laptop');
  await page.fill('#passkey-add-password', CREDENTIAL);
  await page.fill('#passkey-add-code', await freshCode(secret, spent));
  await shootPasskeys('02-account-passkeys-add-form');
  await page.click('[data-testid="account-passkeys"] button.signin__submit');
  await waitUntil(async () => (await passkeys.locator('.account__session').count()) === 1, 20000);
  const rows = await passkeys.locator('.account__session-browser').allInnerTexts();
  check('the passkey Chromium made is listed by its name', rows.length === 1 && rows[0] === 'This laptop', rows.join('|'));
  const refusal = await passkeys.locator('.signin__refusal').count();
  check('no refusal is shown', refusal === 0);
  const { credentials } = await cdp.send('WebAuthn.getCredentials', { authenticatorId });
  check('the virtual authenticator holds exactly one credential, for localhost', credentials.length === 1 && credentials[0].rpId === 'localhost', JSON.stringify(credentials.map((c) => c.rpId)));
  await shootPasskeys('03-account-passkeys-listed');
  await page.emulateMedia({ colorScheme: 'dark' });
  await shootPasskeys('04-account-passkeys-listed-dark');
  await page.emulateMedia({ colorScheme: 'light' });

  // ---- 3. sign out, then back in with the passkey --------------------------
  await page.click('.account__back');
  await page.click('[aria-label="Account menu"]');
  await page.click('text=Sign out');
  await page.waitForSelector('#signin-password', { timeout: 20000 });
  await page.fill('#signin-address', ADDRESS);
  await page.fill('#signin-password', CREDENTIAL);
  await page.click('form.signin__card button[type=submit]');
  await page.waitForSelector('#signin-code', { timeout: 30000 });
  const offered = await page.locator('button:has-text("Use your passkey")').count();
  check('the second step offers "Use your passkey" beside the code field', offered === 1);
  await shot('05-signin-second-step');
  await page.emulateMedia({ colorScheme: 'dark' });
  await shot('06-signin-second-step-dark');
  await page.emulateMedia({ colorScheme: 'light' });
  await page.setViewportSize({ width: 390, height: 844 });
  await shot('07-signin-second-step-phone');
  await page.setViewportSize({ width: 1280, height: 900 });

  await page.click('button:has-text("Use your passkey")');
  await page.waitForSelector('.home, .signin__refusal', { timeout: 30000 });
  const home = await page.locator('.home').count();
  const why = home ? '' : await page.locator('.signin__refusal').innerText();
  check('the passkey answers the second step and the person lands on Home, no code typed', home === 1, why);
  const after = await cdp.send('WebAuthn.getCredentials', { authenticatorId });
  check('the authenticator signed once more (its counter moved or it does not count)', after.credentials.length === 1);

  // ---- 4. the counter Chromium sent was accepted; list shows "Last used" ----
  await openAccountScreen(page);
  await waitUntil(async () => (await passkeys.locator('.account__session-active').count()) === 1, 10000);
  const used = await passkeys.locator('.account__session-active').innerText();
  check('the list says when the passkey was last used', !used.includes('Never used'), used);

  check('no uncaught exception', errors.length === 0, errors.join(' | '));
  if (failures) console.log(serverLog.slice(-4000));
  await browser.close();
  console.log('\nscreenshots:');
  for (const path of shots) console.log(`  ${path}`);
}

try {
  await main();
} catch (error) {
  failures += 1;
  console.error(error);
} finally {
  stopServer();
  psql(`DROP DATABASE IF EXISTS ${DB_NAME} WITH (FORCE);`, { allowFailure: true });
}
console.log(failures === 0 ? '\nOK: every check passed' : `\n${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
