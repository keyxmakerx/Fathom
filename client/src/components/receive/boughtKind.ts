// What a unit from a purchase is, where the client knows its model: the hardware catalogue for a
// whole device, then the stock list's own reading of a model's words. Anything else is asked.

import { guessPart, type StockPart } from '../../document/stock';

export type PartSort = Exclude<StockPart, 'device'>;

export type BoughtKind = { kind: 'spare' } | { kind: 'part'; sort: PartSort };

export function boughtKind(p: { model: string; part: string }, catalogue: readonly { model: string }[]): BoughtKind | null {
  const words = [p.model, p.part].map((w) => w.trim().toUpperCase()).filter(Boolean);
  if (catalogue.some((m) => words.includes(m.model.toUpperCase()))) return { kind: 'spare' };
  const sort = guessPart(p.model, p.part);
  return sort === 'other' || sort === 'device' ? null : { kind: 'part', sort };
}
