import { describe, expect, it } from 'vitest';

import { classifyScan, makeCounter, tally, type CountScope } from './classify';
import { closet, DESIGN, label, ORIGIN } from './fixture';

const c = closet();
const ctx = { origin: ORIGIN, designId: DESIGN };
const rack1: CountScope = { kind: 'rack', id: c.racks.r1 };
const store: CountScope = { kind: 'store', id: c.store };
const site: CountScope = { kind: 'site', id: c.premises };
const none: ReadonlySet<string> = new Set();

describe('a scan lands in one of four places (ADR-0094 decision 3)', () => {
  it('found: a label for a device in the rack', () => {
    const r = classifyScan(c.doc, rack1, label(c.chassis.a), none, ctx);
    expect(r).toMatchObject({ bucket: 'found', node: c.chassis.a });
    expect(r.words).toBe('sw-a is here.');
  });

  it('elsewhere: a device that matched but stands in another rack, with where the records put it', () => {
    const r = classifyScan(c.doc, rack1, label(c.chassis.c), none, ctx);
    expect(r).toMatchObject({ bucket: 'elsewhere', node: c.chassis.c });
    expect(r.words).toBe('fw-c is down as IDF-2 › Row A › R2 › U30.');
  });

  it('unknown: text that is no label and no serial, kept as read, with no node', () => {
    const r = classifyScan(c.doc, rack1, 'NOT-A-SERIAL', none, ctx);
    expect(r).toMatchObject({ bucket: 'unknown', node: null });
    expect(r.words).toBe('Nothing here has that label or serial.');
  });

  it('repeat: already counted in this run, by node', () => {
    const r = classifyScan(c.doc, rack1, label(c.chassis.a), new Set([c.chassis.a]), ctx);
    expect(r).toMatchObject({ bucket: 'repeat', node: c.chassis.a });
  });

  it('repeat: the same unmatched text twice is said once, with no node (the server takes repeat only with one)', () => {
    const first = classifyScan(c.doc, rack1, 'MYSTERY-1', none, ctx);
    const second = classifyScan(c.doc, rack1, ' mystery-1 ', new Set([first.key]), ctx);
    expect(second).toMatchObject({ bucket: 'repeat', node: null });
  });
});

describe('what a scan matches, in order (decision 8)', () => {
  it('a Fathom label first', () => {
    expect(classifyScan(c.doc, rack1, label(c.racks.r1), none, ctx)).toMatchObject({ bucket: 'found', node: c.racks.r1 });
  });

  it('then a serial on a Chassis, Card, PassiveNode or StockItem, any case, with stray spaces', () => {
    expect(classifyScan(c.doc, rack1, ' sn-bbb-2 ', none, ctx)).toMatchObject({ bucket: 'found', node: c.chassis.b });
    expect(classifyScan(c.doc, rack1, 'CARD-9', none, ctx)).toMatchObject({ bucket: 'found', node: c.card });
    expect(classifyScan(c.doc, rack1, 'SHELF-77', none, ctx)).toMatchObject({ bucket: 'found', node: c.shelf });
    expect(classifyScan(c.doc, store, 'OPT-1', none, ctx)).toMatchObject({ bucket: 'found', node: c.stock.optic });
  });

  it('a label from another origin is never followed, so it is not in Fathom', () => {
    const r = classifyScan(c.doc, rack1, label(c.chassis.a, DESIGN, 'https://other.example'), none, ctx);
    expect(r).toMatchObject({ bucket: 'unknown', node: null });
  });

  it('a label for another design is not this design\'s, and one for a removed thing says so', () => {
    expect(classifyScan(c.doc, rack1, label(c.chassis.a, 'design-other'), none, ctx).words).toBe('That label is from another design.');
    expect(classifyScan(c.doc, rack1, label('chassis:01JZZZZZZZZZZZZZZZZZZZZZZZ'), none, ctx).words).toMatch(/no longer in this design/);
  });

  it('a label for something that is not a physical thing is not counted', () => {
    const r = classifyScan(c.doc, rack1, label(c.premises), none, ctx);
    expect(r).toMatchObject({ bucket: 'unknown', node: null });
    expect(r.words).toMatch(/not for something that can be counted/);
  });
});

describe('what is inside a scope', () => {
  it('a rack holds what is racked or shelved in it, its ports and cards, and not the rest', () => {
    const k = makeCounter(c.doc, rack1, ctx);
    for (const id of [c.racks.r1, c.chassis.a, c.chassis.b, c.shelf, c.card]) expect(k.inScope(id), id).toBe(true);
    for (const id of [c.racks.r2, c.chassis.c, c.store, c.stock.optic]) expect(k.inScope(id), id).toBe(false);
  });

  it('a store holds its own stock items and itself', () => {
    const k = makeCounter(c.doc, store, ctx);
    for (const id of [c.store, c.stock.optic, c.stock.leads]) expect(k.inScope(id), id).toBe(true);
    for (const id of [c.stock.spare, c.chassis.a, c.racks.r1]) expect(k.inScope(id), id).toBe(false);
    expect(classifyScan(c.doc, store, 'SPARE-5', none, ctx)).toMatchObject({ bucket: 'elsewhere', node: c.stock.spare });
    expect(classifyScan(c.doc, store, 'SPARE-5', none, ctx).words).toBe('Spare line card is down as not in a store.');
  });

  it('a site holds everything in the design', () => {
    const k = makeCounter(c.doc, site, ctx);
    for (const id of [c.racks.r1, c.racks.r2, c.chassis.a, c.chassis.c, c.shelf, c.card, c.store, c.stock.spare]) expect(k.inScope(id), id).toBe(true);
    expect(classifyScan(c.doc, site, 'SN-CCC-3', none, ctx).bucket).toBe('found');
  });

  it('says where the records put a stock item, in a store with its bin', () => {
    expect(makeCounter(c.doc, rack1, ctx).where(c.stock.optic)).toBe('in Spares, bin 3');
    expect(classifyScan(c.doc, rack1, 'OPT-1', none, ctx).words).toBe('SFP+ LR is down as in Spares, bin 3.');
  });
});

describe('the expected set: what Finish lists as Not seen', () => {
  const ids = (s: CountScope) => makeCounter(c.doc, s, ctx).expected.map((e) => e.id).sort();

  it('a rack expects its devices and passive things, not the rack or its cards', () => {
    expect(ids(rack1)).toEqual([c.chassis.a, c.chassis.b, c.shelf].sort());
  });

  it('a store expects its stock items that can be scanned: spares out of it, and a pack with no serial, excluded (r30)', () => {
    expect(ids(store)).toEqual([c.stock.optic]);
  });

  it('a site expects every device, passive thing and rack, and not stock', () => {
    expect(ids(site)).toEqual([c.racks.r1, c.racks.r2, c.chassis.a, c.chassis.b, c.chassis.c, c.shelf].sort());
  });

  it('the tally counts the expected things met, not what was found elsewhere', () => {
    const k = makeCounter(c.doc, rack1, ctx);
    expect(tally(k.expected, new Set([c.chassis.a, c.chassis.c]))).toEqual({ seen: 1, of: 3 });
  });
});
