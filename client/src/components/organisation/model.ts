// What the People and Waiting screens say, and the small decisions behind
// them, kept pure so the words and the batch rules can be tested without a
// browser. Names and emails here are only ever what a steward typed.

import { BATCH_CAP, DAY_SECONDS, type Asked, type ConfirmRow, type Invitation } from '../../api/invitations';
import type { AccessRow, Person } from '../../api/people';

export const CAPABILITY_WORD: Record<Asked, string> = { read: 'Read', draw: 'Draw', firmware: 'Firmware', steward: 'Steward' };

/** What each level lets a person do, in the words the invite form shows. */
export const CAPABILITY_HELP: Record<Asked, string> = {
  read: 'Read: can look at everything in the folder.',
  draw: 'Draw: can look and can change designs in the folder.',
  firmware: 'Firmware: can also upload firmware images, set their models, make one-time links and retire them.',
  steward: 'Steward: can also invite and confirm people and remove their access. Needs a second steward to agree.',
};

/** "Draw · LON1", or "Read · whole organisation". */
export function accessWords(capability: Asked, scopeId: string | null, label: string): string {
  return `${CAPABILITY_WORD[capability]} · ${scopeId === null ? 'whole organisation' : label}`;
}

/**
 * When an active person's access begins, if it has not begun for any of it yet
 * (every row they hold starts in the future). `null` otherwise.
 */
export function startsLater(person: Person, nowMs: number): number | null {
  if (person.state !== 'active' || person.access.length === 0) return null;
  if (!person.access.every((a) => a.effectiveFromUnix * 1000 > nowMs)) return null;
  return Math.min(...person.access.map((a) => a.effectiveFromUnix));
}

export function stateWords(person: Person, nowMs: number = Date.now()): string {
  if (person.state === 'active') {
    const starts = startsLater(person, nowMs);
    if (person.notSignedInYet) return 'Added, has not signed in yet';
    return starts === null ? 'Active' : `Starts ${shortDateLabel(starts)}`;
  }
  if (person.state === 'waiting') return person.expired ? 'Joined, too late to confirm' : 'Waiting for you';
  return person.expired ? 'Invited, link expired' : 'Invited';
}

/** Ink, not colour: a filled dot for someone in, an open one for someone not yet. */
export function stateMark(person: Person, nowMs: number = Date.now()): string {
  if (person.state === 'active') return startsLater(person, nowMs) === null ? '●' : '○';
  return person.state === 'waiting' ? '◐' : '○';
}

/**
 * The small print under an access row, parts joined with a middle dot so none
 * leads the line.
 */
export function accessDetail(row: AccessRow, nowMs: number): string {
  const parts: string[] = [];
  if (row.inherited) parts.push('from a folder above');
  if (row.expiresAtUnix !== null) parts.push(`until ${dateLabel(row.expiresAtUnix)}`);
  if (row.awaitingSecond) parts.push('waiting for a second steward');
  if (row.suspended) parts.push('suspended');
  parts.push(
    row.effectiveFromUnix * 1000 > nowMs
      ? `starts ${dateLabel(row.effectiveFromUnix)}, not yet in force`
      : `since ${dateLabel(row.effectiveFromUnix)}`,
  );
  return parts.join(' · ');
}

/** Whom the line under a name belongs to: an active member's address is their sign-in name. */
export function contactLine(person: Person): string | null {
  if (!person.email) return null;
  return person.state === 'active' ? `sign-in name: ${person.email}` : person.email;
}

/** What a person can do, one line: the rows, or what is asked of them. */
export function canDoWords(person: Person): string {
  if (person.state === 'active') {
    if (person.access.length === 0) return 'Nothing in the folders you steward';
    return person.access.map((a) => accessWords(a.capability, a.scopeId, a.label)).join('; ');
  }
  if (!person.asked) return 'Nothing yet';
  const asked = accessWords(person.asked.capability, person.asked.scopeId, person.asked.scopeLabel);
  return person.state === 'waiting' ? `${asked} (waits for you)` : `${asked} (when they join)`;
}

const two = (n: number) => String(n).padStart(2, '0');

/** "today 09:12", "yesterday 17:40", or "3 Oct 09:12". */
export function whenLabel(unix: number, nowMs: number): string {
  const d = new Date(unix * 1000);
  const now = new Date(nowMs);
  const day = (x: Date) => Date.UTC(x.getFullYear(), x.getMonth(), x.getDate());
  const clock = `${two(d.getHours())}:${two(d.getMinutes())}`;
  const diff = Math.round((day(now) - day(d)) / (DAY_SECONDS * 1000));
  if (diff === 0) return `today ${clock}`;
  if (diff === 1) return `yesterday ${clock}`;
  const month = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][d.getMonth()];
  return `${d.getDate()} ${month} ${clock}`;
}

/** "4 Oct": a date within the coming year, where the year adds nothing. */
export function shortDateLabel(unix: number): string {
  const d = new Date(unix * 1000);
  const month = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][d.getMonth()];
  return `${d.getDate()} ${month}`;
}

/** A moment with its time, for when something takes effect: "4 Oct 2026 09:12". */
export function dateTimeLabel(unix: number): string {
  const d = new Date(unix * 1000);
  return `${dateLabel(unix)} ${two(d.getHours())}:${two(d.getMinutes())}`;
}

export function dateLabel(unix: number): string {
  const d = new Date(unix * 1000);
  const month = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][d.getMonth()];
  return `${d.getDate()} ${month} ${d.getFullYear()}`;
}

/** What removing this row does, said before it is signed. */
export function removalWords(row: AccessRow, who: string): string {
  const what = accessWords(row.capability, row.scopeId, row.label);
  if (row.revokeTakesEffectInSeconds > 0) {
    const hours = Math.round(row.revokeTakesEffectInSeconds / 3600);
    return (
      `Removing ${who}’s steward access (${what}) takes effect ${hours} hours after you sign. ` +
      'Until then they keep it. That wait is the rule for removing another steward, so that one steward ' +
      'cannot remove another at once.'
    );
  }
  return `Remove ${who}’s access (${what}). It stops as soon as you sign.`;
}

/** Why a row cannot be removed from this screen, or null when it can. */
export function whyNotRemovable(row: AccessRow, you: boolean): string | null {
  if (row.revokingAtUnix !== null) return `Being removed on ${dateLabel(row.revokingAtUnix)}.`;
  if (row.genesis) return 'Given when the organisation was set up.';
  if (row.inherited) return 'Comes from a folder above; remove it there.';
  if (!row.revocable) return 'You do not steward this folder.';
  if (you) return 'You cannot remove your own access here.';
  return null;
}

// ---- Waiting rows -------------------------------------------------------

/** What the steward changed on a row before confirming. */
export interface RowEdit {
  capability: Asked;
  scopeId: string | null;
  scopeLabel: string;
}

export interface WaitingRow {
  invitation: Invitation;
  /** Access as it will be signed: the ask, or the steward's change to it. */
  capability: Asked;
  scopeId: string | null;
  scopeLabel: string;
  changed: boolean;
}

export function applyEdits(invitations: readonly Invitation[], edits: Readonly<Record<string, RowEdit>>): WaitingRow[] {
  return invitations
    .filter((i) => i.state === 'joined')
    .map((invitation) => {
      const e = edits[invitation.id];
      return e
        ? { invitation, capability: e.capability, scopeId: e.scopeId, scopeLabel: e.scopeLabel, changed: e.capability !== invitation.capabilityAsked || e.scopeId !== invitation.scopeId }
        : { invitation, capability: invitation.capabilityAsked, scopeId: invitation.scopeId, scopeLabel: invitation.scopeLabel, changed: false };
    });
}

/** Joined and able to be confirmed now. */
export const confirmable = (r: WaitingRow): boolean => r.invitation.canConfirm && r.invitation.keyCode !== null;

export interface Split {
  /** Read and Draw rows that can be confirmed together. */
  batch: WaitingRow[];
  /** Steward requests, confirmed one at a time. */
  stewards: WaitingRow[];
  /** Joined, but too late or not verifiable. They can only be refused. */
  blocked: WaitingRow[];
}

export function splitRows(rows: readonly WaitingRow[]): Split {
  const split: Split = { batch: [], stewards: [], blocked: [] };
  for (const r of rows) {
    if (!confirmable(r)) split.blocked.push(r);
    else if (r.capability === 'steward') split.stewards.push(r);
    else split.batch.push(r);
  }
  return split;
}

/** Everyone ticked, up to the cap: a long list is ticked from the top. */
export function initialTicks(batch: readonly WaitingRow[]): Set<string> {
  return new Set(batch.slice(0, BATCH_CAP).map((r) => r.invitation.id));
}

export function confirmRowOf(r: WaitingRow): ConfirmRow {
  return {
    invitation: r.invitation.id,
    account: r.invitation.account,
    capability: r.capability,
    scopeId: r.scopeId,
    keyCode: r.invitation.keyCode ?? '',
  };
}

export function ticked(batch: readonly WaitingRow[], ticks: ReadonlySet<string>): WaitingRow[] {
  return batch.filter((r) => ticks.has(r.invitation.id));
}

/** The label for the confirm button, and whether it can be pressed. */
export function confirmButton(count: number): { label: string; disabled: boolean; note: string | null } {
  const label = `Confirm ${count} ${count === 1 ? 'person' : 'people'}`;
  if (count === 0) return { label: 'Confirm', disabled: true, note: null };
  if (count > BATCH_CAP) return { label, disabled: true, note: `Up to ${BATCH_CAP} at a time. Untick some.` };
  return { label, disabled: false, note: null };
}

/** Say what a steward request needs, once the server has said whether it is a sole appointment. */
/** Said on the Steward requests box, before anyone presses Review. */
export const STEWARD_REQUEST_RULE =
  'If you are the only steward it takes effect 24 hours after you sign; otherwise a second steward must agree.';

/** Said when a row is changed to Steward and so leaves the table for its own box. */
export const MOVED_TO_STEWARD = 'Moved to Steward requests: a Steward is confirmed on its own.';

/** What a failed run of refusals says: how many went through before it stopped. */
export function refusedBeforeError(said: string, done: number, total: number): string {
  return done === 0 ? said : `${said} ${done} of ${total} ${total === 1 ? 'person was' : 'people were'} refused before it stopped.`;
}

/**
 * Refuse `ids` one after another with `refuseOne`, stopping at the first failure.
 * Says how many went through, because the ones before a failure are already refused.
 */
export async function refuseEach(
  ids: readonly string[],
  refuseOne: (id: string) => Promise<void>,
): Promise<{ refused: number; error: unknown }> {
  let refused = 0;
  try {
    for (const id of ids) {
      await refuseOne(id);
      refused += 1;
    }
    return { refused, error: null };
  } catch (error) {
    return { refused, error: error ?? new Error('That request did not complete.') };
  }
}

/** The ticks left once `gone` (just confirmed or refused) are taken out. */
export function ticksWithout(ticks: ReadonlySet<string>, gone: Iterable<string>): Set<string> {
  const out = new Set(ticks);
  for (const id of gone) out.delete(id);
  return out;
}

export function stewardNeeds(sole: boolean): string {
  return sole
    ? 'You are the only steward, so this takes effect 24 hours after you sign. No second steward is needed.'
    : 'A second steward must agree before this takes effect. They will see it under Waiting for you.';
}

/** Expiry for a steward appointment `days` from now, or null when not a usable number. */
export function expiryFromDays(days: number, nowUnix: number): number | null {
  if (!Number.isInteger(days) || days < 2 || days > 365) return null;
  return nowUnix + days * DAY_SECONDS;
}

/** A live Steward grant for the whole organisation on this row. */
function liveRootSteward(a: AccessRow, nowMs: number): boolean {
  return (
    a.capability === 'steward' &&
    a.scopeId === null &&
    !a.awaitingSecond &&
    !a.suspended &&
    a.effectiveFromUnix * 1000 <= nowMs &&
    (a.expiresAtUnix === null || a.expiresAtUnix * 1000 > nowMs)
  );
}

/** Whether the person looking is a Steward of the whole organisation (what the organisation's
 * Signed-in browsers need, #50). The server decides; this only hides what it would refuse. */
export function youStewardTheOrganisation(people: readonly Person[], nowMs: number = Date.now()): boolean {
  return people.some((p) => p.you && p.access.some((a) => liveRootSteward(a, nowMs)));
}

/** Whether a Steward appointment at `scopeId` (null: the whole organisation) would be the
 * sole-steward path: the server's test (`grants::steward_count`) as far as this list shows it.
 * Like the server it counts a Steward grant at that place or the whole organisation that has
 * started and not expired, suspended or awaiting a second included, because either could
 * still second it. A Steward of a folder above `scopeId` is not in this list's reach; the
 * server's proposal is checked against this answer before anything is signed (`makeSteward`). */
export function soleStewardAt(people: readonly Person[], scopeId: string | null, nowMs: number = Date.now()): boolean {
  const counts = (a: AccessRow) =>
    a.capability === 'steward' &&
    (a.scopeId === null || a.scopeId === scopeId) &&
    a.effectiveFromUnix * 1000 <= nowMs &&
    (a.expiresAtUnix === null || a.expiresAtUnix * 1000 > nowMs);
  return people.filter((p) => p.access.some(counts)).length <= 1;
}

/** [`soleStewardAt`] for the whole organisation. */
export function isSoleSteward(people: readonly Person[], nowMs: number = Date.now()): boolean {
  return soleStewardAt(people, null, nowMs);
}
