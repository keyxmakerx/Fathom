// What is kept while another tab is in front: where the person was, the chip, and every form
// with typing in it. One for each organisation, for as long as this sign-in's Home.

import type { ReceiveBody, StartBody } from '../../api/purchases';
import type { Chip } from './model';
import { hasContent, type SlipDraft } from './receiving';
import type { Outcome } from './slipSend';

export type View =
  | { kind: 'list' }
  /** `slip`: one to show open, such as the one a clash named. */
  | { kind: 'one'; id: string; slip?: string }
  | { kind: 'new' }
  | { kind: 'access' }
  | { kind: 'receive'; id: string }
  /** A purchase started from a slip. */
  | { kind: 'start' };

/** A slip being typed, and where its sending stands. */
export interface KeptSlip {
  /** What the purchase is called; empty when the slip starts one. */
  name: string;
  draft: SlipDraft;
  /** Slips the person said this is none of. */
  shown: string[];
  /** Sends that had no answer. */
  lost: (ReceiveBody | StartBody)[];
  /** The send on its way, if one is: it goes on while the page is not shown. */
  pending: Promise<void> | null;
  outcome: Outcome | null;
  /** What to say about the slip's photo once the slip is recorded. */
  photo: string;
}

export interface PurchasesMemory {
  view: View;
  chip: Chip;
  /** A form's draft by its key: `new`, `edit:<purchase>`, `line:<purchase>:<line|new>`,
   * `receive:<purchase|new>`, `slip:<purchase>:<slip>` or `units:<purchase>:<slip>`. */
  drafts: Map<string, unknown>;
  /** Said once on a purchase's page, after something was done elsewhere. `slip`: one just recorded,
   * whose items can be put into a design from there. */
  said: { purchase: string; words: string; slip?: string } | null;
}

export const newMemory = (): PurchasesMemory => ({ view: { kind: 'list' }, chip: 'all', drafts: new Map(), said: null });

export const slipKey = (purchase: string | null): string => `receive:${purchase ?? 'new'}`;

/** The slips half typed, for a way back to them. */
export function halfTyped(memory: PurchasesMemory): { purchase: string | null; name: string }[] {
  return [...memory.drafts.entries()].flatMap(([key, value]) => {
    if (!key.startsWith('receive:')) return [];
    const kept = value as KeptSlip;
    const id = key.slice('receive:'.length);
    return hasContent(kept.draft) || kept.pending !== null || kept.lost.length > 0 ? [{ purchase: id === 'new' ? null : id, name: kept.name }] : [];
  });
}
