// ADR-0110: missing and written off. Made-up values only.

import { describe, expect, it } from 'vitest';

import type { CatalogueModel } from '../api/catalogue';
import { connectPorts } from './cables';
import { cardsOf, fitCard, setCardField, setOptic } from './cards';
import { createRack, placeChassis, removeChassis } from './commands';
import { addDoc, docsOf } from './docs';
import { setDeviceField } from './edit';
import { fieldsOf, setFieldValue, type FieldDefView } from './fields';
import { edgesIn, edgesOut, emptyDocument, findNode, formatNodeId, readPhysicalPortFields, type Document } from './model';
import { readPlain, writePlain } from './plain';
import { setSupplyField } from './supplies';
import {
  StockRefusal,
  addStock,
  addStore,
  arriveAsDevice,
  backToSpare,
  belowMinimum,
  deviceParts,
  fittedMissing,
  markMissing,
  markOnOrder,
  missingSinceOf,
  offReasonWords,
  readStockRows,
  setMissing,
  setStockLevel,
  sparesFor,
  stockItem,
  listStock,
  takeDeviceOutToStock,
  takeOutToStock,
  writeOff,
} from './stock';
import { undo } from './undo';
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

const DEF: FieldDefView = { id: '01ARZ3NDEKTSV4RRFFQ69G5FB0', appliesTo: 'device', name: 'Owner', type: 'text', choices: [], version: 1, createdBy: '', archived: false };

/** A rack "Rack 2" with two switches cabled together, the first with a card, a supply serial and an optic. */
function lab() {
  const premisesId = formatNodeId('Premises', newUlid(NOW));
  let doc: Document = {
    ...emptyDocument(),
    nodes: [{ id: premisesId, existence: newUlid(NOW), fields: { 'Premises.label': { presence: 'set', prov: newUlid(NOW), value: 'HQ' } } }],
  };
  doc = createRack(doc, premisesId, { label: 'Rack 2', heightU: 42, unitNumbering: 'ascending', now: NOW });
  const rackId = doc.nodes.find((n) => n.id !== premisesId)!.id;
  doc = placeChassis(doc, rackId, MODEL, 12, 'front', { now: NOW + 1 });
  doc = placeChassis(doc, rackId, MODEL, 20, 'front', { now: NOW + 2 });
  const at = (u: number): string =>
    edgesIn(doc, rackId, 'MountedIn').find((e) => JSON.stringify(e.fields).includes(`"value":${u}`))!.from;
  const chassis = at(12);
  const other = at(20);
  const device = edgesIn(doc, chassis, 'HasChassis')[0]!.from;
  doc = setDeviceField(doc, device, 'hostname', 'core-sw1', by);
  doc = setDeviceField(doc, device, 'os_version', '21.4R3', by);
  const port = (c: string, label: string) => edgesOut(doc, c, 'HasPort').find((e) => readPhysicalPortFields(findNode(doc, e.to)!).label === label)!.to;
  doc = connectPorts(doc, port(chassis, '0'), port(other, '0'), {}, by);
  doc = fitCard(doc, chassis, '1', { model: 'EX-UM-4X4SFP', serial: 'DEMO-CARD-0001' }, by);
  const supply = edgesOut(doc, chassis, 'FittedIn')[0]!.to;
  doc = setSupplyField(doc, supply, 'serial', 'DEMO-PSU-0001', by);
  doc = setOptic(doc, port(chassis, '1'), { part: 'SFP-10G-SR', serial: 'DEMO-OPT-0001' }, by);
  doc = setFieldValue(doc, device, DEF.id, 'Network team', [DEF], by);
  const paged = addDoc(doc, { kind: 'thing', id: device }, { title: 'Core notes', body: 'DEMO', how: 'typed' }, by);
  doc = paged.doc;
  const card = cardsOf(doc, chassis)[0]!.id;
  return { doc, chassis, other, device, card, supply, docId: paged.id, optic: port(chassis, '1'), rackId };
}

/** What is live, with every set value: two documents that read the same are equal here. */
function shape(doc: Document) {
  const fields = (f: Document['nodes'][number]['fields']) =>
    Object.entries(f)
      .flatMap(([k, e]) => (e.presence === 'set' ? [`${k}=${JSON.stringify(e.value)}`] : []))
      .sort();
  return {
    nodes: doc.nodes.filter((n) => n.absentSince === undefined).map((n) => [n.id, fields(n.fields)]).sort(),
    edges: doc.edges.filter((e) => e.absentSince === undefined).map((e) => [e.id, e.from, e.to]).sort(),
  };
}

const undoLast = (doc: Document): Document => undo(doc, doc.batches.at(-1)!.id, { ...by, now: NOW + 500 });

const spares = () => {
  const made = addStock(
    emptyDocument(),
    [
      { part: 'device', model: 'EX4300-48P', serial: 'DEMO-SW-0101' },
      { part: 'optic', model: 'SFP-10G-SR', count: 5 },
    ],
    by,
  );
  return { doc: made.doc, ids: made.ids };
};

describe('writing off', () => {
  it('needs a reason, records it, and reads as written off', () => {
    const { doc, ids } = spares();
    expect(() => writeOff(doc, ids[0]!, {} as never, by)).toThrow('Say why');
    const out = writeOff(doc, ids[0]!, { reason: 'sold', note: 'Sold to a reseller', wiped: 'yes' }, by);
    expect(out.batches.length).toBe(doc.batches.length + 1);
    expect(stockItem(out, ids[0]!)).toMatchObject({ state: 'retired', offReason: 'sold', wiped: 'yes', note: 'Sold to a reseller' });
    expect(offReasonWords(stockItem(out, ids[0]!)!)).toBe('Written off: sold');
    expect(offReasonWords({ offReason: null })).toBe('Written off, no reason recorded');
    expect(shape(undoLast(out))).toEqual(shape(doc));
    expect(() => readPlain(writePlain(out))).not.toThrow();
  });

  it('takes some of a counted item, leaving the rest a spare', () => {
    const { doc, ids } = spares();
    const out = writeOff(doc, ids[1]!, { reason: 'broken', count: 2 }, by);
    expect(listStock(out, { parts: ['optic'] }).map((i) => [i.state, i.count, i.offReason])).toEqual(
      expect.arrayContaining([
        ['spare', 3, null],
        ['retired', 2, 'broken'],
      ]),
    );
  });

  it('brings it back, clearing why, wiped and the missing day', () => {
    const { doc, ids } = spares();
    const back = backToSpare(writeOff(doc, ids[0]!, { reason: 'lost', wiped: 'no' }, by), ids[0]!, by);
    expect(stockItem(back, ids[0]!)).toMatchObject({ state: 'spare', offReason: null, wiped: null, missingSince: null });
    const gone = markMissing(back, ids[0]!, by);
    expect(stockItem(gone, ids[0]!)).toMatchObject({ state: 'missing', missingSince: '2023-11-14' });
    expect(stockItem(backToSpare(gone, ids[0]!, by), ids[0]!)).toMatchObject({ state: 'spare', missingSince: null });
    expect(stockItem(markOnOrder(gone, ids[0]!, {}, by), ids[0]!)!.missingSince).toBeNull();
    expect(stockItem(writeOff(gone, ids[0]!, { reason: 'stolen' }, by), ids[0]!)).toMatchObject({ offReason: 'stolen', missingSince: null });
    expect(() => markMissing(writeOff(doc, ids[0]!, { reason: 'sold' }, by), ids[0]!, by)).toThrow(StockRefusal);
  });

  it('never counts a missing or written off item as a spare', () => {
    const { doc, ids } = spares();
    const { doc: d, chassis } = lab();
    let levelled = setStockLevel(doc, 'SFP-10G-SR', 5, by);
    expect(belowMinimum(levelled)).toEqual([]);
    levelled = markMissing(levelled, ids[1]!, by);
    expect(belowMinimum(levelled).map((l) => [l.model, l.have])).toEqual([['SFP-10G-SR', 0]]);

    const optic = edgesOut(d, chassis, 'HasPort').map((e) => e.to).find((p) => deviceParts(d, chassis).some((x) => x.id === p))!;
    const withSpare = addStock(d, { part: 'optic', model: 'SFP-10G-SR', serial: 'DEMO-OPT-0002' }, by);
    expect(sparesFor(withSpare.doc, optic)).toHaveLength(1);
    expect(sparesFor(markMissing(withSpare.doc, withSpare.ids[0]!, by), optic)).toEqual([]);
    expect(sparesFor(writeOff(withSpare.doc, withSpare.ids[0]!, { reason: 'broken' }, by), optic)).toEqual([]);
  });

  it('says what a held serial is, and reads the words a pasted list uses', () => {
    const { doc, ids } = spares();
    const off = writeOff(doc, ids[0]!, { reason: 'sold' }, by);
    expect(() => addStock(off, { part: 'device', serial: 'DEMO-SW-0101' }, by)).toThrow('DEMO-SW-0101 is written off already.');
    expect(() => addStock(markMissing(doc, ids[0]!, by), { part: 'device', serial: 'DEMO-SW-0101' }, by)).toThrow('marked missing already');
    const read = readStockRows('model,serial,state,condition\nA1,S1,written off,refurb\nA2,S2,scrapped,New\nA3,S3,missing,\nA4,S4,lost,odd');
    expect(read.rows.map((r) => [r.state, r.condition, r.missingSince])).toEqual([
      ['retired', 'refurbished', undefined],
      ['retired', 'new', undefined],
      ['missing', undefined, undefined],
      ['missing', undefined, undefined],
    ]);
  });

  it('carries condition onto a device that arrives', () => {
    const made = addStock(emptyDocument(), { part: 'device', model: 'EX4300-48P', state: 'on_order', condition: 'used' }, by);
    const arrived = arriveAsDevice(made.doc, made.ids[0]!, { x: 0, y: 0 }, by);
    expect(JSON.stringify(findNode(arrived.doc, arrived.chassisId)!.fields['Chassis.condition'])).toContain('"used"');
  });
});

describe('a whole device out of the drawing', () => {
  it('lists the fitted parts that have a model or a serial', () => {
    const { doc, chassis } = lab();
    expect(deviceParts(doc, chassis).map((p) => [p.part, p.serial]).sort()).toEqual([
      ['card', 'DEMO-CARD-0001'],
      ['optic', 'DEMO-OPT-0001'],
      ['power_supply', 'DEMO-PSU-0001'],
    ]);
  });

  it('writes it off with its cables gone, its record kept, and one undo restores everything', () => {
    const { doc, chassis, device, card, docId } = lab();
    expect(edgesOut(doc, chassis, 'HasPort').flatMap((e) => edgesIn(doc, e.to, 'Terminates'))).toHaveLength(1);
    const parts = deviceParts(doc, chassis);
    const kept = parts.find((p) => p.id === card)!;
    const out = takeDeviceOutToStock(doc, chassis, { ...by, state: 'retired', reason: 'recycled', wiped: 'yes', note: 'Old core', parts: { [kept.id]: 'keep' } });
    expect(out.doc.batches.length).toBe(doc.batches.length + 1);
    expect(out.doc.batches.at(-1)!.label).toBe('write off');
    expect(findNode(out.doc, chassis)!.absentSince).toBeDefined();
    expect(out.doc.nodes.filter((n) => n.id.startsWith('cable:') && n.absentSince === undefined)).toEqual([]);
    const item = stockItem(out.doc, out.ids[0]!)!;
    expect(item).toMatchObject({
      part: 'device',
      state: 'retired',
      model: 'EX4300-48P',
      name: 'core-sw1',
      version: '21.4R3',
      offReason: 'recycled',
      wiped: 'yes',
      note: 'Old core',
      cameFrom: 'Rack 2 · U12',
    });
    expect(listStock(out.doc).filter((i) => i.part !== 'device').map((i) => [i.serial, i.state, i.offReason]).sort()).toEqual([
      ['DEMO-CARD-0001', 'spare', null],
      ['DEMO-OPT-0001', 'retired', 'recycled'],
      ['DEMO-PSU-0001', 'retired', 'recycled'],
    ]);
    expect(docsOf(out.doc, out.ids[0]!).map((d) => d.id)).toEqual([docId]);
    expect(docsOf(out.doc, device)).toEqual([]);
    expect(fieldsOf(out.doc, out.ids[0]!, [DEF]).map((r) => r.value)).toEqual(['Network team']);
    expect(() => readPlain(writePlain(out.doc))).not.toThrow();
    const back = undoLast(out.doc);
    expect(shape(back)).toEqual(shape(doc));
    // The same cables and cards the plain removal takes are the ones this takes.
    expect(removeChassis(doc, chassis, by).nodes.filter((n) => n.absentSince !== undefined).length).toBeLessThanOrEqual(
      out.doc.nodes.filter((n) => n.absentSince !== undefined).length,
    );
  });

  it('keeps it and its parts as spares', () => {
    const { doc, chassis } = lab();
    const out = takeDeviceOutToStock(doc, chassis, { ...by, state: 'spare' });
    expect(out.doc.batches.at(-1)!.label).toBe('take out into stock');
    expect(listStock(out.doc).map((i) => i.state)).toEqual(['spare', 'spare', 'spare', 'spare']);
    expect(stockItem(out.doc, out.ids[0]!)).toMatchObject({ offReason: null, wiped: null });
    expect(shape(undoLast(out.doc))).toEqual(shape(doc));
    expect(() => takeDeviceOutToStock(doc, chassis, { ...by, state: 'retired' })).toThrow('Say why');
  });

  it("writes off one unit of a pair and leaves the other, its cables and the device's papers", () => {
    const { doc: two, chassis, other } = lab();
    // The two switches as one device with two units, as an HA pair or a stack is.
    const deviceId = edgesIn(two, chassis, 'HasChassis')[0]!.from;
    const loose = edgesIn(two, other, 'HasChassis')[0]!;
    const pair: Document = { ...two, edges: two.edges.map((e) => (e.id === loose.id ? { ...e, from: deviceId } : e)) };
    const papers = docsOf(pair, deviceId).length;

    const out = takeDeviceOutToStock(pair, chassis, { ...by, state: 'retired', reason: 'broken', onlyThisUnit: true });
    expect(out.ids).toHaveLength(1);
    expect(findNode(out.doc, chassis)?.absentSince).toBeDefined();
    expect(findNode(out.doc, other)?.absentSince).toBeUndefined();
    expect(findNode(out.doc, deviceId)?.absentSince).toBeUndefined();
    expect(docsOf(out.doc, deviceId)).toHaveLength(papers);
    expect(docsOf(out.doc, out.ids[0]!)).toHaveLength(0);
    expect(listStock(out.doc, { states: ['spare'] })).toEqual([]);
    expect(out.doc.batches.length).toBe(pair.batches.length + 1);
    expect(shape(undoLast(out.doc))).toEqual(shape(pair));

    const all = takeDeviceOutToStock(pair, chassis, { ...by, state: 'retired', reason: 'broken' });
    expect(all.ids).toHaveLength(2);
    expect(findNode(all.doc, deviceId)?.absentSince).toBeDefined();
  });

  it('writes one card off in one step', () => {
    const { doc, card } = lab();
    const out = takeOutToStock(doc, card, 'retired', { ...by, reason: 'broken', note: 'Bent pins' });
    expect(out.doc.batches.length).toBe(doc.batches.length + 1);
    expect(stockItem(out.doc, out.id)).toMatchObject({ state: 'retired', offReason: 'broken', note: 'Bent pins' });
    expect(shape(undoLast(out.doc))).toEqual(shape(doc));
  });
});

describe('not found since', () => {
  it('marks what is fitted, lists it with where it was, and clears on Found it', () => {
    const { doc, chassis, card, supply } = lab();
    let d = setMissing(doc, chassis, '2026-12-01', by);
    d = setMissing(d, card, '2026-12-02', by);
    d = setMissing(d, supply, '2026-12-03', by);
    expect(missingSinceOf(d, chassis)).toBe('2026-12-01');
    expect(fittedMissing(d).map((m) => [m.kind, m.title, m.where, m.since])).toEqual([
      ['Chassis', 'core-sw1', 'Rack 2 · U12', '2026-12-01'],
      ['Card', 'EX-UM-4X4SFP', 'core-sw1 · slot 1', '2026-12-02'],
      ['PowerSupply', 'Power supply', 'core-sw1 · power PSU0', '2026-12-03'],
    ]);
    expect(findNode(d, chassis)!.absentSince).toBeUndefined();
    expect(setMissing(d, chassis, '2026-12-01', by)).toBe(d);
    expect(missingSinceOf(setMissing(d, chassis, null, by), chassis)).toBeNull();
    expect(shape(undoLast(setMissing(doc, chassis, '2026-12-01', by)))).toEqual(shape(doc));
    expect(() => setMissing(doc, chassis, 'yesterday', by)).toThrow('not a date');
    expect(() => readPlain(writePlain(d))).not.toThrow();
  });

  it('a new serial on a card is not the missing one', () => {
    const { doc, card } = lab();
    const d = setMissing(doc, card, '2026-12-02', by);
    expect(missingSinceOf(setCardField(d, card, 'name', 'Uplink', by), card)).toBe('2026-12-02');
  });

  it('a store keeps a missing item, not counted on hand', () => {
    const store = addStore(emptyDocument(), { name: 'Cupboard' }, by);
    const made = addStock(store.doc, { part: 'optic', serial: 'DEMO-OPT-0009', storeId: store.id }, by);
    const gone = markMissing(made.doc, made.ids[0]!, by);
    expect(stockItem(gone, made.ids[0]!)!.storeId).toBe(store.id);
  });
});
