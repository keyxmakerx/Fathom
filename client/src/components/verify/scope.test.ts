import { describe, expect, it } from 'vitest';

import { viewOfAll } from '../../document/view';
import { buildPlaceIndex, NO_WHERE } from '../inventory/placeIndex';
import { closet } from './fixture';
import { verifyScopeFromWhere } from './scope';

const c = closet();
const idx = buildPlaceIndex(c.doc, viewOfAll(c.doc, []));

describe('Verify here, from the Where bar', () => {
  it('counts the chosen rack', () => {
    expect(verifyScopeFromWhere({ site: 'IDF-2', row: 'Row A', rack: 'R2' }, idx)).toEqual({ scope: { kind: 'rack', id: c.racks.r2 }, words: 'rack R2' });
    expect(verifyScopeFromWhere({ site: '', row: '', rack: 'R1' }, idx).scope).toEqual({ kind: 'rack', id: c.racks.r1 });
  });

  it('with no rack, counts the whole site: the only one, or the one chosen', () => {
    expect(verifyScopeFromWhere(NO_WHERE, idx).scope).toEqual({ kind: 'site', id: c.premises });
    expect(verifyScopeFromWhere({ site: 'IDF-2', row: '', rack: '' }, idx)).toEqual({ scope: { kind: 'site', id: c.premises }, words: 'site IDF-2' });
  });

  it('a row alone, or a rack that is not there, says why it cannot start', () => {
    expect(verifyScopeFromWhere({ site: 'IDF-2', row: 'Row A', rack: '' }, idx)).toMatchObject({ scope: null });
    expect(verifyScopeFromWhere({ site: '', row: '', rack: 'Z9' }, idx)).toMatchObject({ scope: null, why: 'That rack is not in this design.' });
  });
});
