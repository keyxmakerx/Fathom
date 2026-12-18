import { describe, expect, it } from 'vitest';

import { PINNED_VIEWS, addMine, fromServer, parseMine, removeMine, renameMine, replaceShared, updateMine, viewsFor } from './views';
import { parseView } from '../../api/sharedViews';
import { parseQuery } from './query';
import { allColumns } from './kinds';
import { schemaFor } from './rowQuery';
import type { Kind } from './kinds';

describe('saved views', () => {
  it('every pinned view names only fields its list has', () => {
    for (const v of PINNED_VIEWS) {
      const schema = schemaFor(v.kind, allColumns(v.kind as Kind, []));
      expect(parseQuery(v.q, schema.fields, v.kind).errors, v.name).toEqual([]);
    }
  });

  it('adds mine, replacing one of the same name, and keeps them out of the pinned set', () => {
    let mine = addMine([], 'cables', 'Long runs', 'length>30', [], 'm1');
    mine = addMine(mine, 'cables', 'Long runs', 'length>40', [{ key: 'length', dir: 'desc' }], 'm2');
    expect(mine).toHaveLength(1);
    expect(mine[0]).toMatchObject({ id: 'm2', q: 'length>40', who: 'Mine' });
    expect(addMine(mine, 'cables', '  ', 'x', [], 'm3').at(-1)!.name).toBe('My view');
    expect(removeMine(mine, 'm2')).toEqual([]);
    expect(updateMine(mine, 'm2', 'length>50', [])[0]!.q).toBe('length>50');
  });

  it('lists a kind pinned first, then mine', () => {
    const all = [...addMine([], 'cables', 'Mine one', 'x', [], 'm1'), ...PINNED_VIEWS];
    const got = viewsFor(all, 'cables');
    expect(got[0]!.who).toBe('Pinned');
    expect(got.at(-1)!.who).toBe('Mine');
    expect(viewsFor(all, 'networks')).toEqual([]);
  });

  it('reads stored views defensively', () => {
    expect(parseMine(null)).toEqual([]);
    expect(parseMine('not json')).toEqual([]);
    expect(parseMine('{"a":1}')).toEqual([]);
    expect(parseMine(JSON.stringify([{ id: 'a', kind: 'cables', name: 'n', q: 'x', sorts: [], who: 'Pinned' }, { nope: 1 }]))).toEqual([
      { id: 'a', kind: 'cables', name: 'n', q: 'x', sorts: [], who: 'Mine' },
    ]);
  });

  it('reads the server\'s shared list defensively, and keeps its ids apart from mine', () => {
    const v = parseView({ id: '01JVIEW', name: 'Overdue', kind: 'parts', q: 'state:in_repair', sorts: [{ key: 'due', dir: 'desc' }, { key: 'x', dir: 'up' }, 3], createdBy: 'acct', mayChange: true });
    expect(v.sorts).toEqual([{ key: 'due', dir: 'desc' }]);
    expect(() => parseView({ id: 'a', name: 'n', kind: 'parts' })).toThrow();
    expect(parseView({ id: 'a', name: 'n', kind: 'parts', q: '', mayChange: 'yes' }).mayChange).toBe(false);
    const [s] = fromServer([v]);
    expect(s).toMatchObject({ id: 'shared:01JVIEW', serverId: '01JVIEW', who: 'Shared', mayChange: true });
    const all = [...addMine([], 'parts', 'Mine one', 'x', [], 'm1'), s!, ...PINNED_VIEWS];
    expect(viewsFor(all, 'parts').map((x) => x.who)).toEqual(['Mine', 'Shared']);
  });

  it('a renamed shared view takes its new id where it stood; mine rename in place', () => {
    const before = fromServer([
      parseView({ id: 'A', name: 'One', kind: 'parts', q: '' }),
      parseView({ id: 'B', name: 'Two', kind: 'parts', q: '' }),
    ]);
    const after = replaceShared(before, 'A', parseView({ id: 'C', name: 'Uno', kind: 'parts', q: '', mayChange: true }));
    expect(after.map((v) => v.id)).toEqual(['shared:C', 'shared:B']);
    expect(after[0]!.name).toBe('Uno');
    const mine = addMine([], 'cables', 'Long', 'length>30', [], 'm1');
    expect(renameMine(mine, 'm1', '  Longer ')[0]!.name).toBe('Longer');
    expect(renameMine(mine, 'm1', '   ')[0]!.name).toBe('Long');
  });
});
