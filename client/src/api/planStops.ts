// A folder's hard stop on clashing work and change freezes (ADR-0107 §2, §3). Signed like the
// approval rule (`signFolderRule`), over `plan_stop_bytes`. The server compares instants only, so
// turning a Steward's wall times into instants, and a plan's window into instants for a warning,
// happens here with `Intl`.

import { concatBytes, lp, u32LE, u64LE, utf8 } from '../crypto/bytes';
import { signFolderRule, type Freeze, type RuleKind } from './planApprovals';

/** `authority::plan_stop_bytes`. */
export function planStopBytes(f: {
  organisation: string;
  rootPubkeyFpr: Uint8Array;
  ruleId: string;
  scope: string | null;
  kind: Exclude<RuleKind, 'approval'>;
  required: boolean;
  fromUnix: number;
  toUnix: number;
  zone: string;
  reason: string;
  freezeOf: string;
  signer: string;
  signerKeyFpr: Uint8Array;
  atUnix: number;
  authEpoch: number;
}): Uint8Array {
  return concatBytes(
    lp(utf8('fathom/plan/stop/v1')),
    lp(utf8(f.organisation)),
    lp(f.rootPubkeyFpr),
    lp(utf8(f.ruleId)),
    lp(utf8(f.scope ?? '')),
    lp(utf8(f.kind)),
    new Uint8Array([f.required ? 1 : 0]),
    u64LE(f.fromUnix),
    u64LE(f.toUnix),
    lp(utf8(f.zone)),
    lp(utf8(f.reason)),
    lp(utf8(f.freezeOf)),
    lp(utf8(f.signer)),
    lp(f.signerKeyFpr),
    u64LE(f.atUnix),
    u32LE(f.authEpoch),
  );
}

const NO_FREEZE = { fromUnix: 0, toUnix: 0, zone: '', reason: '', freezeOf: '' };

/** A folder's Steward turns the hard stop on clashing work on or off there. */
export function setStop(organisation: string, scope: string | null, required: boolean): Promise<string> {
  return signFolderRule(organisation, { scope, kind: 'clash_stop', required }, (c) => planStopBytes({ organisation, scope, kind: 'clash_stop', required, ...NO_FREEZE, ...c }));
}

/** A folder's Steward sets a change freeze: instants in unix seconds, set in `zone`. */
export function setFreeze(organisation: string, scope: string | null, freeze: { from: number; to: number; zone: string; reason: string }): Promise<string> {
  return signFolderRule(organisation, { scope, kind: 'freeze', required: true, freeze }, (c) =>
    planStopBytes({ organisation, scope, kind: 'freeze', required: true, ...NO_FREEZE, fromUnix: freeze.from, toUnix: freeze.to, zone: freeze.zone, reason: freeze.reason, ...c }),
  );
}

/** A folder's Steward ends a freeze early. */
export function endFreeze(organisation: string, scope: string | null, freezeId: string): Promise<string> {
  return signFolderRule(organisation, { scope, kind: 'freeze', required: false, freezeOf: freezeId }, (c) => planStopBytes({ organisation, scope, kind: 'freeze', required: false, ...NO_FREEZE, freezeOf: freezeId, ...c }));
}

// ---------------------------------------------------------------------------
// Wall time and instants

/** This browser's own zone. */
export function browserZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
}

/** Is `zone` one this browser knows? */
export function knownZone(zone: string): boolean {
  try {
    new Intl.DateTimeFormat('en-GB', { timeZone: zone });
    return true;
  } catch {
    return false;
  }
}

/** The offset of `zone` from UTC at the instant `ms`, in minutes. */
function offsetMinutes(ms: number, zone: string): number {
  const parts = new Intl.DateTimeFormat('en-GB', { timeZone: zone, hourCycle: 'h23', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit' }).formatToParts(new Date(ms));
  const n = (t: string) => Number(parts.find((p) => p.type === t)?.value ?? 0);
  const asUtc = Date.UTC(n('year'), n('month') - 1, n('day'), n('hour'), n('minute'), n('second'));
  return Math.round((asUtc - Math.floor(ms / 1000) * 1000) / 60000);
}

const WALL = /^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})/;
const ZONED = /(Z|[+-]\d{2}:?\d{2})$/i;

/** Unix seconds of a wall time typed as `YYYY-MM-DDTHH:mm` in `zone`; a time with an offset is
 * taken as it says. Null when it can't be read. */
export function wallToUnix(text: string, zone: string): number | null {
  const t = text.trim();
  if (ZONED.test(t)) {
    const ms = Date.parse(t);
    return Number.isNaN(ms) ? null : Math.floor(ms / 1000);
  }
  const m = WALL.exec(t);
  if (!m) return null;
  const guess = Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5]);
  // Twice, so a wall time beside a clock change lands on the offset in force at it.
  let ms = guess - offsetMinutes(guess, zone) * 60000;
  ms = guess - offsetMinutes(ms, zone) * 60000;
  return Math.floor(ms / 1000);
}

/** An instant as people read it in `zone`: "24 Dec 2026, 00:00". */
export function instantWords(unix: number, zone: string): string {
  return new Date(unix * 1000).toLocaleString('en-GB', { timeZone: knownZone(zone) ? zone : 'UTC', dateStyle: 'medium', timeStyle: 'short' });
}

/** A freeze in one line: "Holiday freeze, 24 Dec 2026, 00:00 to 27 Dec 2026, 00:00 (Europe/London)". */
export function freezeWords(f: Freeze): string {
  return `${f.reason}, ${instantWords(f.from, f.zone)} to ${instantWords(f.to, f.zone)} (${f.zone})`;
}

/** Is a freeze in force at `nowUnix`? */
export const inForce = (f: Freeze, nowUnix: number): boolean => f.from <= nowUnix && nowUnix < f.to;

/** The first freeze a plan's window falls in, read in `zone` (the site's, else this browser's).
 * A window with no start says nothing about when, so it falls in none. */
export function windowInFreeze(start: string, end: string, zone: string, freezes: readonly Freeze[]): Freeze | null {
  const from = wallToUnix(start, zone);
  if (from == null) return null;
  const to = wallToUnix(end, zone) ?? from + 1;
  return freezes.find((f) => from < f.to && f.from < Math.max(to, from + 1)) ?? null;
}
