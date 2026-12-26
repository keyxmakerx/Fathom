// What a slip's items say about where they are (ADR-0111 decision 7.1), and what placing one
// sends into a design: its line's model or part number and condition, and its serial. Nothing
// else of the purchase (decision 6).

import { designTitle, type DesignSummary } from '../../api/designs';
import type { ReceiverLine, SlipUnit, UnitState } from '../../api/purchases';
import { MAX_PER_CALL } from '../../api/placing';
import type { PlaceRow } from '../receive/placing';

export const STATE_WORDS: Record<UnitState, string> = {
  waiting: 'Waiting',
  unsorted: 'In Unsorted',
  placed: 'Placed',
  gone: 'No longer in the design',
};

/** The units that can be chosen: waiting on the purchase, and nobody putting them in. */
export const free = (units: readonly SlipUnit[]): SlipUnit[] => units.filter((u) => u.state === 'waiting' && !u.claimed);

export function placeRows(units: readonly SlipUnit[], lines: readonly ReceiverLine[]): PlaceRow[] {
  return units.slice(0, MAX_PER_CALL).map((u) => {
    const line = lines.find((l) => l.id === u.line);
    return { from: 'unit', id: u.id, serial: u.serial, model: line?.model ?? '', part: line?.part ?? '', condition: line?.condition ? line.condition : null };
  });
}

/** A design's name, with its folder where that tells it from another. */
export function designWords(design: DesignSummary, all: readonly DesignSummary[], folder: (scopeId: string) => string): string {
  const name = designTitle(design);
  const shared = all.filter((d) => designTitle(d) === name).length > 1 || design.name === null;
  const where = folder(design.scopeId);
  return shared && where ? `${name} (${where})` : name;
}
