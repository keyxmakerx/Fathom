import { beforeEach, describe, expect, it, vi } from 'vitest';

const asked = vi.hoisted(() => ({ paths: [] as string[], replies: [] as unknown[] }));
vi.mock('./signedFetch', () => ({
  signedFetch: async (method: string, path: string) => {
    if (method !== 'GET') throw new Error('the count only reads');
    asked.paths.push(path);
    return new TextEncoder().encode(JSON.stringify(asked.replies.shift()));
  },
}));

import { addCounts, countStoredPictures, NONE_COUNTED, parsePictureCount } from './pictureCount';

const part = (over: Record<string, unknown> = {}) => ({
  designs_checked: 1,
  designs_not_readable: 0,
  pictures: 3,
  with_metadata: 1,
  designs_with_metadata: 1,
  cannot_clean: 0,
  svg_text: 0,
  no_draw: 0,
  unreadable: 0,
  stopped_short: false,
  next_after: null,
  ...over,
});

describe('the stored-picture count', () => {
  beforeEach(() => {
    asked.paths = [];
    asked.replies = [];
  });

  it('reads one answer', () => {
    const p = parsePictureCount(new TextEncoder().encode(JSON.stringify(part({ cannot_clean: 2, stopped_short: true, next_after: 'D1' }))));
    expect(p).toMatchObject({ designsChecked: 1, pictures: 3, withMetadata: 1, cannotClean: 2, stoppedShort: true, nextAfter: 'D1' });
  });

  it('refuses an answer with a missing number rather than showing zero', () => {
    const { pictures: _gone, ...rest } = part();
    expect(() => parsePictureCount(new TextEncoder().encode(JSON.stringify(rest)))).toThrow();
  });

  it('adds answers up', () => {
    const a = { ...NONE_COUNTED, pictures: 2, withMetadata: 1 };
    expect(addCounts(a, a)).toEqual({ ...NONE_COUNTED, pictures: 4, withMetadata: 2 });
  });

  it('asks again from the design a stopped-short answer names, until one does not stop, and adds them up', async () => {
    asked.replies = [
      part({ stopped_short: true, next_after: 'D1', with_metadata: 1 }),
      part({ stopped_short: true, next_after: 'D2', with_metadata: 2 }),
      part({ with_metadata: 3 }),
    ];
    const seen: number[] = [];
    const total = await countStoredPictures('org1', (t) => seen.push(t.withMetadata));
    expect(asked.paths).toEqual([
      '/organisations/org1/pictures/count',
      '/organisations/org1/pictures/count/D1',
      '/organisations/org1/pictures/count/D2',
    ]);
    expect(total).toMatchObject({ designsChecked: 3, pictures: 9, withMetadata: 6 });
    expect(seen).toEqual([1, 3, 6]);
  });

  it('does not loop on an answer that says stopped but names nowhere to go on', async () => {
    asked.replies = [part({ stopped_short: true, next_after: null })];
    await countStoredPictures('org1');
    expect(asked.paths).toHaveLength(1);
  });
});
