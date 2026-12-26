import { describe, expect, it } from 'vitest';

import { ApiRefusal, refusalFrom } from '../api/errors';
import type { CatalogueModel } from '../api/catalogue';
import { saveRefusalFor } from '../components/design/useDesignSession';
import { connectPorts } from './cables';
import { applyChange, changeOf, type Change } from './change';
import { createRack, placeChassis } from './commands';
import { foldFrom } from './freeform';
import { edgesIn, edgesOut, emptyDocument, findNode, formatNodeId, type Document } from './model';
import { writePlain } from './plain';
import { nodeKindOf } from './liveDoc';
import { leftWholeSentence, namedRefusals, splitRefused, tiedNames } from './refused';
import { setOptic } from './cards';
import { addStock, addStore, removeStock, stockItem, swapFromStock } from './stock';
import { undo } from './undo';
import { newUlid } from './ulid';

const NOW = 1_700_000_000_000;
const by = { actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' };
const at = (n: number) => ({ ...by, now: NOW + n });

const MODEL: CatalogueModel = {
  vendor: 'juniper',
  model: 'EX4300-48P',
  rackUnits: 1,
  reviewedBy: 'reviewer',
  source: { cite: 'cite', readOn: '2026-09-14' },
  psuSlots: [],
  faceplates: [{ face: 'front', portCount: 1, ports: [{ kind: 'RJ45', number: 0, uplink: false, row: 'single', column: 0, groupGapBefore: false }] }],
};

function racked(): { doc: Document; rackId: string } {
  const premisesId = formatNodeId('Premises', newUlid(NOW));
  const empty: Document = { ...emptyDocument(), nodes: [{ id: premisesId, existence: newUlid(NOW), fields: {} }] };
  const doc = createRack(empty, premisesId, { label: 'R1', heightU: 42, unitNumbering: 'ascending', ...at(1) });
  return { doc, rackId: doc.nodes.find((n) => n.id !== premisesId)!.id };
}

const live = (doc: Document, id: string) => {
  const n = findNode(doc, id);
  return n !== undefined && n.absentSince === undefined;
};
const stands = (doc: Document) => [...doc.nodes, ...doc.edges].filter((e) => e.absentSince === undefined).map((e) => e.id);
const added = (change: Change) => change.batch.ops.flatMap((o) => (o.type === 'add_node' ? [o.node] : []));

/** Two spares in a store, added in one step. */
function twoSpares() {
  const store = addStore(racked().doc, { name: 'Cupboard' }, at(10));
  const out = addStock(
    store.doc,
    [
      { part: 'optic', model: 'SFP-10G-SR', serial: 'TEST-1', storeId: store.id, optic: { type: '10GBASE-SR' } },
      { part: 'optic', model: 'SFP-10G-SR', serial: 'TEST-2', storeId: store.id },
    ],
    at(20),
  );
  return { base: store.doc, doc: out.doc, ids: out.ids, storeId: store.id };
}

describe('splitting a refused change (ADR-0111 7.4)', () => {
  it('sends the rest of an arrival, under the same batch, with the refused item’s edges gone', () => {
    const { base, doc, ids, storeId } = twoSpares();
    const change = changeOf(base, doc);
    const split = splitRefused(doc, change, [ids[0]!]);
    expect(split.addsOnly).toBe(true);
    expect(split.leftOut).toEqual([ids[0]]);
    expect(split.rest!.batch.id).toBe(change.batch.id);
    const after = applyChange(base, split.rest!);
    expect(findNode(after, ids[0]!)).toBeUndefined();
    expect(stockItem(after, ids[1]!)).toMatchObject({ serial: 'TEST-2', storeId });
    expect(edgesIn(after, storeId, 'InStore').map((e) => e.from)).toEqual([ids[1]]);
    // Nothing of the left-out item travels: no provenance or value of its own.
    expect(split.rest!.values.length).toBeLessThan(change.values.length);
    expect(split.rest!.provenance.length).toBeLessThan(change.provenance.length);
  });

  it('brings back the good one of one spent and one good id', () => {
    const { doc, ids } = twoSpares();
    const removed = foldFrom(removeStock(removeStock(doc, ids[0]!, at(30)), ids[1]!, at(31)), doc.batches.length);
    const back = undo(removed, removed.batches.at(-1)!.id, at(40));
    const split = splitRefused(back, changeOf(removed, back), [ids[0]!]);
    expect(split.addsOnly).toBe(true);
    const after = applyChange(removed, split.rest!);
    expect(live(after, ids[0]!)).toBe(false);
    expect(live(after, ids[1]!)).toBe(true);
    expect(edgesOut(after, ids[0]!, 'InStore')).toEqual([]);
    expect(edgesOut(after, ids[1]!, 'InStore')).toHaveLength(1);
  });

  it('takes a chassis’s device, ports and cable with it, and keeps the other chassis and the rack', () => {
    const { doc: base, rackId } = racked();
    let doc = placeChassis(base, rackId, MODEL, 4, 'front', at(10));
    doc = placeChassis(doc, rackId, MODEL, 6, 'front', at(20));
    const [first, second] = edgesIn(doc, rackId, 'MountedIn').map((e) => e.from);
    const port = (chassis: string) => edgesOut(doc, chassis, 'HasPort')[0]!.to;
    doc = foldFrom(connectPorts(doc, port(first!), port(second!), {}, at(30)), base.batches.length);
    const change = changeOf(base, doc);
    const split = splitRefused(doc, change, [second!]);
    expect(split.addsOnly).toBe(true);
    const device = (chassis: string) => edgesIn(doc, chassis, 'HasChassis')[0]!.from;
    const cable = edgesIn(doc, port(second!), 'Terminates')[0]!.from;
    expect(new Set(split.leftOut)).toEqual(new Set([second, device(second!), port(second!), cable]));
    expect(tiedNames(doc, split, [{ node: second! }])).toHaveLength(1);
    const after = applyChange(base, split.rest!);
    expect(stands(after)).toEqual(expect.arrayContaining([rackId, first, device(first!), port(first!)]));
    expect(added(split.rest!)).not.toContain(second);
    const gone = new Set(split.leftOut);
    expect(after.edges.filter((e) => gone.has(e.from) || gone.has(e.to))).toEqual([]);
  });

  it('is not an arrival when a fitting is undone after the spare was put back (named test 5)', () => {
    const { doc, ids } = twoSpares();
    const rackId = doc.nodes.find((n) => nodeKindOf(n.id) === 'Rack')!.id;
    const placed = placeChassis(doc, rackId, MODEL, 4, 'front', at(30));
    const chassis = edgesIn(placed, rackId, 'MountedIn')[0]!.from;
    const port = edgesOut(placed, chassis, 'HasPort')[0]!.to;
    const fitted = setOptic(placed, port, { type: '10GBASE-SR', part: 'SFP-10G-SR', serial: 'TEST-OLD' }, at(31));
    const swapped = swapFromStock(fitted, port, ids[0]!, { ...at(40), oldTo: 'spare' });
    expect(live(swapped, ids[0]!)).toBe(false);
    const back = undo(swapped, swapped.batches.at(-1)!.id, at(50));
    const split = splitRefused(back, changeOf(swapped, back), [ids[0]!]);
    expect(split.addsOnly).toBe(false);
  });

  it('is not an arrival when an on-order item ends with a placing (named test 5)', () => {
    const base = racked().doc;
    const onOrder = addStock(base, { part: 'card', model: 'CARD-X', state: 'on_order' }, at(10));
    const ended = removeStock(onOrder.doc, onOrder.ids[0]!, at(20));
    const placed = addStock(ended, { part: 'card', model: 'CARD-X', serial: 'TEST-3' }, at(21));
    const doc = foldFrom(placed.doc, onOrder.doc.batches.length);
    const split = splitRefused(doc, changeOf(onOrder.doc, doc), [placed.ids[0]!]);
    expect(split.addsOnly).toBe(false);
    expect(leftWholeSentence(namedRefusals(doc, [{ node: placed.ids[0]!, why: 'its time ran out' }]), true)).toBe(
      'Nothing was changed. Could not add CARD-X (serial TEST-3) (its time ran out). The same change also removes or alters other things, so none of it was sent.',
    );
  });

  it('gives no rest where the refused item is not one the change brings', () => {
    const { base, doc } = twoSpares();
    expect(splitRefused(doc, changeOf(base, doc), [formatNodeId('StockItem', newUlid(NOW))]).rest).toBeNull();
  });
});

describe('a refusal that names items', () => {
  const body = JSON.stringify({ message: 'some items cannot be placed', refused: [{ node: 'stockitem:x', why: 'spent' }] });

  it('is read from a 422, and every other answer stays the server’s text', async () => {
    const named = await refusalFrom(new Response(body, { status: 422 }));
    expect(named.message).toBe('some items cannot be placed');
    expect(named.refused).toEqual([{ node: 'stockitem:x', why: 'spent' }]);
    const other = await refusalFrom(new Response(body, { status: 409 }));
    expect(other.message).toBe(body);
    expect(other.refused).toBeNull();
    expect((await refusalFrom(new Response('that value is not allowed', { status: 422 }))).refused).toBeNull();
  });

  it('names them when a whole save is refused', () => {
    const { doc, ids } = twoSpares();
    const said = saveRefusalFor(new ApiRefusal(422, 'no', null, [{ node: ids[1]!, why: 'spent' }]), writePlain(doc)) as ApiRefusal;
    expect(said.message).toBe(
      'Not saved. Could not add SFP-10G-SR (serial TEST-2) (spent). Nothing changed since the last save is stored. Reload to go back to the saved design.',
    );
    const plain = new ApiRefusal(409, 'another save landed', null);
    expect(saveRefusalFor(plain, writePlain(doc))).toBe(plain);
  });
});
