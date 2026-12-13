import { describe, expect, it } from 'vitest';

import { whereOf, withWhere } from './whereHistory';

describe('the place tag on history entries', () => {
  it('reads a tag and nothing else', () => {
    expect(whereOf({ fathomWhere: 'a-1' })).toBe('a-1');
    expect(whereOf({ fathomWhere: 3 })).toBeUndefined();
    expect(whereOf(null)).toBeUndefined();
    expect(whereOf({ inv: 'list' })).toBeUndefined();
  });

  it('carries the current entry’s tag into a new state, and adds none when there is none', () => {
    expect(withWhere({ inv: 'open' }, { fathomWhere: 'a-2', inv: 'list' })).toEqual({ inv: 'open', fathomWhere: 'a-2' });
    expect(withWhere(null, { fathomWhere: 'a-2' })).toEqual({ fathomWhere: 'a-2' });
    expect(withWhere({ inv: 'open' }, null)).toEqual({ inv: 'open' });
  });
});
