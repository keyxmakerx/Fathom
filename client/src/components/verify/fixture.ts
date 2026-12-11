// A made-up closet for the Verify tests: two racks (one with a shelf), devices with serials, a card,
// a store with stock, and a second premises-free design id. Test support only: nothing in the app imports this.

import { createShelf } from '../../document/commands';
import { fitCard } from '../../document/cards';
import { parseNodeId, text, type Document } from '../../document/model';
import { addStock, addStore } from '../../document/stock';
import { buildEstate, T0 } from '../inventory/testFixture';
import { scanLink } from '../phone/scan';

export const ORIGIN = 'https://fathom.test';
export const DESIGN = 'design-verify';

export interface Closet {
  doc: Document;
  premises: string;
  racks: { r1: string; r2: string };
  chassis: { a: string; b: string; c: string };
  shelf: string;
  card: string;
  store: string;
  stock: { optic: string; leads: string; spare: string };
}

export function closet(): Closet {
  const e = buildEstate({
    site: 'IDF-2',
    racks: [
      { label: 'R1', row: 'Row A' },
      { label: 'R2', row: 'Row A' },
    ],
    devices: [
      { name: 'sw-a', rack: 'R1', u: 40, role: 'switch', serial: 'SN-AAA-1' },
      { name: 'sw-b', rack: 'R1', u: 38, role: 'switch', serial: 'SN-BBB-2' },
      { name: 'fw-c', rack: 'R2', u: 30, role: 'firewall', serial: 'SN-CCC-3' },
    ],
  });
  let doc = createShelf(e.doc, e.rackIds.R1!, { positionU: 10, label: 'Shelf 1', now: T0 });
  const shelf = doc.nodes.find((n) => parseNodeId(n.id).kind === 'PassiveNode')!.id;
  // The editor has no setter for a passive thing's serial yet; the schema has the field, so the fixture writes it.
  doc = {
    ...doc,
    nodes: doc.nodes.map((n) => (n.id === shelf ? { ...n, fields: { ...n.fields, 'PassiveNode.serial': { presence: 'set', prov: n.existence, value: text('SHELF-77') } } } : n)),
  };
  doc = fitCard(doc, e.chassis['sw-a']!, '1', { name: 'Uplink card', serial: 'CARD-9' }, { now: T0 });
  const card = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Card')!.id;
  const store = addStore(doc, { name: 'Spares' });
  const stocked = addStock(store.doc, [
    { part: 'optic', name: 'SFP+ LR', serial: 'OPT-1', storeId: store.id, bin: 'bin 3' },
    { part: 'cable', name: 'Blue lead 2 m', count: 37, storeId: store.id },
    { part: 'card', name: 'Spare line card', serial: 'SPARE-5', storeId: null },
  ]);
  return {
    doc: stocked.doc,
    premises: e.premisesId,
    racks: { r1: e.rackIds.R1!, r2: e.rackIds.R2! },
    chassis: { a: e.chassis['sw-a']!, b: e.chassis['sw-b']!, c: e.chassis['fw-c']! },
    shelf,
    card,
    store: store.id,
    stock: { optic: stocked.ids[0]!, leads: stocked.ids[1]!, spare: stocked.ids[2]! },
  };
}

/** A Fathom label for this origin and design, as a camera reads it. */
export const label = (nodeId: string, designId = DESIGN, origin = ORIGIN): string => scanLink(origin, { designId, nodeId });
