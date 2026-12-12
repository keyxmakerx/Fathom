// Admin › Health and Admin › Security (ADR-0108; crates/fathom-server/src/admin_health.rs).
//
// - `GET  /admin/health`: the server, the database, the save history's walk, mail, and the
//   newest key-file tick. Backups come from `GET /admin/backups` (`./backups.ts`).
// - `POST /admin/health/checks/{what}`: "I checked the copy".
// - `GET  /admin/security`: the four signals, whether each is on, and what they flag.
// - `POST /admin/security/flags/{flag}`: `LP(signal) ‖ LP(decision)`.
// - Switching signals is the settings change `security_signals` (`requestSetting`), so a second
//   admin signs it like every other.

import { concatBytes, lp, utf8 } from '../crypto/bytes';
import { requestSetting, type PendingChange } from './console';
import { arrayOf, asRec, bool, int, jsonObject, optInt, optStr, str, type Rec } from './json';
import { signedFetch } from './signedFetch';

export interface HealthAnswer {
  version: string;
  startedAtUnix: number;
  databaseBytes: number;
  databaseMillis: number;
  /** `null` until the first walk has run. */
  history: { intact: boolean; entries: number; checkedAtUnix: number; summary: string } | null;
  mail: { setUp: boolean; problem: string | null; waiting: number | null; failedThisWeek: number | null };
  keyFile: { atUnix: number; by: string } | null;
}

const HEALTH = 'health';

function optRec(rec: Rec, key: string, what: string): Rec | null {
  const v = rec[key];
  return v === null || v === undefined ? null : asRec(v, what);
}

export function parseHealth(bytes: Uint8Array): HealthAnswer {
  const root = jsonObject(bytes, HEALTH);
  const history = optRec(root, 'history', HEALTH);
  const mail = asRec(root.mail, HEALTH);
  const keyFile = optRec(root, 'keyFile', HEALTH);
  return {
    version: str(root, 'version', HEALTH),
    startedAtUnix: int(root, 'startedAt', HEALTH),
    databaseBytes: int(root, 'databaseBytes', HEALTH),
    databaseMillis: int(root, 'databaseMillis', HEALTH),
    history: history && {
      intact: bool(history, 'intact', HEALTH),
      entries: int(history, 'entries', HEALTH),
      checkedAtUnix: int(history, 'checkedAt', HEALTH),
      summary: str(history, 'summary', HEALTH),
    },
    mail: {
      setUp: bool(mail, 'setUp', HEALTH),
      problem: optStr(mail, 'problem', HEALTH),
      waiting: optInt(mail, 'waiting', HEALTH),
      failedThisWeek: optInt(mail, 'failedThisWeek', HEALTH),
    },
    keyFile: keyFile && { atUnix: int(keyFile, 'at', HEALTH), by: str(keyFile, 'by', HEALTH) },
  };
}

export async function fetchHealth(): Promise<HealthAnswer> {
  return parseHealth(await signedFetch('GET', '/admin/health'));
}

export async function recordKeyFileChecked(): Promise<void> {
  await signedFetch('POST', '/admin/health/checks/key_file');
}

export const SIGNALS = ['failed_signins', 'new_address', 'unusual_hours', 'new_admin'] as const;
export type Signal = (typeof SIGNALS)[number];

export interface SecurityFlag {
  id: string;
  signal: Signal;
  atUnix: number;
  /** The operator or account it is about; empty for failed sign-ins. */
  account: string;
  name: string;
  /** The address a sign-in came from; empty when not recorded. */
  from: string;
  count: number;
  decided: { decision: string; by: string; atUnix: number } | null;
}

export interface SecurityAnswer {
  signals: { key: Signal; on: boolean }[];
  scanned: number;
  flags: SecurityFlag[];
}

const SECURITY = 'security';

function signal(rec: Rec, key: string): Signal {
  const v = str(rec, key, SECURITY);
  if (!(SIGNALS as readonly string[]).includes(v)) throw new Error(`The server's ${SECURITY} answer named an unknown signal.`);
  return v as Signal;
}

export function parseSecurity(bytes: Uint8Array): SecurityAnswer {
  const root = jsonObject(bytes, SECURITY);
  return {
    signals: arrayOf(root, 'signals', SECURITY).map((v) => {
      const r = asRec(v, SECURITY);
      return { key: signal(r, 'key'), on: bool(r, 'on', SECURITY) };
    }),
    scanned: int(root, 'scanned', SECURITY),
    flags: arrayOf(root, 'flags', SECURITY).map((v) => {
      const r = asRec(v, SECURITY);
      const d = optRec(r, 'decided', SECURITY);
      return {
        id: str(r, 'id', SECURITY),
        signal: signal(r, 'signal'),
        atUnix: int(r, 'at', SECURITY),
        account: str(r, 'account', SECURITY),
        name: str(r, 'name', SECURITY),
        from: str(r, 'from', SECURITY),
        count: int(r, 'count', SECURITY),
        decided: d && {
          decision: str(d, 'decision', SECURITY),
          by: str(d, 'by', SECURITY),
          atUnix: int(d, 'at', SECURITY),
        },
      };
    }),
  };
}

export async function fetchSecurity(): Promise<SecurityAnswer> {
  return parseSecurity(await signedFetch('GET', '/admin/security'));
}

export async function decideFlag(flag: SecurityFlag, decision: 'looks_fine' | 'looked_into'): Promise<void> {
  await signedFetch(
    'POST',
    `/admin/security/flags/${encodeURIComponent(flag.id)}`,
    concatBytes(lp(utf8(flag.signal)), lp(utf8(decision))),
  );
}

/** Ask for the signals in `on` to be the ones switched on. A second admin signs it. */
export async function requestSignals(actingOperatorId: string, on: readonly Signal[]): Promise<PendingChange> {
  return requestSetting(actingOperatorId, 'security_signals', utf8(on.join(',')));
}
