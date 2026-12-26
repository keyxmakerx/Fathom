// What stops a save, and how each Purchases form says it. A refusal is shown in the server's
// own words; nothing here clears what the person typed.

import { ApiRefusal } from '../../api/errors';
import { describeError } from '../../api/invitations';
import { hasMoved, PurchaseConflict, type Recorded } from '../../api/purchases';
import { NoSigningKeyHere } from '../../api/share';
import { Engine } from '../../engine/engine';
import { dayWords, isoDay } from './model';

export type Problem =
  | { kind: 'words'; words: string }
  | { kind: 'moved' }
  | { kind: 'po'; id: string }
  | { kind: 'supplier'; id: string }
  | { kind: 'slip'; recorded: Recorded };

export function refusalWords(error: unknown): string {
  if (error instanceof NoSigningKeyHere) return 'Signing needs the browser you set up your signing key in.';
  if (error instanceof ApiRefusal) {
    if (error.status === 403) return 'The server refused: you do not have the access this needs.';
    if (error.status === 429 || error.message === 'no signing key') return describeError(error);
    const words = error.message.charAt(0).toUpperCase() + error.message.slice(1);
    return /[.?!]$/.test(words) ? words : `${words}.`;
  }
  return error instanceof Error ? error.message : 'That did not complete.';
}

export function problemOf(error: unknown): Problem {
  if (hasMoved(error)) return { kind: 'moved' };
  if (error instanceof PurchaseConflict) {
    const c = error.conflict;
    if (c.kind === 'po') return { kind: 'po', id: c.id };
    if (c.kind === 'supplier') return { kind: 'supplier', id: c.id };
    if (c.kind === 'slip') return { kind: 'slip', recorded: c.recorded };
  }
  return { kind: 'words', words: refusalWords(error) };
}

export const recordedWords = (r: Recorded): string =>
  `${r.number === '' ? 'A slip with no number' : `Slip ${r.number}`} from ${r.supplier} is already recorded, by ${r.byName || 'a former member'} on ${dayWords(isoDay(r.at))}.`;

export function Words({ text }: { text: string | null }) {
  return text === null ? null : (
    <p className="home__error" role="alert">
      {text}
    </p>
  );
}

/** ADR-0111 decision 3.7: said under a box receivers can read, never a refusal. */
export function MoneyNote({ show }: { show: boolean }) {
  return show ? <span className="purchase__money-note">This looks like a price. People who can only receive can read this.</span> : null;
}

let engine: Promise<Engine> | null = null;
/** CLAUDE.md rule 4: what is pasted into a box passes the redaction gate before it is kept. */
export const redact = async (text: string): Promise<string> => {
  engine ??= Engine.init();
  return (await engine).redactText(text).text;
};
