import { describe, expect, it } from 'vitest';

import { fitWithin, shrinkPhoto } from './shrink';

describe('shrink', () => {
  it('fits the long side within 1600 pixels and never enlarges', () => {
    expect(fitWithin(4032, 3024)).toEqual({ width: 1600, height: 1200 });
    expect(fitWithin(3024, 4032)).toEqual({ width: 1200, height: 1600 });
    expect(fitWithin(800, 600)).toEqual({ width: 800, height: 600 });
  });

  it('refuses what is not a picture before trying to draw it', async () => {
    const out = await shrinkPhoto(new Blob(['enable secret cisco123']));
    expect(out).toEqual({ refused: 'That is not a picture Fathom can keep (PNG, JPEG, GIF or WebP).' });
  });
});
