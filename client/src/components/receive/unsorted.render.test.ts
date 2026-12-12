import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { EntryView } from '../../api/unsorted';
import { KIND_GROUPS } from '../inventory/kinds';
import { closet } from '../verify/fixture';
import { SortPanel, sortWords } from './SortPanel';
import { becameLabel, placeLabel, UnsortedPage } from './UnsortedPage';
import type { UnsortedStore } from './useUnsorted';

const c = closet();
const T = Date.UTC(2026, 11, 11, 14, 2);
const entry = (over: Partial<EntryView> = {}): EntryView => ({
  id: 'e1',
  addedBy: 'acct-ann',
  addedByName: 'Ann',
  createdAt: T,
  place: c.racks.r1,
  countId: null,
  scannedByName: null,
  state: 'waiting',
  became: null,
  decidedBy: null,
  decidedAt: null,
  version: 2,
  photos: 0,
  read: 'FOC2145X0AB',
  note: 'dented box',
  order: null,
  ...over,
});
const refused = async () => ({ refused: 'no' });
const store = (list: EntryView[]): UnsortedStore => ({
  list,
  loaded: true,
  refresh: async () => {},
  add: refused,
  setNote: refused,
  addPhoto: refused,
  photo: refused,
  sort: refused,
  discard: refused,
});
const page = (list: EntryView[], canDraw = true) =>
  renderToStaticMarkup(
    createElement(UnsortedPage, {
      store: store(list),
      doc: c.doc,
      getDoc: () => c.doc,
      canDraw,
      accountId: 'acct-draw',
      organisationId: 'org',
      designId: 'd',
      premisesId: c.premises,
      apply: async () => {},
      onReceive: () => {},
      receiveInto: 'rack R1',
    }),
  );

describe('Unsorted in Inventory', () => {
  it('is listed beside Counts', () => {
    const group = KIND_GROUPS.find((g) => g.some((k) => k.key === 'counts'))!;
    expect(group.map((k) => k.key)).toContain('unsorted');
  });

  it('lists what waits, with who, where, photos and note, and offers Sort and Discard to someone who can draw', () => {
    const html = page([
      entry(),
      entry({ id: 'e2', read: '', photos: 1, note: '', place: null }),
      entry({ id: 'e3', read: 'MYSTERY-1', countId: 'k1', scannedByName: 'Bob', note: '' }),
      entry({ id: 'e4', state: 'sorted', became: c.stock.optic, decidedAt: T + 1 }),
    ]);
    expect(html).toContain('Unsorted (3 waiting)');
    expect(html).toContain('Receive into rack R1');
    expect(html).toContain('Received by Ann');
    expect(html).toContain('in R1');
    expect(html).toContain('“dented box”');
    expect(html).toContain('No label');
    expect(html).toContain('Not in Fathom in a count, read by Bob');
    expect(html).toContain('Sort ticked (0)');
    expect(html).toContain('Discard ticked');
    expect(html).toContain('became SFP+ LR');
  });

  it('a reader sees no tick boxes and no Sort', () => {
    const html = page([entry()], false);
    expect(html).not.toContain('type="checkbox"');
    expect(html).not.toContain('Sort ticked');
    expect(html).toContain('Someone who can draw sorts them.');
  });

  it('the Sort panel offers the three kinds, a spare first, and fills serials from what was read', () => {
    const html = renderToStaticMarkup(createElement(SortPanel, { doc: c.doc, entries: [entry(), entry({ id: 'e2', read: 'FOC2145X0AC' })], busy: false, onSort: () => {}, onCancel: () => {} }));
    expect(html).toContain('All 2 become');
    for (const w of ['Device to place', 'Spare', 'Part']) expect(html).toContain(w);
    expect(html).toMatch(/<input[^>]*(checked[^>]*value="spare"|value="spare"[^>]*checked)/);
    expect(html).toContain('value="FOC2145X0AB"');
    expect(html).toContain('value="FOC2145X0AC"');
    expect(html).toContain('Add 2 spares');
    expect(html).toContain('Spares');
    expect(html).toContain('What FOC2145X0AB becomes');
    expect(sortWords(['device', 'spare', 'spare'])).toBe('Make 1 device and add 2 spares');
    expect(sortWords(['part'])).toBe('Add 1 part');
  });

  it('names places and what an entry became', () => {
    expect(placeLabel(c.doc, c.racks.r1)).toBe('R1');
    expect(placeLabel(c.doc, null)).toBeNull();
    expect(becameLabel(c.doc, c.stock.optic)).toBe('SFP+ LR');
  });
});
