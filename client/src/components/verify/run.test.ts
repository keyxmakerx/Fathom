import { describe, expect, it } from 'vitest';

import { ApiRefusal } from '../../api/errors';
import { makeCounter } from './classify';
import { closet, DESIGN, label, ORIGIN } from './fixture';
import { postRead, seenOf, tallyOf } from './run';
import { refusalWords, type CountsStore } from './useCounts';

const c = closet();
const counter = makeCounter(c.doc, { kind: 'rack', id: c.racks.r1 }, { origin: ORIGIN, designId: DESIGN });

function fakeStore(result: 'ok' | 'down') {
  const posted: Array<{ read: string; bucket: string; node?: string }> = [];
  const store = {
    scan: async (_: unknown, scan: { read: string; bucket: string; node?: string }) => {
      if (result === 'down') return { refused: 'Fathom could not be reached. Check the signal and try again. Nothing was kept on this phone.' };
      posted.push(scan);
      return { id: `scan-${posted.length}`, countId: 'k1', bucket: scan.bucket, node: scan.node ?? null, read: scan.read, scannedBy: 'a', scannedByName: 'A', createdAt: 1 };
    },
  } as unknown as CountsStore;
  return { store, posted };
}

describe('posting a read into a count', () => {
  it('posts the read with its bucket and node, and remembers it as seen', async () => {
    const { store, posted } = fakeStore('ok');
    const seen = new Set<string>();
    const out = await postRead(store, counter, { id: 'k1' }, label(c.chassis.a), seen);
    expect(posted).toEqual([{ read: label(c.chassis.a), bucket: 'found', node: c.chassis.a }]);
    expect(out).toMatchObject({ posted: true, row: { bucket: 'found', words: 'sw-a is here.' } });
    expect(seen.has(c.chassis.a)).toBe(true);
  });

  it('a read of something unmatched goes up with no node, once', async () => {
    const { store, posted } = fakeStore('ok');
    const seen = new Set<string>();
    await postRead(store, counter, { id: 'k1' }, 'MYSTERY-1', seen);
    const again = await postRead(store, counter, { id: 'k1' }, 'mystery-1', seen);
    expect(posted).toEqual([{ read: 'MYSTERY-1', bucket: 'unknown' }]);
    expect(again).toMatchObject({ posted: false, row: { bucket: 'repeat' } });
  });

  it('a repeat of something matched is posted as a repeat with its node', async () => {
    const { store, posted } = fakeStore('ok');
    await postRead(store, counter, { id: 'k1' }, 'SN-AAA-1', new Set([c.chassis.a]));
    expect(posted).toEqual([{ read: 'SN-AAA-1', bucket: 'repeat', node: c.chassis.a }]);
  });

  it('with no signal it says so and keeps nothing: the read is not remembered as seen', async () => {
    const { store, posted } = fakeStore('down');
    const seen = new Set<string>();
    const out = await postRead(store, counter, { id: 'k1' }, 'SN-AAA-1', seen);
    expect(out).toMatchObject({ refused: expect.stringContaining('Nothing was kept on this phone') });
    expect(posted).toEqual([]);
    expect(seen.size).toBe(0);
  });

  it('a count picked up again knows what it already holds', () => {
    const seen = seenOf([{ node: c.chassis.a, read: 'x' }, { node: null, read: ' Mystery-1 ' }]);
    expect(seen).toEqual(new Set([c.chassis.a, 'read:mystery-1']));
    expect(tallyOf([{ bucket: 'found' }, { bucket: 'found' }, { bucket: 'unknown' }])).toEqual({ found: 2, elsewhere: 0, unknown: 1, repeat: 0 });
  });
});

describe('refusals in words', () => {
  it('a request that got no answer is the phone with no signal', () => {
    expect(refusalWords(new TypeError('Failed to fetch'), 'x').refused).toMatch(/could not be reached/);
  });
  it('a 409 is a conflict, a 403 is permission', () => {
    expect(refusalWords(new ApiRefusal(409, 'stale', null), 'x')).toMatchObject({ conflict: true });
    expect(refusalWords(new ApiRefusal(403, 'no', null), 'x').refused).toMatch(/permission/);
  });
});
