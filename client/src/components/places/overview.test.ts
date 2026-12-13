import { describe, expect, it } from 'vitest';

import type { ConnectionPoint } from '../../api/estate';
import type { Scope } from '../../api/scopes';
import { bundleWords, looseBundles, overview } from './overview';
import { mapView } from './placesMap';
import { matchesPoint, theirSide } from './ConnectionPoints';

const site = (id: string, role: string | null, over: Partial<Scope> = {}): Scope => ({
  scopeId: id,
  parentScopeId: null,
  kind: 'network',
  displayName: id,
  depth: 0,
  path: id,
  capability: 'read',
  ...(role != null ? { placeRole: role } : {}),
  ...over,
});
const closet = (id: string, parent: Scope): Scope => ({ scopeId: id, parentScopeId: parent.scopeId, kind: 'rack', displayName: id, depth: 1, path: `${parent.path}.${id}`, capability: 'read' });

const hq = site('HQ', 'hub', { mapAt: [0, 0] });
const dc = site('DC-1', 'hub');
const leeds = site('Leeds', 'branch');
const acme = site('Acme', 'customer', { servedBy: 'DC-1' });
const bakery = site('Bakery', 'customer');
const mdf = closet('MDF', hq);
const scopes = [hq, dc, leeds, acme, bakery, mdf];
const designs = [
  { designId: 'd-hq', scopeId: 'MDF' },
  { designId: 'd-dc', scopeId: 'DC-1' },
  { designId: 'd-leeds', scopeId: 'Leeds' },
  { designId: 'd-bakery', scopeId: 'Bakery' },
];

const point = (design: string, element: string, far: [string, string] | null, over: Partial<ConnectionPoint> = {}): ConnectionPoint => ({
  design,
  designName: design,
  element,
  port: element,
  device: 'dev',
  place: '',
  kind: null,
  circuit: '',
  carrier: '',
  their: '',
  far: far == null ? null : { design: far[0], element: far[1] },
  farOpen: far == null ? null : { designName: far[0], device: 'far', port: far[1] },
  ...over,
});
// HQ to DC-1 twice (read from both ends, so four rows for two links); DC-1 to Leeds once; HQ to Bakery three times.
const points = [
  point('d-hq', 'p1', ['d-dc', 'q1'], { carrier: 'FibreCo', circuit: 'NW-1' }),
  point('d-dc', 'q1', ['d-hq', 'p1'], { carrier: 'FibreCo', circuit: 'NW-1' }),
  point('d-hq', 'p2', ['d-dc', 'q2'], { carrier: 'FibreCo', circuit: 'NW-2' }),
  point('d-dc', 'q2', ['d-hq', 'p2']),
  point('d-dc', 'q3', ['d-leeds', 'r1'], { kind: 'our_sites' }),
  ...['b1', 'b2', 'b3'].map((e, i) => point('d-hq', `h${i}`, ['d-bakery', e], { kind: 'customer_handoff' })),
];

const boxesOf = (current = 'MDF') => {
  const v = mapView(scopes, 'estate', null, current, designs.map((d) => d.scopeId));
  return [...v.boxes, ...v.stacks.flatMap((s) => s.boxes)];
};
const lay = (filter: 'all' | 'ours' | 'customers' = 'all') => overview({ boxes: boxesOf(), scopes, designs, points, session: new Map(), filter });

describe('the overview (ADR-0095 decisions 7 to 11)', () => {
  it('counts each link between two sites once, whichever end it was read from', () => {
    const view = lay();
    const hqDc = view.bundles.find((b) => [b.a, b.b].sort().join() === 'DC-1,HQ')!;
    expect(hqDc.count).toBe(2);
    expect(hqDc.carriers).toEqual(['FibreCo']);
    expect(bundleWords(hqDc)).toEqual(['×2 · FibreCo', 'NW-1, NW-2']);
    expect(view.bundles.find((b) => [b.a, b.b].sort().join() === 'DC-1,Leeds')!.count).toBe(1);
  });

  it('folds a customer behind the hub named by hand, else the hub it has most links to', () => {
    const view = lay();
    const stacks = new Map(view.stacks.map((s) => [s.hubId, s.boxes.map((b) => b.scope.scopeId)]));
    expect(stacks.get('DC-1')).toEqual(['Acme']);
    expect(stacks.get('HQ')).toEqual(['Bakery']);
    expect(view.sites.map((s) => s.box.scope.scopeId)).not.toContain('Acme');
    // A folded customer's links are counted on the stack line, not drawn as a bundle.
    expect(view.stackLines.map((l) => [l.hubId, l.count])).toEqual(expect.arrayContaining([['DC-1', 1], ['HQ', 1]]));
  });

  it('keeps a steward\'s spot, then this person\'s, and lays out the rest', () => {
    const moved = overview({ boxes: boxesOf(), scopes, designs, points, session: new Map([['DC-1', { x: 640, y: 40 }]]), filter: 'all' });
    const at = new Map(moved.sites.map((s) => [s.box.scope.scopeId, s]));
    expect(at.get('HQ')).toMatchObject({ x: 0, y: 0, placed: 'kept' });
    expect(at.get('DC-1')).toMatchObject({ x: 640, y: 40, placed: 'session' });
    expect(at.get('Leeds')!.placed).toBe('auto');
  });

  it('line check: every bundle and stack line meets both of its boxes, where its diamonds sit', () => {
    expect(looseBundles(lay())).toEqual([]);
    const moved = overview({ boxes: boxesOf(), scopes, designs, points, session: new Map([['Leeds', { x: -333, y: 517 }]]), filter: 'all' });
    expect(looseBundles(moved)).toEqual([]);
  });

  it('a bundle that would cross another box goes over the top, and still meets both boxes', () => {
    // HQ, DC-1 and a third hub in one row: HQ to the far one would pass through the middle one.
    const far = site('Zed', 'hub');
    const all = [...scopes, far];
    const ds = [...designs, { designId: 'd-z', scopeId: 'Zed' }];
    const ps = [...points, point('d-hq', 'pz', ['d-z', 'z1'])];
    const v = mapView(all, 'estate', null, 'MDF', ds.map((d) => d.scopeId));
    const lay2 = overview({ boxes: [...v.boxes, ...v.stacks.flatMap((x) => x.boxes)], scopes: all, designs: ds, points: ps, session: new Map([['HQ', { x: 0, y: 0 }], ['DC-1', { x: 400, y: 0 }], ['Zed', { x: 800, y: 0 }]]), filter: 'ours' });
    const hz = lay2.bundles.find((b) => [b.a, b.b].sort().join() === 'HQ,Zed')!;
    expect(hz.path).toHaveLength(4);
    expect(looseBundles(lay2)).toEqual([]);
  });

  it('filters: Our sites hides customers; Customers keeps the hubs that serve them', () => {
    const ours = lay('ours');
    expect(ours.stacks).toEqual([]);
    expect(ours.sites.some((s) => s.box.scope.placeRole === 'customer')).toBe(false);
    const cust = lay('customers');
    expect(cust.sites.map((s) => s.box.scope.scopeId).sort()).toEqual(['DC-1', 'HQ']);
  });

  it('never draws what it was not sent: a link into a design not on the list ends nowhere', () => {
    const closed = overview({ boxes: boxesOf(), scopes, designs, points: [point('d-hq', 'x', ['d-secret', 'y'])], session: new Map(), filter: 'all' });
    expect(closed.bundles).toEqual([]);
  });
});

describe('the Connection points list', () => {
  it('names their side from a readable design, and from the near design\'s word otherwise', () => {
    expect(theirSide(point('d-hq', 'p1', ['d-dc', 'q1']))).toBe('d-dc · far q1');
    expect(theirSide({ ...point('d-hq', 'p9', ['d-secret', 'z']), farOpen: null, their: 'Lantern Studio' })).toBe('Lantern Studio');
    expect(theirSide({ ...point('d-hq', 'p9', ['d-secret', 'z']), farOpen: null })).toBe('A design you cannot open');
  });

  it('finds a point by circuit, customer or port', () => {
    const p = { ...point('d-pop', 'olt-2 PON 1/4', null), circuit: 'CUST-0193', their: 'Acme Bakery' };
    expect(matchesPoint(p, 'cust-0193')).toBe(true);
    expect(matchesPoint(p, 'acme')).toBe(true);
    expect(matchesPoint(p, 'PON 1/4')).toBe(true);
    expect(matchesPoint(p, 'nothing')).toBe(false);
  });
});
