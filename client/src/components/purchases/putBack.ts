// What Undo leaves behind when it takes back a placing (ADR-0111 decision 7.4): the units still
// count as placed, their node no longer in the design, until a person says they are waiting again.
// Until then Redo brings them back; after it, the server refuses those ids for good.

import { fetchCameFrom, fetchUnit, putUnitBack, refusalSentence } from '../../api/placing';
import { mayEdit, type Level } from '../../api/purchases';
import type { Document } from '../../document/model';
import { isPlacingLabel } from '../receive/sortPlan';

/** Said to the server, and kept with the act, when the notice's one press puts units back. */
export const UNDONE_REASON = 'The placing was undone';

/** The stock items and boxes a placing made, when `batchId` is one, or an undo or redo of one. */
export function placedNodes(doc: Pick<Document, 'batches'>, batchId: string): string[] {
  const byId = new Map(doc.batches.map((b) => [b.id, b]));
  let batch = byId.get(batchId);
  while (batch?.reverses !== undefined) batch = byId.get(batch.reverses);
  if (!batch || !isPlacingLabel(batch.label)) return [];
  return batch.ops.flatMap((op) => (op.type === 'add_node' && (op.node.startsWith('stock-item:') || op.node.startsWith('chassis:')) ? [op.node] : []));
}

export interface Placed {
  purchase: string;
  unit: string;
}

/** Those of `nodes` that a purchase placed and this person may put back. */
export async function mayPutBack(organisationId: string, designId: string, levels: readonly Level[], nodes: readonly string[]): Promise<Placed[]> {
  const out: Placed[] = [];
  for (const node of nodes) {
    try {
      const from = await fetchCameFrom(organisationId, designId, node);
      if (from === null) continue;
      if (!mayEdit(levels)) {
        const unit = await fetchUnit(organisationId, from.purchase, from.unit);
        if (!levels.includes('receive') || !unit.placedMine) continue;
      }
      out.push({ purchase: from.purchase, unit: from.unit });
    } catch {
      // One that cannot be asked about is left to the slip, where it can be put back too.
    }
  }
  return out;
}

export async function putAllBack(organisationId: string, units: readonly Placed[]): Promise<{ done: Placed[]; refused: string | null }> {
  const done: Placed[] = [];
  let refused: string | null = null;
  for (const u of units) {
    try {
      await putUnitBack(organisationId, u.purchase, u.unit, UNDONE_REASON);
      done.push(u);
    } catch (e) {
      refused = refusalSentence(e);
    }
  }
  return { done, refused };
}
