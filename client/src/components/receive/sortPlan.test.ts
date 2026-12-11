import { describe, expect, it } from 'vitest';

import { docsOf, photoOf } from '../../document/docs';
import { edgesOut, findNode, readChassisFields, readDeviceFields } from '../../document/model';
import { notesOf } from '../../document/notes';
import { listStock } from '../../document/stock';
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

  it('refuses in words: no name, nothing chosen, a serial already in stock', () => {
    expect(() => planSort(c.doc, targets({ device: { name: ' ' } }), [row('a', 'S1', [], '', 'device')], c.premises)).toThrow(SortRefusal);
    expect(() => planSort(c.doc, targets(), [], c.premises)).toThrow('Choose something');
    expect(() => planSort(c.doc, targets(), [row('a', 'OPT-1', [], '', 'part')], null)).toThrow('in stock already');
  });
});
