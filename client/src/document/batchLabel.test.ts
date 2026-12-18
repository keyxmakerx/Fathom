import { describe, expect, it } from 'vitest';

import { batchLabel } from './batchLabel';

describe('batchLabel', () => {
  it('keeps a short label and cuts a long one at 60 bytes, never inside a character', () => {
    expect(batchLabel('add rack R1')).toBe('add rack R1');
    const cut = batchLabel(`rename room ${'é'.repeat(40)}`);
    expect(new TextEncoder().encode(cut).length).toBeLessThanOrEqual(60);
    expect(cut.endsWith('é')).toBe(true);
    expect(batchLabel(`x${'😀'.repeat(20)}`)).not.toMatch(/[\uD800-\uDBFF]$/);
  });
});
