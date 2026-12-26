import { describe, expect, it } from 'vitest';

import { docsOf, photoOf } from '../../document/docs';
import { edgesOut, findNode, readChassisFields, readDeviceFields } from '../../document/model';
import { notesOf } from '../../document/notes';
import { addStock, listStock, shipStock, stockItem } from '../../document/stock';
import { undo } from '../../document/undo';
import { closet } from '../verify/fixture';
import { nthName, planSort, SortRefusal, type SortKind, type SortRow, type SortTargets } from './sortPlan';

const c = closet();
const photo = (n: number) => ({ name: `received-${n}.jpg`, size: 100 + n, fileId: `${n}`.padStart(32, 'a'), sha256: `${n}`.padStart(64, 'b') });
const row = (entryId: string, serial: string, photos = [photo(1)], note = '', kind: SortKind = 'spare'): SortRow => ({ entryId, kind, serial, note, photos });
const targets = (over: Partial<SortTargets> = {}): SortTargets => ({
  device: { name: 'edge-sw' },
  spare: { model: 'EX2300-24P' },
  part: { part: 'optic', model: 'SFP-10G-LR' },
  storeId: c.store,
  bin: 'Shelf 2',
  ...over,
});

describe('planSort', () => {
  it('three boxes become one device to place and two spares in ONE undo step, each with serial and photo', () => {
    const made = planSort(
      c.doc,
      targets(),
      [row('e1', 'FOC2145X0AB', [photo(1), photo(2)], 'dented box', 'device'), row('e2', 'FOC2145X0AC', [photo(3)]), row('e3', 'FOC2145X0AD', [photo(4)])],
      c.premises,
      { actor: 'acct-draw' },
    );
    expect(made.doc.batches.length).toBe(c.doc.batches.length + 1);
    expect(made.doc.batches.at(-1)!.label).toBe('sort 3 from Unsorted');

    const deviceId = made.became.get('e1')!;
    expect(deviceId.startsWith('device:')).toBe(true);
    expect(readDeviceFields(findNode(made.doc, deviceId)!).hostname).toBe('edge-sw');
    const chassis = edgesOut(made.doc, deviceId, 'HasChassis')[0]!.to;
    expect(readChassisFields(findNode(made.doc, chassis)!).serial).toBe('FOC2145X0AB');
    // Both photos are kept; they land in the same instant, so either may lead.
    expect([photo(1).fileId, photo(2).fileId]).toContain(photoOf(made.doc, deviceId)?.fileId);
    expect(docsOf(made.doc, deviceId)[0]!.files.map((f) => f.fileId).sort()).toEqual([photo(1).fileId, photo(2).fileId].sort());
    expect(notesOf(made.doc, deviceId).map((n) => n.text)).toEqual(['dented box']);

    const items = ['e2', 'e3'].map((e) => listStock(made.doc).find((i) => i.id === made.became.get(e))!);
    expect(items.map((i) => [i.part, i.state, i.model, i.serial, i.storeId, i.bin])).toEqual([
      ['device', 'spare', 'EX2300-24P', 'FOC2145X0AC', c.store, 'Shelf 2'],
      ['device', 'spare', 'EX2300-24P', 'FOC2145X0AD', c.store, 'Shelf 2'],
    ]);
    expect(photoOf(made.doc, items[0]!.id)?.fileId).toBe(photo(3).fileId);
    expect(photoOf(made.doc, items[1]!.id)?.fileId).toBe(photo(4).fileId);

    // One Undo takes all three, photos and all, back.
    const back = undo(made.doc, made.doc.batches.at(-1)!.id, { actor: 'acct-draw', now: Date.now() });
    expect(findNode(back, deviceId)?.absentSince).toBeDefined();
    expect(items.every((i) => listStock(back).find((x) => x.id === i.id) === undefined)).toBe(true);
  });

  it('many devices at once are numbered, and a part takes its sort', () => {
    const made = planSort(c.doc, targets({ device: { name: 'ap' } }), [row('a', 'S1', [], '', 'device'), row('b', '', [], '', 'device')], c.premises);
    expect(['a', 'b'].map((e) => readDeviceFields(findNode(made.doc, made.became.get(e)!)!).hostname)).toEqual(['ap-1', 'ap-2']);
    expect(nthName('ap', 0, 1)).toBe('ap');
    const part = planSort(c.doc, targets({ storeId: null, bin: '' }), [row('o', 'OPT-77', [], '', 'part')], null);
    const item = listStock(part.doc).find((i) => i.id === part.became.get('o'))!;
    expect([item.part, item.model, item.serial, item.storeId]).toEqual(['optic', 'SFP-10G-LR', 'OPT-77', null]);
  });

  it('boxes from an order arrive off it: one device and two spares, with serials, the order emptied, in ONE undo step (VER-6)', () => {
    const by = { actor: 'acct-draw' };
    const ordered = addStock(c.doc, { part: 'device', state: 'on_order', model: 'EX4300-48P', count: 3, storeId: c.store }, by);
    const order = ordered.ids[0]!;
    const shipped = shipStock(ordered.doc, order, { carrier: 'DHL', tracking: '1Z999' }, by);
    const from = (r: SortRow): SortRow => ({ ...r, order });
    const made = planSort(
      shipped,
      targets({ spare: { model: 'typed-but-not-used' } }),
      [from(row('e1', 'ORD-0001', [photo(1)], 'top box', 'device')), from(row('e2', 'ORD-0002', [photo(2)])), from(row('e3', 'ORD-0003', [photo(3)]))],
      c.premises,
      by,
    );
    expect(made.doc.batches.length).toBe(shipped.batches.length + 1);
    const deviceId = made.became.get('e1')!;
    expect(readDeviceFields(findNode(made.doc, deviceId)!).hostname).toBe('edge-sw');
    const chassis = findNode(made.doc, edgesOut(made.doc, deviceId, 'HasChassis')[0]!.to)!;
    expect([readChassisFields(chassis).model, readChassisFields(chassis).serial]).toEqual(['EX4300-48P', 'ORD-0001']);
    expect(notesOf(made.doc, deviceId).map((n) => n.text)).toEqual(['top box']);
    expect(photoOf(made.doc, deviceId)?.fileId).toBe(photo(1).fileId);
    const spares = ['e2', 'e3'].map((e) => stockItem(made.doc, made.became.get(e)!)!);
    expect(spares.map((i) => [i.state, i.model, i.serial, i.storeId, i.bin, i.carrier])).toEqual([
      ['spare', 'EX4300-48P', 'ORD-0002', c.store, 'Shelf 2', null],
      ['spare', 'EX4300-48P', 'ORD-0003', c.store, 'Shelf 2', null],
    ]);
    expect(photoOf(made.doc, spares[1]!.id)?.fileId).toBe(photo(3).fileId);
    // Nothing of the order is left to come.
    expect(listStock(made.doc).filter((i) => i.state === 'in_transit' || i.state === 'on_order')).toHaveLength(0);
    // One Undo puts the order back as it was: three in transit with DHL.
    const back = undo(made.doc, made.doc.batches.at(-1)!.id, { ...by, now: Date.now() });
    expect(stockItem(back, order)).toMatchObject({ state: 'in_transit', count: 3, carrier: 'DHL', serial: null });
    expect(findNode(back, deviceId)?.absentSince).toBeDefined();
  });

  it('a warranty date typed on what was drawn as coming goes to the bought unit that ends it (ADR-0110)', () => {
    const by = { actor: 'acct-draw' };
    const ordered = addStock(c.doc, { part: 'device', state: 'on_order', model: 'EX4300-48P', count: 2, warrantyEnd: '2027-03-19' }, by);
    const unit = (node: string, r: SortRow): SortRow => ({ ...r, purchase: { node, model: 'EX4300-48P', part: '', condition: null, ordered: ordered.ids[0]! } });
    const made = planSort(
      ordered.doc,
      targets(),
      [unit('chassis:01ARZ3NDEKTSV4RRFFQ69G5FC1', row('e1', 'ORD-1', [], '', 'device')), unit('stock-item:01ARZ3NDEKTSV4RRFFQ69G5FC2', row('e2', 'ORD-2', []))],
      c.premises,
      by,
    );
    const chassis = findNode(made.doc, 'chassis:01ARZ3NDEKTSV4RRFFQ69G5FC1')!;
    expect(chassis.fields['Chassis.warranty_end']).toMatchObject({ value: '2027-03-19' });
    expect(stockItem(made.doc, made.became.get('e2')!)!.warrantyEnd).toBe('2027-03-19');
  });

  it('a box whose order has already all arrived is made as any other box', () => {
    const by = { actor: 'acct-draw' };
    const ordered = addStock(c.doc, { part: 'optic', state: 'on_order', model: 'SFP-10G-SR' }, by);
    const order = ordered.ids[0]!;
    const made = planSort(ordered.doc, targets(), [{ ...row('a', 'ONE-1', []), order }, { ...row('b', 'TWO-2', []), order }], null, by);
    const [a, b] = ['a', 'b'].map((e) => stockItem(made.doc, made.became.get(e)!)!);
    expect([a!.id, a!.model, a!.serial]).toEqual([order, 'SFP-10G-SR', 'ONE-1']);
    expect([b!.model, b!.serial, b!.part]).toEqual(['EX2300-24P', 'TWO-2', 'device']);
  });

  it('refuses in words: no name, nothing chosen, a serial already in stock', () => {
    expect(() => planSort(c.doc, targets({ device: { name: ' ' } }), [row('a', 'S1', [], '', 'device')], c.premises)).toThrow(SortRefusal);
    expect(() => planSort(c.doc, targets(), [], c.premises)).toThrow('Choose something');
    expect(() => planSort(c.doc, targets(), [row('a', 'OPT-1', [], '', 'part')], null)).toThrow('in stock already');
  });
});
