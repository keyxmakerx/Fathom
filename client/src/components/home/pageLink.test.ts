import { describe, expect, it } from 'vitest';

import { pageLinkHash, readPageLink } from './pageLink';

describe('pages with their own address (r71)', () => {
  it('reads #admin/firmware and #steward/firmware, and nothing else', () => {
    expect(readPageLink('#admin/firmware')).toEqual({ tab: 'admin', page: 'firmware' });
    expect(readPageLink('#steward/firmware')).toEqual({ tab: 'steward', page: 'firmware' });
    expect(readPageLink('#design/01JQZ')).toBeNull();
    expect(readPageLink('#admin/../x')).toBeNull();
    expect(readPageLink('')).toBeNull();
  });

  it('reads Purchases’ list, access page and one purchase by id', () => {
    expect(readPageLink('#purchases/list')).toEqual({ tab: 'purchases', page: 'list' });
    expect(readPageLink('#purchases/access')).toEqual({ tab: 'purchases', page: 'access' });
    expect(readPageLink('#purchases/01JQZ0000000000000000000AA')).toEqual({ tab: 'purchases', page: '01JQZ0000000000000000000AA' });
    expect(readPageLink('#purchases/../x')).toBeNull();
    expect(readPageLink('#purchases/01JQZ')).toBeNull();
  });

  it('writes the same shape back', () => {
    expect(pageLinkHash({ tab: 'steward', page: 'firmware' })).toBe('#steward/firmware');
  });
});
