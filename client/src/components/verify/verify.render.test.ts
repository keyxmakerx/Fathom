import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { CountView, ScanBucket, ScanView } from '../../api/counts';
import { WhereBar } from '../inventory/WhereBar';
import { closet, DESIGN, ORIGIN } from './fixture';
import { VerifyOffer } from './VerifyOffer';
import { VerifySheet } from './VerifySheet';
import type { CountsStore } from './useCounts';
import type { VerifyApi, VerifyOffer as Offer } from './useVerify';

const c = closet();
const T = Date.UTC(2026, 10, 30, 9, 0);
const ctx = { origin: ORIGIN, designId: DESIGN };
const noop = () => {};

const scan = (node: string | null, bucket: ScanBucket, read = 'x'): ScanView => ({ id: `s-${read}-${bucket}`, countId: 'k1', bucket, node, read, scannedBy: 'acct-ann', scannedByName: 'Ann', createdAt: T });
const count = (over: Partial<CountView> = {}): CountView => ({
  id: 'k1',
  scope: c.racks.r1,
  scopeKind: 'rack',
  note: '',
  startedBy: 'acct-ann',
  startedByName: 'Ann',
  createdAt: T,
  state: 'finished',
  finishedAt: T,
  decidedBy: null,
  decidedAt: null,
  version: 2,
  scanCount: 4,
  scans: [scan(c.chassis.a, 'found'), scan(c.chassis.c, 'elsewhere'), scan(null, 'unknown', 'MYSTERY-1'), scan(c.chassis.a, 'repeat')],
  ...over,
});

const store = (list: CountView[]): CountsStore => ({
  list,
  loaded: true,
  verified: null,
  refresh: async () => {},
  start: async () => ({ refused: 'no' }),
  get: async () => ({ refused: 'no' }),
  scan: async () => ({ refused: 'no' }),
  finish: async () => ({ refused: 'no' }),
  decide: async () => ({ refused: 'no' }),
});
const api = (over: Partial<VerifyApi> = {}): VerifyApi => ({
  store: store([]),
  canDraw: true,
  accountId: 'acct-ann',
  organisationId: 'org',
  designId: DESIGN,
  active: null,
  begin: async () => null,
  resume: noop,
  close: noop,
  mine: null,
  offer: null,
  setOffer: noop,
  ...over,
});

describe('count mode on the Scan sheet', () => {
  it('says what is being counted, with a tally and a way to finish', () => {
    const html = renderToStaticMarkup(createElement(VerifySheet, { doc: c.doc, ctx, store: store([]), count: count({ state: 'open', scanCount: 0, scans: [] }), canDraw: false, onClose: noop }));
    expect(html).toContain('Counting R1');
    expect(html).toContain('0 of 3 seen');
    expect(html).toContain('Finish the count');
    expect(html).toContain('Or type the label or serial');
  });

  it('a scope this build cannot count says so instead of failing', () => {
    const html = renderToStaticMarkup(createElement(VerifySheet, { doc: c.doc, ctx, store: store([]), count: count({ scopeKind: 'room', scope: 'room:01JABCDEFGHJKMNPQRSTVWXYZ0' }), canDraw: false, onClose: noop }));
    expect(html).toContain('cannot count that kind of place yet');
  });
});

describe('the offer a scanned label leaves', () => {
  const rack: Offer = { title: 'R1', scope: { kind: 'rack', id: c.racks.r1 }, noun: 'rack', read: 'x' };
  const render = (a: VerifyApi) => renderToStaticMarkup(createElement(VerifyOffer, { api: a, doc: c.doc, ctx }));

  it('offers Verify this rack', () => {
    const html = render(api({ offer: rack }));
    expect(html).toContain('Verify this rack');
    expect(html).not.toContain('Count it in');
    expect(html).toContain('Not now');
  });

  it('with a count open, offers "Count it in <scope>" as one tap, beside Verify', () => {
    const html = render(api({ offer: rack, mine: count({ state: 'open', scanCount: 0, scans: [] }) }));
    expect(html).toContain('Count it in R1');
    expect(html).toContain('Verify this rack');
  });

  it('a door offers Verify this closet; a label with nothing to offer shows nothing', () => {
    expect(render(api({ offer: { title: 'IDF-2', scope: { kind: 'site', id: c.premises }, noun: 'closet', read: null } }))).toContain('Verify this closet');
    expect(render(api({ offer: { title: 'Scanned', scope: null, noun: 'rack', read: 'x' } }))).toBe('');
  });
});

describe('Where bar', () => {
  const bar = (verify?: { words: string; why?: string; onStart: () => void }) =>
    renderToStaticMarkup(createElement(WhereBar, { where: { site: '', row: '', rack: '' }, options: { sites: [], rows: [], racks: [] }, onChange: noop, verify }));

  it('Verify here is on the Where bar, greyed with its reason when there is nothing to count', () => {
    expect(bar({ words: 'site IDF-2', onStart: noop })).toContain('>Verify here<');
    const grey = bar({ words: '', why: 'Choose a site first.', onStart: noop });
    expect(grey).toContain('disabled=""');
    expect(grey).toContain('title="Choose a site first."');
    expect(bar()).not.toContain('Verify here');
  });
});

