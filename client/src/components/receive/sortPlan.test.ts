import { describe, expect, it } from 'vitest';

import { docsOf, photoOf } from '../../document/docs';
import { edgesOut, findNode, readChassisFields, readDeviceFields } from '../../document/model';
import { notesOf } from '../../document/notes';
import { listStock } from '../../document/stock';
import { undo } from '../../document/undo';
import { closet } from '../verify/fixture';
import { nthName, planSort, SortRefusal, type SortRow } from './sortPlan';

const c = closet();
const photo = (n: number) => ({ name: `received-${n}.jpg`, size: 100 + n, fileId: `${n}`.padStart(32, 'a'), sha256: `${n}`.padStart(64, 'b') });
const row = (entryId: string, serial: string, photos = [photo(1)], note = ''): SortRow => ({ entryId, serial, note, photos });

describe('planSort', () => {
  it('three boxes become one device to place and two spares, each with serial and photo, and Undo takes each step back whole', () => {
    const dev = planSort(c.doc, { kind: 'device', name: 'edge-sw' }, [row('e1', 'FOC2145X0AB', [photo(1), photo(2)], 'dented box')], c.premises, { actor: 'acct-draw' });
    expect(dev.doc.batches.length).toBe(c.doc.batches.length + 1);
    const deviceId = dev.became.get('e1')!;
    expect(deviceId.startsWith('device:')).toBe(true);
    expect(readDeviceFields(findNode(dev.doc, deviceId)!).hostname).toBe('edge-sw');
    const chassis = edgesOut(dev.doc, deviceId, 'HasChassis')[0]!.to;
    expect(readChassisFields(findNode(dev.doc, chassis)!).serial).toBe('FOC2145X0AB');
    expect(photoOf(dev.doc, deviceId)?.fileId).toBe(photo(2).fileId);
    expect(docsOf(dev.doc, deviceId)[0]!.files).toHaveLength(2);
    expect(notesOf(dev.doc, deviceId).map((n) => n.text)).toEqual(['dented box']);

    const spares = planSort(
      dev.doc,
      { kind: 'spare', model: 'EX2300-24P', storeId: c.store, bin: 'Shelf 2' },
      [row('e2', 'FOC2145X0AC', [photo(3)]), row('e3', 'FOC2145X0AD', [photo(4)])],
      c.premises,
      { actor: 'acct-draw' },
    );
    expect(spares.doc.batches.length).toBe(dev.doc.batches.length + 1);
    expect(spares.doc.batches.at(-1)!.label).toBe('sort 2 from Unsorted');
    const items = ['e2', 'e3'].map((e) => listStock(spares.doc).find((i) => i.id === spares.became.get(e))!);
    expect(items.map((i) => [i.part, i.state, i.model, i.serial, i.storeId, i.bin])).toEqual([
      ['device', 'spare', 'EX2300-24P', 'FOC2145X0AC', c.store, 'Shelf 2'],
      ['device', 'spare', 'EX2300-24P', 'FOC2145X0AD', c.store, 'Shelf 2'],
    ]);
    expect(photoOf(spares.doc, items[0]!.id)?.fileId).toBe(photo(3).fileId);
    expect(photoOf(spares.doc, items[1]!.id)?.fileId).toBe(photo(4).fileId);

    // One Undo takes both spares, photos and all, back.
    const back = undo(spares.doc, spares.doc.batches.at(-1)!.id, { actor: 'acct-draw', now: Date.now() });
    expect(items.every((i) => listStock(back).find((x) => x.id === i.id) === undefined)).toBe(true);
    expect(findNode(back, deviceId)?.absentSince).toBeUndefined();
    const gone = undo(back, dev.doc.batches.at(-1)!.id, { actor: 'acct-draw', now: Date.now() });
    expect(findNode(gone, deviceId)?.absentSince).toBeDefined();
  });

  it('many devices at once are numbered, and a part takes its sort', () => {
    const made = planSort(c.doc, { kind: 'device', name: 'ap' }, [row('a', 'S1', []), row('b', '', [])], c.premises);
    expect(['a', 'b'].map((e) => readDeviceFields(findNode(made.doc, made.became.get(e)!)!).hostname)).toEqual(['ap-1', 'ap-2']);
    expect(nthName('ap', 0, 1)).toBe('ap');
    const part = planSort(c.doc, { kind: 'part', part: 'optic', model: 'SFP-10G-LR', storeId: null, bin: '' }, [row('o', 'OPT-77', [])], null);
    const item = listStock(part.doc).find((i) => i.id === part.became.get('o'))!;
    expect([item.part, item.model, item.serial, item.storeId]).toEqual(['optic', 'SFP-10G-LR', 'OPT-77', null]);
  });

  it('refuses in words: no name, nothing chosen, a serial already in stock', () => {
    expect(() => planSort(c.doc, { kind: 'device', name: ' ' }, [row('a', 'S1')], c.premises)).toThrow(SortRefusal);
    expect(() => planSort(c.doc, { kind: 'spare', model: '', storeId: null, bin: '' }, [], c.premises)).toThrow('Choose something');
    expect(() => planSort(c.doc, { kind: 'part', part: 'optic', model: '', storeId: null, bin: '' }, [row('a', 'OPT-1', [])], null)).toThrow('in stock already');
  });
});
