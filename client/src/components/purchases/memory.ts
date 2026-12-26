// What is kept while another tab is in front: where the person was, the chip, and every form
// with typing in it. One for each organisation, for as long as this sign-in's Home.

import type { Chip } from './model';

export type View = { kind: 'list' } | { kind: 'one'; id: string } | { kind: 'new' } | { kind: 'access' };

export interface PurchasesMemory {
  view: View;
  chip: Chip;
  /** A form's draft by its key: `new`, `edit:<purchase>` or `line:<purchase>:<line|new>`. */
  drafts: Map<string, unknown>;
}

export const newMemory = (): PurchasesMemory => ({ view: { kind: 'list' }, chip: 'all', drafts: new Map() });
