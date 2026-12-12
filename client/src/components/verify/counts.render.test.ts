import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { CountView, ScanBucket, ScanView } from '../../api/counts';
import { SideList } from '../inventory/SideList';
import { KIND_GROUPS, type Kind } from '../inventory/kinds';
import { closet, DESIGN, ORIGIN } from './fixture';
import { CountBody, CountsList } from './CountsPage';
import { reviewCount } from './review';
import type { CountsStore } from './useCounts';
import type { VerifyApi } from './useVerify';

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

describe('the side list', () => {
  it('Counts is an entry in the third group of the side list, with its count', () => {
    expect(KIND_GROUPS[2]!.map((k) => k.key)).toContain('counts');
    const counts = Object.fromEntries(KIND_GROUPS.flat().map((k) => [k.key, 0])) as Record<Kind, number | null>;
    counts.counts = 2;
    const html = renderToStaticMarkup(createElement(SideList, { kind: 'devices', viewId: '', counts, views: [], viewCounts: new Map(), onList: true, onKind: noop, onView: noop, viewActions: { remove: noop, rename: noop } }));
    expect(html).toMatch(/<span>Counts<\/span><span class="inventory-place__count">2<\/span>/);
  });
});

describe('a count at a desk', () => {
  const k = count();
  const review = reviewCount(c.doc, k, ctx)!;
  const body = (over: Record<string, unknown> = {}) =>
    renderToStaticMarkup(
      createElement(CountBody, { count: k, review, canDraw: true, you: false, ticked: new Set<string>(), busy: false, error: null, done: null, confirmDismiss: false, onToggle: noop, onAccept: noop, onAskDismiss: noop, onDismiss: noop, onOpenItem: noop, onBack: noop, ...over }),
    );

  it('says who, when and what, then lists every bucket', () => {
    const html = body();
    expect(html).toContain('Count of rack R1');
    expect(html).toContain('Counted by Ann');
    for (const h of ['Found (1)', 'Somewhere else (1)', 'Not in Fathom (1)', 'Not seen (2)']) expect(html).toContain(h);
    expect(html).toContain('The records put it at IDF-2 › Row A › R2 › U30.');
    expect(html).toContain('MYSTERY-1');
    expect(html).toContain('Mark missing?');
    expect(html).toContain('Open it');
  });

  it('someone with Draw gets tick boxes and the three decisions', () => {
    const html = body();
    expect(html).toContain('type="checkbox"');
    expect(html).toContain('Accept ticked (0)');
    expect(html).toContain('Accept all');
    expect(html).toContain('>Dismiss<');
  });

  it('a reader sees their own count read-only: no boxes, no decisions', () => {
    const html = body({ canDraw: false });
    expect(html).not.toContain('type="checkbox"');
    expect(html).not.toContain('Accept all');
    expect(html).toContain('Someone who can draw will review this');
  });

  it('a decided count has no decisions left', () => {
    const html = body({ count: count({ state: 'accepted', decidedAt: T }) });
    expect(html).not.toContain('Accept all');
    expect(html).toContain('accepted');
  });
});

describe('Counts in Inventory', () => {
  it('lists counts waiting for review, own counts being counted with Keep counting', () => {
    const list = [count({ id: 'w1' }), count({ id: 'o1', state: 'open', finishedAt: null, scanCount: 3 }), count({ id: 'd1', state: 'accepted', decidedAt: T })];
    const html = renderToStaticMarkup(createElement(CountsList, { api: api({ store: store(list) }), doc: c.doc, onOpen: noop }));
    expect(html).toContain('Counts waiting for review (1)');
    expect(html).toContain('Count of rack R1');
    expect(html).toContain('Being counted (1)');
    expect(html).toContain('Keep counting');
    expect(html).toContain('Decided lately');
  });

  it('says plainly when nothing is waiting', () => {
    const html = renderToStaticMarkup(createElement(CountsList, { api: api(), doc: c.doc, onOpen: noop }));
    expect(html).toContain('Counts waiting for review (0)');
    expect(html).toContain('Nothing is waiting');
  });
});
