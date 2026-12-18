// The guards that refuse a write live in Rust (`fathom_workspace::guard_change`, reached by `OP_GUARD_CHECK`); the
// server runs the same function before it stores a change. This is the editor's one door to them: ask before
// sending. No rule is written here, and none may be (code-structure review M9: a rule exists once).
import type { GuardRefusal } from '../engine/engine';
import { changeOf, writeChange, type Change } from './change';
import type { Document } from './model';

/** What the helper needs of a `Mirror`. */
export interface GuardChecker {
  guardCheck(change: Uint8Array): GuardRefusal[];
}

/** Every refusal of `change`, as the server would make them; empty when no guard objects. */
export function guardRefusals(engine: GuardChecker, change: Change): GuardRefusal[] {
  return engine.guardCheck(writeChange(change));
}

/** The refusals' words as one text, for a notice. */
export function guardWords(refusals: readonly GuardRefusal[]): string {
  return refusals.map((r) => r.words).join(' ');
}

/** The door every editor command that writes a guarded kind (a Wi-Fi network, a hostname, a DNS forward) goes through:
 * `next`, one batch more than `doc`, checked by every Rust guard before it is applied. The engine must hold `doc`. The
 * server runs the same guards on the change, and on a whole save, so a command that skips this is refused there. */
export function checkedDocument(engine: GuardChecker, doc: Document, next: Document): { doc: Document } | { refused: string } {
  const refusals = guardRefusals(engine, changeOf(doc, next));
  return refusals.length === 0 ? { doc: next } : { refused: guardWords(refusals) };
}
