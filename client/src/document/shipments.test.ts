// ADR-0096 (INV-3, #376): an order's trip. On order → shipped → arrived, each one undo step; a device order
// arriving as a device to place; carrier and tracking typed only, and gone once the trip is over.
import { describe, expect, it } from 'vitest';

import { edgesIn, emptyDocument, fieldValue, findNode, asString, type Document } from './model';
import { readPlain, writePlain } from './plain';
import { StockRefusal, addStock, addStore, arriveAsDevice, listStock, markOnOrder, readStockRows, receiveStock, setStockLevel, shipStock, stockItem, stockLevels } from './stock';
import { undo } from './undo';
import { viewOf } from './view';

const NOW = 1_700_000_000_000;
const by = { actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' };
let t = NOW;
const at = () => ({ ...by, now: (t += 1000) });

function ordered(part: 'optic' | 'device' = 'optic', extra: { serial?: string; count?: number } = {}): { doc: Document; id: string; storeId: string } {
  const store = addStore(emptyDocument(), { name: 'Comms cupboard' }, at());
  const made = addStock(store.doc, { part, model: part === 'device' ? 'EX4300-48P' : 'SFP-10G-LR', state: 'on_order', due: '2026-12-15', ...extra }, at());
  return { doc: made.doc, id: made.ids[0]!, storeId: store.id };
}

describe('shipments on spares (ADR-0096)', () => {
  it('on order → shipped → arrived, three undo steps, carrier and tracking only while in transit', () => {
    const { doc, id, storeId } = ordered();
    const batches = doc.batches.length;
    const shipped = shipStock(doc, id, { carrier: 'DHL', tracking: '1Z999AA10123456784', due: '2026-12-18' }, at());
    expect(shipped.batches.length).toBe(batches + 1);
    expect(shipped.batches.at(-1)!.label).toBe('shipped');
    expect(stockItem(shipped, id)).toMatchObject({ state: 'in_transit', carrier: 'DHL', tracking: '1Z999AA10123456784', due: '2026-12-18' });
    const arrived = receiveStock(shipped, id, { storeId, bin: 'bin 4' }, at());
    expect(arrived.batches.length).toBe(batches + 2);
    expect(stockItem(arrived, id)).toMatchObject({ state: 'spare', storeId, bin: 'bin 4', carrier: null, tracking: null, due: null });
    // Undo takes back the arrival alone: the trip's carrier and number come back with it.
    const back = undo(arrived, arrived.batches.at(-1)!.id, at());
    expect(stockItem(back, id)).toMatchObject({ state: 'in_transit', tracking: '1Z999AA10123456784' });
  });

  it('something on order can arrive without being marked shipped; only an order ships, only an order or a shipment arrives', () => {
    const { doc, id } = ordered();
    expect(stockItem(receiveStock(doc, id, {}, at()), id)!.state).toBe('spare');
    const spare = receiveStock(doc, id, {}, at());
    expect(() => shipStock(spare, id, {}, at())).toThrow(StockRefusal);
    expect(() => receiveStock(spare, id, {}, at())).toThrow(/Only something on order or in transit/);
  });

  it('one box of a counted order arrives with its serial; the rest stay in transit; one undo step (VER-6)', () => {
    const { doc, storeId } = ordered();
    const made = addStock(doc, { part: 'device', state: 'on_order', model: 'EX2300-24P', count: 3 }, at());
    const id = made.ids[0]!;
    const shipped = shipStock(made.doc, id, { carrier: 'DHL', tracking: 'AB123' }, at());
    const before = shipped.batches.length;
    const one = receiveStock(shipped, id, { storeId, bin: 'bin 2', count: 1, serial: 'FOC2145X0AB' }, at());
    expect(one.batches.length).toBe(before + 1);
    expect(stockItem(one, id)).toMatchObject({ state: 'in_transit', count: 2, serial: null, carrier: 'DHL', tracking: 'AB123' });
    const arrived = listStock(one).filter((i) => i.serial === 'FOC2145X0AB');
    expect(arrived).toHaveLength(1);
    expect(arrived[0]).toMatchObject({ state: 'spare', count: 1, model: 'EX2300-24P', storeId, bin: 'bin 2', carrier: null, tracking: null });
    // The same serial again is refused, and a serial needs a count of one.
    expect(() => receiveStock(one, id, { count: 1, serial: 'FOC2145X0AB' }, at())).toThrow(/in stock already/);
    expect(() => receiveStock(one, id, { count: 2, serial: 'FOC2145X0AC' }, at())).toThrow(/one at a time/);
    expect(() => receiveStock(one, id, { serial: 'FOC2145X0AC' }, at())).toThrow(/one at a time/);
    // The last one takes the item itself: nothing is left on order.
    const two = receiveStock(one, id, { count: 1, serial: 'FOC2145X0AC' }, at());
    const last = receiveStock(two, id, { count: 1, serial: 'FOC2145X0AD' }, at());
    expect(stockItem(last, id)).toMatchObject({ state: 'spare', count: 1, serial: 'FOC2145X0AD' });
    expect(listStock(last).filter((i) => i.model === 'EX2300-24P' && (i.state === 'in_transit' || i.state === 'on_order'))).toHaveLength(0);
    // Undo of the first arrival brings the order back to three.
    expect(stockItem(undo(one, one.batches.at(-1)!.id, at()), id)).toMatchObject({ count: 3, state: 'in_transit' });
  });

  it('going back to On order from in transit drops the carrier and tracking', () => {
    const { doc, id } = ordered();
    const again = markOnOrder(shipStock(doc, id, { carrier: 'DHL', tracking: 'AB123' }, at()), id, { due: '2026-12-20' }, at());
    expect(stockItem(again, id)).toMatchObject({ state: 'on_order', carrier: null, tracking: null, due: '2026-12-20' });
  });

  it('refuses a carrier or tracking number with a hidden character in it', () => {
    const { doc, id } = ordered();
    expect(() => shipStock(doc, id, { tracking: '1Z999​123' }, at())).toThrow(/hidden or control character/);
    expect(() => shipStock(doc, id, { carrier: 'DH‮L' }, at())).toThrow(StockRefusal);
  });

  it('a device order arrives as a device to place: pinned on the canvas, model and serial carried, the item ended, one undo step', () => {
    const { doc, id } = ordered('device', { serial: 'NX0123456789' });
    const shipped = shipStock(doc, id, { carrier: 'UPS' }, at());
    const batches = shipped.batches.length;
    const out = arriveAsDevice(shipped, id, { x: 120, y: 80 }, at());
    expect(out.doc.batches.length).toBe(batches + 1);
    expect(out.doc.batches.at(-1)!.label).toBe('arrived as a device');
    expect(stockItem(out.doc, id)).toBeNull();
    const chassis = findNode(out.doc, out.chassisId)!;
    expect(asString(fieldValue(chassis.fields, 'Chassis.model'))).toBe('EX4300-48P');
    expect(asString(fieldValue(chassis.fields, 'Chassis.serial'))).toBe('NX0123456789');
    expect(edgesIn(out.doc, out.chassisId, 'HasChassis')[0]!.from).toBe(out.deviceId);
    expect(viewOf(out.doc, []).free.map((f) => f.id)).toContain(out.chassisId);
    const back = undo(out.doc, out.doc.batches.at(-1)!.id, at());
    expect(findNode(back, out.chassisId)?.absentSince).not.toBeUndefined();
    expect(stockItem(back, id)!.state).toBe('in_transit');
  });

  it('a counted device order arrives one device at a time; anything else is refused', () => {
    const { doc, id } = ordered('device', { count: 3 });
    const one = arriveAsDevice(doc, id, { x: 0, y: 0 }, at());
    expect(stockItem(one.doc, id)!.count).toBe(2);
    const optic = ordered('optic');
    expect(() => arriveAsDevice(optic.doc, optic.id, { x: 0, y: 0 }, at())).toThrow(/Only a device/);
  });

  it('the level line counts what is on order and in transit apart; spares alone count toward the level', () => {
    const { doc, id } = ordered();
    let d = setStockLevel(doc, 'SFP-10G-LR', 2, at());
    d = addStock(d, { part: 'optic', model: 'SFP-10G-LR', state: 'on_order' }, at()).doc;
    d = shipStock(d, id, {}, at());
    expect(stockLevels(d)[0]).toMatchObject({ have: 0, onOrder: 1, inTransit: 1 });
  });

  it('a paste or file reads carrier and tracking columns, and In transit as a state', () => {
    const read = readStockRows('Model,Serial,State,Carrier,Tracking number\nSFP-10G-LR,AB1,shipped,DHL,1Z999​AA1\nSFP-10G-SR,AB2,on order,,\n');
    expect(read.skipped).toEqual([]);
    expect(read.rows[0]).toMatchObject({ state: 'in_transit', carrier: 'DHL', tracking: '1Z999AA1' });
    expect(read.rows[1]!.carrier).toBeUndefined();
    const doc = addStock(emptyDocument(), read.rows, at()).doc;
    expect(listStock(doc, { states: ['in_transit'] }).map((i) => i.tracking)).toEqual(['1Z999AA1']);
  });

  it('round-trips through the saved form', () => {
    const { doc, id } = ordered();
    const shipped = shipStock(doc, id, { carrier: 'DHL', tracking: 'JD014600006281234567' }, at());
    const again = readPlain(writePlain(shipped));
    expect(stockItem(again, id)).toMatchObject({ state: 'in_transit', carrier: 'DHL', tracking: 'JD014600006281234567' });
  });
});
