// The Every site stop as the overview (ADR-0095 decisions 7 to 11, card d44). Our sites where a steward put them
// (or a session-only spot, or a row of their own until someone does), joined by counted bundles made from the links
// between designs (ADR-0079); customer sites folded behind the hub that serves them as a counted stack; a diamond
// where each bundle meets a site, its connection point. Pure: folders, designs and connection points in, boxes,
// bundles and stacks out. Only what the person may read is ever an input: a site, a design or a far end they
// cannot read is simply not here.

import type { ConnectionPoint } from '../../api/estate';
import type { Scope } from '../../api/scopes';
import { FOLD_AT, ancestorOfKind, type MapBox } from './placesMap';

export const SITE_W = 220;
export const SITE_H = 112;
/** Auto spots: a column this wide, rows this far apart. */
const COL = 400;
const ROW = 200;
/** A customer stack sits this far under its hub. */
const STACK_DROP = 180;
/** Auto spots keep this far from anything already placed. */
const BOX_GAP = 24;
/** The diamond's half-diagonal, in the overview's pixels. */
export const DIAMOND = 7;

export type OverviewFilter = 'all' | 'ours' | 'customers';

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface SiteSpot extends Rect {
  box: MapBox;
  /** Kept in the folder (a steward put it there), only for now (this person moved it), or laid out here. */
  placed: 'kept' | 'session' | 'auto';
}

export interface CustomerStack extends Rect {
  /** The hub it folds behind; null for a stack of one role (many branches, or many customer sites no hub serves). */
  hubId: string | null;
  role: 'customer' | 'branch';
  hubName: string;
  boxes: MapBox[];
}

export interface Pt {
  x: number;
  y: number;
}

export interface Bundle {
  key: string;
  a: string;
  b: string;
  /** Links between the two sites, each counted once whichever end it was read from. */
  count: number;
  carriers: string[];
  circuits: string[];
  /** Where the line meets each box's edge: a diamond sits on each. */
  from: Pt;
  to: Pt;
  /** The line, `from` to `to`: straight, or over the top when a straight line would cross another box. */
  path: Pt[];
  /** Where its words go: the middle of its longest run; beside it when that run is upright. */
  label: Pt;
  upright: boolean;
}

/** A hub's line down to the stack of customer sites it serves. */
export interface StackLine {
  key: string;
  hubId: string;
  count: number;
  from: Pt;
  to: Pt;
}

export interface Overview {
  sites: SiteSpot[];
  stacks: CustomerStack[];
  bundles: Bundle[];
  stackLines: StackLine[];
}

export interface OverviewInput {
  /** `mapView(..., 'estate', ...)`'s boxes, every site the person may read, unfolded. */
  boxes: readonly MapBox[];
  scopes: readonly Scope[];
  /** Each design the person may read, and its folder. */
  designs: readonly { designId: string; scopeId: string }[];
  points: readonly ConnectionPoint[];
  /** Spots this person dragged to and may not keep: they last until they leave. */
  session: ReadonlyMap<string, Pt>;
  filter: OverviewFilter;
}

const centre = (r: Rect): Pt => ({ x: r.x + r.w / 2, y: r.y + r.h / 2 });
/** A bundle sent over the top runs this far above the highest box, and each further one this much higher. */
const LIFT = 36;

/** Whether the segment `p`-`q` passes through the inside of `r` (touching its edge does not count). */
export function crosses(p: Pt, q: Pt, r: Rect): boolean {
  const [x0, x1, y0, y1] = [r.x + 1, r.x + r.w - 1, r.y + 1, r.y + r.h - 1];
  let [t0, t1] = [0, 1];
  const dx = q.x - p.x;
  const dy = q.y - p.y;
  for (const [pp, qq] of [
    [-dx, p.x - x0],
    [dx, x1 - p.x],
    [-dy, p.y - y0],
    [dy, y1 - p.y],
  ] as const) {
    if (pp === 0) {
      if (qq < 0) return false;
      continue;
    }
    const t = qq / pp;
    if (pp < 0) t0 = Math.max(t0, t);
    else t1 = Math.min(t1, t);
    if (t0 > t1) return false;
  }
  return true;
}

/** Where the line from `r`'s centre towards `to` leaves `r`'s edge. */
export function edgeToward(r: Rect, to: Pt): Pt {
  const c = centre(r);
  const dx = to.x - c.x;
  const dy = to.y - c.y;
  if (dx === 0 && dy === 0) return c;
  const sx = dx === 0 ? Number.POSITIVE_INFINITY : r.w / 2 / Math.abs(dx);
  const sy = dy === 0 ? Number.POSITIVE_INFINITY : r.h / 2 / Math.abs(dy);
  const s = Math.min(sx, sy);
  return { x: c.x + dx * s, y: c.y + dy * s };
}

/** Each link between two sites, once: the pair of its two ends, sorted, says which link it is. */
function linksBySites(points: readonly ConnectionPoint[], siteOfDesign: ReadonlyMap<string, string>) {
  const seen = new Set<string>();
  const out = new Map<string, { a: string; b: string; count: number; carriers: Set<string>; circuits: Set<string> }>();
  for (const p of points) {
    if (p.far == null) continue;
    const a = siteOfDesign.get(p.design);
    const b = siteOfDesign.get(p.far.design);
    if (a == null || b == null || a === b) continue;
    const ends = [`${p.design}/${p.element}`, `${p.far.design}/${p.far.element}`].sort();
    const [sa, sb] = [a, b].sort();
    const key = `${sa}|${sb}`;
    const entry = out.get(key) ?? { a: sa!, b: sb!, count: 0, carriers: new Set<string>(), circuits: new Set<string>() };
    if (!seen.has(ends.join('|'))) {
      seen.add(ends.join('|'));
      entry.count += 1;
    }
    if (p.carrier !== '') entry.carriers.add(p.carrier);
    if (p.circuit !== '') entry.circuits.add(p.circuit);
    out.set(key, entry);
  }
  return out;
}

/** The hub each customer site folds behind: the one named by hand, else the hub it has the most links to. */
export function servingHubs(boxes: readonly MapBox[], links: ReturnType<typeof linksBySites>): Map<string, string> {
  const hubs = new Set(boxes.filter((b) => b.scope.placeRole === 'hub').map((b) => b.scope.scopeId));
  const out = new Map<string, string>();
  for (const c of boxes.filter((b) => b.scope.placeRole === 'customer')) {
    const id = c.scope.scopeId;
    if (c.scope.servedBy != null && hubs.has(c.scope.servedBy)) {
      out.set(id, c.scope.servedBy);
      continue;
    }
    let best: [string, number] | null = null;
    for (const l of links.values()) {
      const other = l.a === id ? l.b : l.b === id ? l.a : null;
      if (other == null || !hubs.has(other)) continue;
      if (best == null || l.count > best[1] || (l.count === best[1] && other < best[0])) best = [other, l.count];
    }
    if (best != null) out.set(id, best[0]);
  }
  return out;
}

export function overview({ boxes, scopes, designs, points, session, filter }: OverviewInput): Overview {
  const siteOfDesign = new Map<string, string>();
  for (const d of designs) {
    const site = ancestorOfKind(scopes, d.scopeId, 'network');
    if (site != null) siteOfDesign.set(d.designId, site.scopeId);
  }
  const links = linksBySites(points, siteOfDesign);
  const hubOf = servingHubs(boxes, links);

  // Customer sites behind a hub fold into its stack; the one you are in never folds (ADR-0074 §3).
  const folded = new Map<string, MapBox[]>();
  const unserved: MapBox[] = [];
  for (const b of boxes) {
    if (b.scope.placeRole !== 'customer' || b.here) continue;
    const hub = hubOf.get(b.scope.scopeId);
    if (hub != null) folded.set(hub, [...(folded.get(hub) ?? []), b]);
    else unserved.push(b);
  }
  const foldedIds = new Set([...folded.values()].flat().map((b) => b.scope.scopeId));
  const unservedFold = unserved.length > FOLD_AT;
  const shownCustomers = new Set(unservedFold ? [] : unserved.map((b) => b.scope.scopeId));

  const isCustomer = (b: MapBox) => b.scope.placeRole === 'customer';
  // Many branches still fold into one counted stack (ADR-0074 §3, kept by ADR-0095 decision 10).
  const branches = boxes.filter((b) => b.scope.placeRole === 'branch' && !b.here);
  const branchFold = branches.length > FOLD_AT;
  const branchIds = new Set(branchFold ? branches.map((b) => b.scope.scopeId) : []);
  let open = boxes.filter((b) => !foldedIds.has(b.scope.scopeId) && !branchIds.has(b.scope.scopeId) && (!isCustomer(b) || b.here || shownCustomers.has(b.scope.scopeId)));
  if (filter === 'ours') open = open.filter((b) => !isCustomer(b));
  if (filter === 'customers') open = open.filter((b) => isCustomer(b) || folded.has(b.scope.scopeId));

  // Spots: kept, else this session's, else a row by role (hubs, then the rest, then customers no hub serves).
  const rank = (b: MapBox) => (b.scope.placeRole === 'hub' ? 0 : isCustomer(b) ? 2 : 1);
  const ordered = [...open].sort((a, b) => rank(a) - rank(b) || a.scope.displayName.localeCompare(b.scope.displayName));
  const put = new Map<string, SiteSpot>();
  for (const box of ordered) {
    const kept = box.scope.mapAt;
    const moved = session.get(box.scope.scopeId);
    if (moved != null) put.set(box.scope.scopeId, { box, x: moved.x, y: moved.y, w: SITE_W, h: SITE_H, placed: 'session' });
    else if (kept != null) put.set(box.scope.scopeId, { box, x: kept[0], y: kept[1], w: SITE_W, h: SITE_H, placed: 'kept' });
  }
  // The rest take the next free spot in their row (customers no hub serves sit under the stacks), never one a
  // placed site, or a placed hub's stack, already covers.
  const taken: Rect[] = [...put.values()].flatMap((r) => [r, { x: r.x, y: r.y + STACK_DROP, w: r.w, h: r.h }]);
  const overlaps = (r: Rect) => taken.some((t) => r.x < t.x + t.w + BOX_GAP && t.x < r.x + r.w + BOX_GAP && r.y < t.y + t.h + BOX_GAP && t.y < r.y + r.h + BOX_GAP);
  const next = new Map<number, number>();
  for (const box of ordered) {
    if (put.has(box.scope.scopeId)) continue;
    const row = rank(box);
    // Hubs on top with room for their stacks under them; the rest below the stacks; customers no hub serves last.
    const y = row === 0 ? 0 : row === 1 ? STACK_DROP + SITE_H + ROW / 2 : STACK_DROP + SITE_H + ROW / 2 + ROW;
    let i = next.get(row) ?? 0;
    while (overlaps({ x: i * COL, y, w: SITE_W, h: SITE_H }) || (row === 0 && overlaps({ x: i * COL, y: y + STACK_DROP, w: SITE_W, h: SITE_H }))) i += 1;
    next.set(row, i + 1);
    const spot: SiteSpot = { box, x: i * COL, y, w: SITE_W, h: SITE_H, placed: 'auto' };
    taken.push(spot);
    if (row === 0) taken.push({ x: spot.x, y: spot.y + STACK_DROP, w: SITE_W, h: SITE_H });
    put.set(box.scope.scopeId, spot);
  }
  const sites: SiteSpot[] = ordered.map((b) => put.get(b.scope.scopeId)!);
  const at = new Map(sites.map((s) => [s.box.scope.scopeId, s]));

  const stacks: CustomerStack[] = [];
  const stackLines: StackLine[] = [];
  if (filter !== 'ours') {
    for (const [hubId, list] of folded) {
      const hub = at.get(hubId);
      if (hub == null) continue;
      const stack: CustomerStack = { hubId, role: 'customer', hubName: hub.box.scope.displayName, boxes: list, x: hub.x, y: hub.y + STACK_DROP, w: SITE_W, h: SITE_H };
      stacks.push(stack);
      const from = edgeToward(hub, centre(stack));
      const to = edgeToward(stack, centre(hub));
      stackLines.push({ key: `stack:${hubId}`, hubId, count: list.length, from, to });
    }
    if (unservedFold) {
      const y = Math.max(0, ...sites.map((s) => s.y)) + STACK_DROP;
      stacks.push({ hubId: null, role: 'customer', hubName: '', boxes: unserved, x: 0, y, w: SITE_W, h: SITE_H });
    }
  }
  if (branchFold && filter !== 'customers') {
    const y = STACK_DROP + SITE_H + ROW / 2;
    const x = Math.max(0, ...sites.filter((s) => s.y === y).map((s) => s.x + COL));
    stacks.push({ hubId: null, role: 'branch', hubName: '', boxes: branches, x, y, w: SITE_W, h: SITE_H });
  }

  const bundles: Bundle[] = [];
  const drawn: Rect[] = [...sites, ...stacks];
  let lifted = 0;
  for (const [key, l] of [...links].sort((x, y) => x[0].localeCompare(y[0]))) {
    const a = at.get(l.a);
    const b = at.get(l.b);
    if (a == null || b == null) continue;
    // A straight line through another box would seem to end there: go round, over the top, under, or past a side.
    const clear = (path: Pt[]) => path.every((p, i) => i === 0 || !drawn.some((r) => r !== a && r !== b && crosses(path[i - 1]!, p, r)));
    const top = Math.min(...drawn.map((r) => r.y)) - LIFT * (lifted + 1);
    const bottom = Math.max(...drawn.map((r) => r.y + r.h)) + LIFT * (lifted + 1);
    const left = Math.min(...drawn.map((r) => r.x)) - LIFT * (lifted + 1);
    const right = Math.max(...drawn.map((r) => r.x + r.w)) + LIFT * (lifted + 1);
    const [ca, cb] = [centre(a), centre(b)];
    const candidates: Pt[][] = [
      [edgeToward(a, cb), edgeToward(b, ca)],
      [{ x: ca.x, y: a.y }, { x: ca.x, y: top }, { x: cb.x, y: top }, { x: cb.x, y: b.y }],
      [{ x: ca.x, y: a.y + a.h }, { x: ca.x, y: bottom }, { x: cb.x, y: bottom }, { x: cb.x, y: b.y + b.h }],
      [{ x: a.x, y: ca.y }, { x: left, y: ca.y }, { x: left, y: cb.y }, { x: b.x, y: cb.y }],
      [{ x: a.x + a.w, y: ca.y }, { x: right, y: ca.y }, { x: right, y: cb.y }, { x: b.x + b.w, y: cb.y }],
    ];
    const path = candidates.find(clear) ?? candidates[0]!;
    if (path !== candidates[0]) lifted += 1;
    const from = path[0]!;
    const to = path[path.length - 1]!;
    const runs = path.slice(1).map((p, i) => [path[i]!, p] as const);
    const longest = runs.reduce((best, r) => (Math.hypot(r[1].x - r[0].x, r[1].y - r[0].y) > Math.hypot(best[1].x - best[0].x, best[1].y - best[0].y) ? r : best));
    const label = { x: (longest[0].x + longest[1].x) / 2, y: (longest[0].y + longest[1].y) / 2 };
    const upright = Math.abs(longest[1].y - longest[0].y) > Math.abs(longest[1].x - longest[0].x);
    bundles.push({ key, a: l.a, b: l.b, count: l.count, carriers: [...l.carriers].sort(), circuits: [...l.circuits].sort(), from, to, path, label, upright });
  }
  return { sites, stacks, bundles, stackLines };
}

/** The words on a bundle, two lines: "×2 · FibreCo" over "NW-4471, NW-4472", the rest of a long list counted. */
export function bundleWords(b: Bundle): [string, string] {
  const list = (xs: string[]) => (xs.length <= 2 ? xs.join(', ') : `${xs.slice(0, 2).join(', ')} +${xs.length - 2}`);
  return [[`×${b.count}`, list(b.carriers)].filter((w) => w !== '').join(' · '), list(b.circuits)];
}

/** The line check (d44 brief): each bundle and stack line starts and ends on the edge of its two boxes, where its
 * diamonds sit. Returns what fails. */
export function looseBundles(view: Overview): string[] {
  const rects = new Map<string, Rect>(view.sites.map((s) => [s.box.scope.scopeId, s]));
  for (const s of view.stacks) if (s.hubId != null) rects.set(`stack:${s.hubId}`, s);
  const onEdge = (r: Rect | undefined, p: Pt) => {
    if (r == null) return false;
    const inX = p.x >= r.x - 0.5 && p.x <= r.x + r.w + 0.5;
    const inY = p.y >= r.y - 0.5 && p.y <= r.y + r.h + 0.5;
    const edge = Math.abs(p.x - r.x) < 0.5 || Math.abs(p.x - r.x - r.w) < 0.5 || Math.abs(p.y - r.y) < 0.5 || Math.abs(p.y - r.y - r.h) < 0.5;
    return inX && inY && edge;
  };
  const out: string[] = [];
  const all: Rect[] = [...view.sites, ...view.stacks];
  for (const b of view.bundles) {
    const ends = [rects.get(b.a), rects.get(b.b)];
    for (let i = 1; i < b.path.length; i += 1) if (all.some((r) => !ends.includes(r) && crosses(b.path[i - 1]!, b.path[i]!, r))) out.push(`${b.key}: crosses another box`);
    if (b.path[0] !== b.from || b.path[b.path.length - 1] !== b.to) out.push(`${b.key}: its line does not run from end to end`);
    if (!onEdge(rects.get(b.a), b.from)) out.push(`${b.key}: does not meet ${b.a}`);
    if (!onEdge(rects.get(b.b), b.to)) out.push(`${b.key}: does not meet ${b.b}`);
  }
  for (const l of view.stackLines) {
    if (!onEdge(rects.get(l.hubId), l.from)) out.push(`${l.key}: does not meet its hub`);
    if (!onEdge(rects.get(`stack:${l.hubId}`), l.to)) out.push(`${l.key}: does not meet its stack`);
  }
  return out;
}
