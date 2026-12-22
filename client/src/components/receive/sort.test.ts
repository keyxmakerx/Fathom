import { describe, expect, it } from 'vitest';

import type { StoredFile } from '../../api/files';
import type { EntryView } from '../../api/unsorted';
import type { Document } from '../../document/model';
import { listStock } from '../../document/stock';
import { closet } from '../verify/fixture';
import type { Refused } from '../verify/useCounts';
import { sortInto } from './sort';

const c = closet();
const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3]);
const entry = (id: string, read: string, photos: number): EntryView => ({
  id,
  addedBy: 'acct-ann',
  addedByName: 'Ann',
  createdAt: 1,
  place: null,
  countId: null,
  scannedByName: null,
  state: 'waiting',
  became: null,
  decidedBy: null,
  decidedAt: null,
  version: 2,
  photos,
  read,
  note: '',
  order: null,
});

function rig(opts: { apply?: { refused: string }; sort?: Refused; photo?: Refused } = {}) {
  const calls: string[] = [];
  let live: Document = c.doc;
  const deps = {
    store: {
      photo: async (e: Pick<EntryView, 'id'>, slot: 1 | 2) => {
        calls.push(`photo:${e.id}:${slot}`);
        return opts.photo ?? PNG;
      },
      sort: async (list: ReadonlyArray<{ id: string; version: number; became: string }>) => {
        calls.push(`sort:${list.map((x) => `${x.id}@${x.version}>${x.became.split(':')[0]}`).join(',')}`);
        return opts.sort ?? list.map((x) => ({ ...entry(x.id, '', 0), state: 'sorted' as const, became: x.became }));
      },
    },
    getDoc: () => live,
    premisesId: c.premises,
    actor: 'acct-draw',
    storeFile: async (bytes: Uint8Array): Promise<StoredFile> => {
      calls.push(`store:${bytes.length}`);
      return { fileId: 'f'.repeat(32), media: 'image', sha256: 'a'.repeat(64), size: bytes.length };
    },
    apply: async (next: Document) => {
      calls.push('apply');
      if (!opts.apply) live = next;
      return opts.apply;
    },
  };
  return { deps, calls, doc: () => live };
}

const targets = { device: { name: 'edge' }, spare: { model: 'EX2300' }, part: { part: 'optic' as const, model: '' }, storeId: null, bin: '' };

describe('sortInto', () => {
  it('copies the photos into the design, saves one edit, then marks the entries sorted', async () => {
    const r = rig();
    const out = await sortInto(r.deps, targets, [
      { entry: entry('e1', 'SN-1', 2), kind: 'device', serial: 'SN-1' },
      { entry: entry('e2', 'SN-2', 0), kind: 'spare', serial: 'SN-2b' },
    ]);
    expect(out.ok).toBe(true);
    expect(r.calls).toEqual(['photo:e1:1', 'store:11', 'photo:e1:2', 'store:11', 'apply', 'sort:e1@2>device,e2@2>stock-item']);
    expect(listStock(r.doc()).map((i) => i.serial)).toContain('SN-2b');
  });

  it('marks nothing when the save fails, and says so', async () => {
    const r = rig({ apply: { refused: 'Offline.' } });
    const out = await sortInto(r.deps, targets, [{ entry: entry('e1', 'SN-1', 0), kind: 'spare' as const, serial: 'SN-1' }]);
    expect(out).toEqual({ ok: false, message: 'The edit could not be saved, so nothing was sorted. Offline.' });
    expect(r.calls).toEqual(['apply']);
  });

  it('changes nothing when a photo cannot be read', async () => {
    const r = rig({ photo: { refused: 'Gone.' } });
    const out = await sortInto(r.deps, targets, [{ entry: entry('e1', 'SN-1', 1), kind: 'spare' as const, serial: 'SN-1' }]);
    expect(out.ok).toBe(false);
    expect(r.calls).toEqual(['photo:e1:1']);
    expect(r.doc()).toBe(c.doc);
  });

  it('a refused marking leaves the edit and says to undo it or sort again', async () => {
    const r = rig({ sort: { refused: 'Someone else sorted or discarded one of these first.', conflict: true } });
    const out = await sortInto(r.deps, targets, [{ entry: entry('e1', 'SN-1', 0), kind: 'spare' as const, serial: 'SN-1' }]);
    expect(out.ok).toBe(false);
    expect(!out.ok && out.message).toMatch(/Undo the edit, or sort them again/);
    expect(r.doc()).not.toBe(c.doc);
  });
});
