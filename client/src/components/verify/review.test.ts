import { describe, expect, it } from 'vitest';

import type { CountView, ScanBucket, ScanView } from '../../api/counts';
import { notesOf } from '../../document/notes';
import { undo } from '../../document/undo';
import { applyCount, elsewhereKey, missingKey, noteOwner, reviewCount, untakable } from './review';
import { closet, DESIGN, ORIGIN } from './fixture';
import { edgesIn } from '../../document/model';

const c = closet();
const ctx = { origin: ORIGIN, designId: DESIGN };
const T = Date.UTC(2026, 10, 30, 9, 0);

const scan = (node: string | null, bucket: ScanBucket, read = 'x', id = `s-${Math.random()}`): ScanView => ({
  id,
  countId: 'k1',
  bucket,
  node,
  read,
  scannedBy: 'acct-ann',
  scannedByName: 'Ann',
  createdAt: T,
});
const count = (scans: ScanView[], over: Partial<CountView> = {}): CountView => ({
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
  scanCount: scans.length,
  scans,
  ...over,
});
const deviceOf = (chassis: string) => edgesIn(c.doc, chassis, 'HasChassis')[0]!.from;

// One of each: sw-a found, fw-c somewhere else, a stranger, a repeat; sw-b and the shelf not seen.
const k = count([scan(c.chassis.a, 'found'), scan(c.chassis.c, 'elsewhere'), scan(null, 'unknown', 'MYSTERY-1'), scan(c.chassis.a, 'repeat')]);
const review = reviewCount(c.doc, k, ctx)!;

describe('a finished count read against the design', () => {
  it('has a row in every bucket and says where the records put the misplaced thing', () => {
    expect(review.label).toBe('R1');
    expect(review.found.map((r) => r.title)).toEqual(['sw-a']);
    expect(review.elsewhere.map((r) => [r.title, r.recordsSay])).toEqual([['fw-c', 'IDF-2 › Row A › R2 › U30']]);
    expect(review.unknown.map((r) => r.read)).toEqual(['MYSTERY-1']);
    expect(review.repeats).toBe(1);
  });

  it('Not seen is what the scope expects minus what was found or seen elsewhere', () => {
    expect(review.notSeen.map((r) => r.title).sort()).toEqual(['Shelf 1', 'sw-b']);
  });

  it('a thing counted twice is listed once', () => {
    const twice = reviewCount(c.doc, count([scan(c.chassis.a, 'found'), scan(c.chassis.a, 'found')]), ctx)!;
    expect(twice.found).toHaveLength(1);
    expect(twice.repeats).toBe(1);
  });

  it('a scope kind this build does not count (a room) is not reviewed', () => {
    expect(reviewCount(c.doc, count([], { scopeKind: 'room', scope: 'room:01JABCDEFGHJKMNPQRSTVWXYZ0' }), ctx)).toBeNull();
  });

  it('a site counts every device, rack and passive thing', () => {
    const r = reviewCount(c.doc, count([scan(c.chassis.a, 'found')], { scopeKind: 'site', scope: c.premises }), ctx)!;
    expect(r.label).toBe('IDF-2');
    expect(r.notSeen.map((x) => x.kind).sort()).toEqual(['device', 'device', 'passive', 'rack', 'rack']);
  });

  it('a store counts its stock that can be scanned; a stock item takes the note itself', () => {
    const seen = reviewCount(c.doc, count([scan(c.stock.optic, 'found', 'OPT-1')], { scopeKind: 'store', scope: c.store }), ctx)!;
    // r30: the pack of leads has no serial, so it is never expected.
    expect(seen.notSeen).toEqual([]);
    const r = reviewCount(c.doc, count([], { scopeKind: 'store', scope: c.store }), ctx)!;
    expect(r.notSeen).toMatchObject([{ node: c.stock.optic, noteOn: c.stock.optic }]);
  });

  it('a thing removed since it was scanned stays with what Fathom does not know', () => {
    const r = reviewCount(c.doc, count([scan('chassis:01JZZZZZZZZZZZZZZZZZZZZZZZ', 'found', 'gone')]), ctx)!;
    expect(r.found).toEqual([]);
    expect(r.unknown.map((x) => x.read)).toEqual(['gone']);
  });
});

describe('which node a note hangs off', () => {
  it('a chassis is noted on its Device, a card on its chassis\'s Device, a shelf on its rack', () => {
    expect(noteOwner(c.doc, c.chassis.a)).toBe(deviceOf(c.chassis.a));
    expect(noteOwner(c.doc, c.card)).toBe(deviceOf(c.chassis.a));
    expect(noteOwner(c.doc, c.shelf)).toBe(c.racks.r1);
    expect(noteOwner(c.doc, c.stock.optic)).toBe(c.stock.optic);
    expect(noteOwner(c.doc, c.racks.r2)).toBe(c.racks.r2);
  });

  it('a store takes none', () => {
    expect(noteOwner(c.doc, c.store)).toBeNull();
  });
});

describe('accepting a count', () => {
  const all = new Set([elsewhereKey(c.chassis.c), missingKey(c.chassis.b), missingKey(c.shelf)]);

  it('notes the misplaced and the missing in ONE batch called "accepted the count of R1"', () => {
    const next = applyCount(c.doc, k, review, { ticked: all }, { actor: 'acct-draw' });
    expect(next.batches.length).toBe(c.doc.batches.length + 1);
    expect(next.batches[next.batches.length - 1]!.label).toBe('accepted the count of R1');
    expect(notesOf(next, deviceOf(c.chassis.c)).map((n) => n.text)).toEqual(['Seen in R1 on 2026-11-30 by Ann']);
    expect(notesOf(next, deviceOf(c.chassis.b)).map((n) => n.text)).toEqual(['Not seen in the count of R1 on 2026-11-30, counted by Ann']);
    expect(notesOf(next, c.racks.r1).map((n) => n.text)).toEqual(['Shelf 1: Not seen in the count of R1 on 2026-11-30, counted by Ann']);
  });

  it('one Undo takes every note back', () => {
    const next = applyCount(c.doc, k, review, { ticked: all }, { actor: 'acct-draw' });
    const last = next.batches[next.batches.length - 1]!;
    const back = undo(next, last.id, { actor: 'acct-draw', now: Date.now() });
    for (const owner of [deviceOf(c.chassis.c), deviceOf(c.chassis.b), c.racks.r1]) expect(notesOf(back, owner)).toEqual([]);
  });

  it('only the ticked rows are written, and a stock item\'s note is on the item', () => {
    const next = applyCount(c.doc, k, review, { ticked: new Set([missingKey(c.chassis.b)]) }, { actor: 'acct-draw' });
    expect(notesOf(next, deviceOf(c.chassis.c))).toEqual([]);
    expect(notesOf(next, deviceOf(c.chassis.b))).toHaveLength(1);
    expect(next.batches.length).toBe(c.doc.batches.length + 1);
    const s = reviewCount(c.doc, count([], { scopeKind: 'store', scope: c.store }), ctx)!;
    const done = applyCount(c.doc, k, s, { ticked: new Set([missingKey(c.stock.optic)]) });
    expect(notesOf(done, c.stock.optic)[0]!.text).toMatch(/^Not seen in the count of Spares/);
  });

  it('with nothing ticked the design is returned as it was', () => {
    expect(applyCount(c.doc, k, review, { ticked: new Set() })).toBe(c.doc);
  });

  it('says which ticked rows no note can be hung on, and writes nothing for them', () => {
    const noOwner = { ...review, notSeen: [{ ...review.notSeen[0]!, noteOn: null }] };
    const picks = { ticked: new Set([missingKey(noOwner.notSeen[0]!.node)]) };
    expect(untakable(noOwner, picks)).toEqual([noOwner.notSeen[0]!.title]);
    expect(applyCount(c.doc, k, noOwner, picks)).toBe(c.doc);
  });
});
