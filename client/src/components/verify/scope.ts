// What "Verify here" counts, from the Where bar (ADR-0094 decision 2): the chosen rack if one is set,
// otherwise the whole site (its premises). A row is not a place Verify can count, so a row with no
// rack chosen says what to do instead. Pure.

import type { Where } from '../inventory/placeIndex';
import type { PlaceIndex } from '../inventory/placeIndex';
import type { CountScope } from './classify';

export type VerifyHere = { scope: CountScope; words: string } | { scope: null; why: string };

export function verifyScopeFromWhere(where: Where, idx: PlaceIndex): VerifyHere {
  if (where.rack !== '') {
    const rack = [...idx.racks.values()].find(
      (p) => p.rack === where.rack && (where.site === '' || p.site === where.site) && (where.row === '' || p.row === where.row),
    );
    if (rack) return { scope: { kind: 'rack', id: rack.rackId }, words: `rack ${rack.rack}` };
    return { scope: null, why: 'That rack is not in this design.' };
  }
  if (where.row !== '') return { scope: null, why: 'Choose a rack, or clear the row, to say what to verify.' };
  if (where.site !== '') {
    const id = idx.premisesOfSite.get(where.site);
    return id ? { scope: { kind: 'site', id }, words: `site ${where.site}` } : { scope: null, why: 'That site is not in this design.' };
  }
  const sites = [...idx.premisesOfSite];
  if (sites.length === 1) return { scope: { kind: 'site', id: sites[0]![1] }, words: `site ${sites[0]![0]}` };
  if (sites.length === 0) return { scope: null, why: 'This design has no site to count yet.' };
  return { scope: null, why: 'This design has several sites. Choose one in Where first.' };
}
