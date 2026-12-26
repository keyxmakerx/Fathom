// The warranty end date (ADR-0110): each place it has to travel with the thing, and the copy across.

import { describe, expect, it } from 'vitest';

import type { CatalogueModel } from '../api/catalogue';
import { applyEditorChange } from '../components/design/applyChange';
import { cardsOf, fitCard, opticOf, setOptic } from './cards';
import { createRack, duplicateDevice, placeChassis } from './commands';
import { setFieldValue, type FieldDefView } from './fields';
import { edgesIn, edgesOut, emptyDocument, findNode, formatNodeId, readPhysicalPortFields, type Document } from './model';
import { readPlain, writePlain } from './plain';
import {
  StockRefusal,
  addStock,
  arriveAsDevice,
  copyWarrantyDates,
  describeBox,
  deviceParts,
  lend,
  listStock,
  receiveStock,
  setStockItem,
  setWarrantyEnd,
  stockFromFitted,
  stockItem,
  swapFromStock,
  takeDeviceOutToStock,
  takeOutToStock,
  warrantyCopies,
  warrantyEndOf,
  writeOff,
} from './stock';
import { fitSupply } from './supplies';
import { redo, undo } from './undo';
import { newUlid } from './ulid';

const NOW = 1_700_000_000_000;
const by = { actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV', now: NOW + 100 };

const MODEL: CatalogueModel = {
  vendor: 'juniper',
  model: 'EX4300-48P',
  rackUnits: 1,
  reviewedBy: 'reviewer',
  source: { cite: 'cite', readOn: '2026-09-14' },
  psuSlots: [{ name: 'PSU0', hotSwap: true, face: 'rear', position: { row: 'single', column: 0 } }],
  faceplates: [{ face: 'front', portCount: 2, ports: [0, 1].map((n) => ({ kind: 'RJ45' as const, number: n, uplink: false, row: 'single' as const, column: n, groupGapBefore: false })) }],
};

/** One switch in a rack with a card, a fitted power supply and an optic in port 1. */
function lab() {
  const premisesId = formatNodeId('Premises', newUlid(NOW));
  let doc: Document = {
    ...emptyDocument(),
    nodes: [{ id: premisesId, existence: newUlid(NOW), fields: { 'Premises.label': { presence: 'set', prov: newUlid(NOW), value: 'HQ' } } }],
  };
  doc = createRack(doc, premisesId, { label: 'Rack 2', heightU: 42, unitNumbering: 'ascending', now: NOW });
  const rackId = doc.nodes.find((n) => n.id !== premisesId)!.id;
  doc = placeChassis(doc, rackId, MODEL, 12, 'front', { now: NOW + 1 });
  const chassis = edgesIn(doc, rackId, 'MountedIn')[0]!.from;
  const device = edgesIn(doc, chassis, 'HasChassis')[0]!.from;
  doc = fitCard(doc, chassis, '1', { model: 'LC-4QSFP28' }, by);
  const card = cardsOf(doc, chassis)[0]!.id;
  if (edgesOut(doc, chassis, 'FittedIn').length === 0) doc = fitSupply(doc, chassis, 'PSU0', { model: 'PWR-1' }, by);
  const supply = edgesOut(doc, chassis, 'FittedIn')[0]!.to;
  const port = edgesOut(doc, chassis, 'HasPort').find((e) => readPhysicalPortFields(findNode(doc, e.to)!).label === '1')!.to;
  doc = setOptic(doc, port, { part: 'SFP-10G-SR', serial: 'DEMO-OPT-1' }, by);
  return { doc, chassis, device, card, supply, port };
}

const spares = (doc: Document) => listStock(doc).map((i) => [i.part, i.state, i.warrantyEnd]).sort();
const lastBatch = (doc: Document) => doc.batches.at(-1)!.id;

describe('the date on a spare', () => {
  it('is set, changed, cleared, refused when not a date, and survives the plain file, undo and redo', () => {
    const added = addStock(emptyDocument(), { part: 'device', model: 'EX2300-24P', serial: 'DEMO-SW-0201' }, by);
    const id = added.ids[0]!;
    expect(stockItem(added.doc, id)!.warrantyEnd).toBeNull();
    const set = setStockItem(added.doc, id, { warrantyEnd: '2027-03-19' }, by);
    expect(stockItem(set, id)!.warrantyEnd).toBe('2027-03-19');
    expect(stockItem(readPlain(writePlain(set)), id)!.warrantyEnd).toBe('2027-03-19');
    expect(stockItem(setStockItem(set, id, { bin: 'bin 2' }, by), id)!.warrantyEnd).toBe('2027-03-19');
    expect(stockItem(setStockItem(set, id, { warrantyEnd: null }, by), id)!.warrantyEnd).toBeNull();
    expect(() => setStockItem(set, id, { warrantyEnd: '19 March' }, by)).toThrow(StockRefusal);
    const back = undo(set, lastBatch(set), { ...by, now: NOW + 200 });
    expect(stockItem(back, id)!.warrantyEnd).toBeNull();
    expect(stockItem(redo(back, lastBatch(back), { ...by, now: NOW + 300 }), id)!.warrantyEnd).toBe('2027-03-19');
  });

  it('goes with the ones split off a counted item, and with one received off an order', () => {
    const added = addStock(emptyDocument(), [{ part: 'other', model: 'KIT', count: 3, warrantyEnd: '2027-01-02' }, { part: 'card', model: 'LC', count: 2, state: 'on_order', warrantyEnd: '2027-05-06' }], by);
    const lent = lend(added.doc, added.ids[0]!, { to: 'Sam', count: 1 }, by);
    const off = writeOff(lent, added.ids[0]!, { reason: 'broken', count: 1 }, by);
    const got = receiveStock(off, added.ids[1]!, { count: 1, serial: 'DEMO-1' }, by);
    expect(listStock(got).map((i) => i.warrantyEnd).sort()).toEqual(['2027-01-02', '2027-01-02', '2027-01-02', '2027-05-06', '2027-05-06']);
  });
});

describe('the date on a fitted thing', () => {
  it('is set and cleared on a chassis, a card and a power supply through the editor, and refused elsewhere', () => {
    const { doc, chassis, card, supply, port } = lab();
    for (const id of [chassis, card, supply]) {
      const set = applyEditorChange(doc, { kind: 'warranty', id, value: '2027-03-19' }, [], by).doc;
      expect(warrantyEndOf(set, id)).toBe('2027-03-19');
      expect(set.batches.length).toBe(doc.batches.length + 1);
      expect(warrantyEndOf(undo(set, lastBatch(set), { ...by, now: NOW + 200 }), id)).toBeNull();
      expect(warrantyEndOf(setWarrantyEnd(set, id, null, by), id)).toBeNull();
    }
    expect(() => setWarrantyEnd(doc, port, '2027-03-19', by)).toThrow(StockRefusal);
  });

  it('goes into stock with a part taken out or recorded, and back onto the part a spare is fitted as', () => {
    const { doc, chassis, card, supply } = lab();
    let dated = setWarrantyEnd(doc, card, '2027-01-01', by);
    dated = setWarrantyEnd(dated, supply, '2027-02-02', by);
    const recorded = stockFromFitted(dated, card, 'spare', by);
    expect(stockItem(recorded.doc, recorded.id)!.warrantyEnd).toBe('2027-01-01');
    const out = takeOutToStock(dated, supply, 'spare', by);
    expect(stockItem(out.doc, out.id)!.warrantyEnd).toBe('2027-02-02');

    const added = addStock(dated, [{ part: 'card', model: 'LC-4QSFP28', warrantyEnd: '2028-08-08' }, { part: 'power_supply', model: 'PWR-1' }], by);
    const swapped = swapFromStock(added.doc, card, added.ids[0]!, { ...by, oldTo: 'spare' });
    expect(warrantyEndOf(swapped, card)).toBe('2028-08-08');
    // The old card keeps its own date in stock.
    expect(spares(swapped)).toContainEqual(['card', 'spare', '2027-01-01']);
    // A spare with no date does not inherit the old part's.
    const supplied = swapFromStock(added.doc, supply, added.ids[1]!, { ...by, oldTo: 'spare' });
    expect(warrantyEndOf(supplied, supply)).toBeNull();
    expect(cardsOf(undo(swapped, lastBatch(swapped), { ...by, now: NOW + 200 }), chassis)[0]!.warrantyEnd).toBe('2027-01-01');
  });

  it('is lost by an optic fitted in a port, which has nowhere to keep it', () => {
    const { doc, port } = lab();
    const added = addStock(doc, { part: 'optic', model: 'SFP-10G-SR', serial: 'DEMO-OPT-2', warrantyEnd: '2027-04-04' }, by);
    const swapped = swapFromStock(added.doc, port, added.ids[0]!, { ...by, oldTo: 'spare' });
    expect(opticOf(findNode(swapped, port)!)?.serial).toBe('DEMO-OPT-2');
    expect(spares(swapped)).toEqual([['optic', 'spare', null]]);
  });

  it('goes with a whole device into stock, including a part that has only a date', () => {
    const { doc, chassis, card, supply } = lab();
    let dated = setWarrantyEnd(doc, chassis, '2027-03-19', by);
    const bare = fitCard(dated, chassis, '2', {}, by);
    const blank = cardsOf(bare, chassis).find((c) => c.slot === '2')!.id;
    dated = setWarrantyEnd(bare, blank, '2029-09-09', by);
    dated = setWarrantyEnd(dated, card, '2027-01-01', by);
    dated = setWarrantyEnd(dated, supply, '2027-02-02', by);
    expect(deviceParts(dated, chassis).map((p) => p.id)).toContain(blank);
    const out = takeDeviceOutToStock(dated, chassis, { ...by, state: 'spare' });
    expect(stockItem(out.doc, out.ids[0]!)!.warrantyEnd).toBe('2027-03-19');
    expect(listStock(out.doc).map((i) => i.warrantyEnd).filter(Boolean).sort()).toEqual(['2027-01-01', '2027-02-02', '2027-03-19', '2029-09-09']);
    const back = undo(out.doc, lastBatch(out.doc), { ...by, now: NOW + 200 });
    expect(listStock(back)).toEqual([]);
    expect(warrantyEndOf(back, chassis)).toBe('2027-03-19');
  });

  it('arrives with an ordered device, and on a box described for one', () => {
    const added = addStock(emptyDocument(), { part: 'device', model: 'EX2300-24P', state: 'on_order', warrantyEnd: '2027-03-19' }, by);
    const arrived = arriveAsDevice(added.doc, added.ids[0]!, { x: 0, y: 0 }, by);
    expect(warrantyEndOf(arrived.doc, arrived.chassisId)).toBe('2027-03-19');
    const described = describeBox(arrived.doc, arrived.chassisId, { warrantyEnd: '2028-01-01' }, by);
    expect(warrantyEndOf(described, arrived.chassisId)).toBe('2028-01-01');
    expect(warrantyEndOf(describeBox(described, arrived.chassisId, {}, by), arrived.chassisId)).toBe('2028-01-01');
  });

  it('is not copied to a duplicate, as the serial is not', () => {
    const { doc, chassis } = lab();
    const dated = setWarrantyEnd(doc, chassis, '2027-03-19', by);
    const copy = duplicateDevice(dated, chassis, { ...by, catalogue: [MODEL] });
    expect(warrantyEndOf(copy.doc, copy.chassisId)).toBeNull();
  });
});

const def = (id: string, over: Partial<FieldDefView>): FieldDefView => ({ id, appliesTo: 'part', name: 'Warranty end', type: 'date', choices: [], version: 1, createdBy: '', archived: false, ...over });
const PART = def('01ARZ3NDEKTSV4RRFFQ69G5FB1', {});
const DEVICE = def('01ARZ3NDEKTSV4RRFFQ69G5FB2', { appliesTo: 'device', name: 'WARRANTY ENDS' });
const WORDS = def('01ARZ3NDEKTSV4RRFFQ69G5FB3', { appliesTo: 'device', name: 'Warranty end', type: 'text' });
const OTHER = def('01ARZ3NDEKTSV4RRFFQ69G5FB4', { name: 'Bought' });
const DEFS = [PART, DEVICE, WORDS, OTHER];

/** Two spares and one device with values in the custom fields; one spare already has a date. */
function withFields() {
  const { doc, chassis, device } = lab();
  const added = addStock(doc, [{ part: 'optic', serial: 'A' }, { part: 'optic', serial: 'B', warrantyEnd: '2030-01-01' }, { part: 'optic', serial: 'C' }], by);
  const [a, b, c] = added.ids as [string, string, string];
  let next = setFieldValue(added.doc, a, PART.id, '2027-01-01', DEFS, by);
  next = setFieldValue(next, b, PART.id, '2027-02-02', DEFS, by);
  next = setFieldValue(next, c, OTHER.id, '2027-03-03', DEFS, by);
  next = setFieldValue(next, device, DEVICE.id, '2027-04-04', DEFS, by);
  next = setFieldValue(next, device, WORDS.id, 'next spring', DEFS, by);
  return { doc: next, a, b, c, chassis, device };
}

describe('copying a custom "Warranty end" field across', () => {
  it('fills only blank dates, in one undo step, and leaves the field; then there is nothing left', () => {
    const { doc, a, b, c, chassis } = withFields();
    expect(warrantyCopies(doc, DEFS)).toHaveLength(2);
    const copied = copyWarrantyDates(doc, DEFS, by);
    expect(copied.batches.length).toBe(doc.batches.length + 1);
    expect([stockItem(copied, a)!.warrantyEnd, stockItem(copied, b)!.warrantyEnd, stockItem(copied, c)!.warrantyEnd]).toEqual(['2027-01-01', '2030-01-01', null]);
    expect(warrantyEndOf(copied, chassis)).toBe('2027-04-04');
    expect(copied.nodes.filter((n) => n.id.startsWith('field-value:') && n.absentSince === undefined)).toHaveLength(5);
    expect(warrantyCopies(copied, DEFS)).toEqual([]);
    expect(copyWarrantyDates(copied, DEFS, by)).toBe(copied);
    const back = undo(copied, lastBatch(copied), { ...by, now: NOW + 200 });
    expect(warrantyCopies(back, DEFS)).toHaveLength(2);
  });

  it('reads nothing from a text field, an archived one or another name', () => {
    const { doc } = withFields();
    expect(warrantyCopies(doc, [WORDS, OTHER, { ...PART, archived: true }])).toEqual([]);
  });

  it('gives each unit of a stack the date its device held', () => {
    const { doc, chassis, device } = withFields();
    const second = formatNodeId('Chassis', newUlid(NOW + 5));
    const prov = findNode(doc, chassis)!.existence;
    const stack: Document = {
      ...doc,
      nodes: [...doc.nodes, { id: second, existence: prov, fields: {} }],
      edges: [...doc.edges, { ...edgesIn(doc, chassis, 'HasChassis')[0]!, id: `has-chassis:${newUlid(NOW + 6)}`, from: device, to: second }],
    };
    expect(warrantyCopies(stack, [DEVICE]).map((x) => x.id).sort()).toEqual([chassis, second].sort());
  });
});
