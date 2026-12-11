// Boxes placed by hand in an arrangement of the Diagram view (ADR-0095 decision 4, schema 0.43).
// An `ArrangementPin` hangs off the chassis it places, one per arrangement; `LayoutPin` (the
// Canvas's) is never touched, so moving a box here moves nothing anywhere else.

import { addEdge, addNode, begin, finish, int32, setNodeField, snap } from './freeform';
import { asNumber, edgesOut, fieldValue, findNode, token, UnknownReferenceError, parseNodeId, type Document } from './model';

/** The arrangements the schema names (`ArrangementPin.arrangement`). */
export type Arrangement = 'by_network';

interface Actor {
  actor?: string;
  now?: number;
}

function pinNodeOf(doc: Document, chassisId: string, arrangement: Arrangement) {
  for (const e of edgesOut(doc, chassisId, 'HasArrangementPin')) {
    const pin = findNode(doc, e.to);
    if (pin != null && pin.absentSince === undefined && fieldValue(pin.fields, 'ArrangementPin.arrangement') === arrangement) return pin;
  }
  return undefined;
}

/** Every chassis placed by hand in `arrangement`, and where. */
export function arrangementSpots(doc: Document, arrangement: Arrangement): Map<string, { x: number; y: number }> {
  const out = new Map<string, { x: number; y: number }>();
  for (const e of doc.edges) {
    if (e.absentSince !== undefined || !e.id.startsWith('has-arrangement-pin:')) continue;
    const pin = findNode(doc, e.to);
    if (pin == null || pin.absentSince !== undefined) continue;
    if (fieldValue(pin.fields, 'ArrangementPin.arrangement') !== arrangement) continue;
    const x = asNumber(fieldValue(pin.fields, 'ArrangementPin.x'));
    const y = asNumber(fieldValue(pin.fields, 'ArrangementPin.y'));
    if (x !== undefined && y !== undefined) out.set(e.from, { x, y });
  }
  return out;
}

/** Puts each named chassis at its spot in `arrangement`, on the 4 px grid, as one undo step. */
export function placeInArrangement(doc: Document, arrangement: Arrangement, moves: readonly { id: string; x: number; y: number }[], opts?: Actor): Document {
  const b = begin(doc, opts);
  for (const m of moves) {
    if (findNode(b.doc, m.id) == null) throw new UnknownReferenceError(m.id, parseNodeId(m.id).kind);
    const x = int32(snap(m.x));
    const y = int32(snap(m.y));
    const pin = pinNodeOf(b.doc, m.id, arrangement);
    if (pin != null) {
      if (asNumber(fieldValue(pin.fields, 'ArrangementPin.x')) !== x) setNodeField(b, pin.id, 'ArrangementPin.x', x);
      if (asNumber(fieldValue(pin.fields, 'ArrangementPin.y')) !== y) setNodeField(b, pin.id, 'ArrangementPin.y', y);
      continue;
    }
    const id = addNode(b, 'ArrangementPin', { 'ArrangementPin.arrangement': token(arrangement), 'ArrangementPin.x': x, 'ArrangementPin.y': y });
    addEdge(b, 'HasArrangementPin', m.id, id);
  }
  return finish(b, moves.length === 1 ? 'move in By network' : 'move selection in By network');
}
