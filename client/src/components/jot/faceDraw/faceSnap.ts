// Where a thing dropped on a face settles (d62, ADR-0101): guides to the other things on the face
// first (their edges, their centres, and the gap two neighbours already keep), then a fine grid.
// Ctrl places freely. Pure and unit-free: the face editor works in millimetres, jot mode's port
// arranging (`portArrange.ts`) in plate pixels, and both call this.

export interface SnapRect {
  id: string;
  /** Top-left corner and size. */
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Why a guide was drawn: it lines up an edge, a centre, or repeats a neighbour's gap. */
export type GuideWhy = 'edge' | 'centre' | 'gap';

/** One guide line. `axis: 'v'` is a vertical line at x = `at`, running from `from` to `to` in y;
 * `'h'` a horizontal one at y = `at`, from `from` to `to` in x. The run starts on the thing lined
 * up with and ends on the thing in hand, so the line meets both. */
export interface Guide {
  axis: 'v' | 'h';
  at: number;
  from: number;
  to: number;
  why: GuideWhy;
  /** The thing lined up with (for a gap, the nearer neighbour). */
  with: string;
}

/** A gap repeated: the neighbour pair's gap, drawn as a bracket, and the new one beside it. */
export interface GapMark {
  axis: 'x' | 'y';
  /** Each span is [start, end] along the axis, at `cross` on the other axis. */
  spans: Array<{ start: number; end: number; cross: number }>;
}

export interface Snapped {
  x: number;
  y: number;
  guides: Guide[];
  gaps: GapMark[];
}

export interface SnapOptions {
  /** The fine grid used when no guide is close. */
  grid: number;
  /** How close, in the same units, an edge or centre must come to line up. */
  within: number;
  /** The face the thing must stay on. */
  bounds: { w: number; h: number };
  /** Ctrl held: no guides, no grid, only kept on the face. */
  free?: boolean;
  /** Line up centres only (a port dragged by its centre); edges and gaps are left out. */
  centresOnly?: boolean;
}

interface Hit {
  delta: number;
  at: number;
  why: GuideWhy;
  with: string;
  gap?: GapMark;
}

function better(a: Hit | null, b: Hit): Hit {
  if (a === null) return b;
  const da = Math.abs(a.delta);
  const db = Math.abs(b.delta);
  if (db < da - 1e-9) return b;
  // On a tie a centre beats an edge, and an edge beats a gap: the plainer line wins.
  const rank: Record<GuideWhy, number> = { centre: 0, edge: 1, gap: 2 };
  if (Math.abs(db - da) <= 1e-9 && rank[b.why] < rank[a.why]) return b;
  return a;
}

type Axis = 'x' | 'y';

const lo = (r: SnapRect, axis: Axis) => (axis === 'x' ? r.x : r.y);
const size = (r: SnapRect, axis: Axis) => (axis === 'x' ? r.w : r.h);
const other = (axis: Axis): Axis => (axis === 'x' ? 'y' : 'x');

function overlaps(a: SnapRect, b: SnapRect, axis: Axis): boolean {
  return lo(a, axis) < lo(b, axis) + size(b, axis) && lo(b, axis) < lo(a, axis) + size(a, axis);
}

/** The best line for the moving thing along one axis, or null when none is within reach. */
function bestOn(moving: SnapRect, others: readonly SnapRect[], axis: Axis, opts: SnapOptions): Hit | null {
  let best: Hit | null = null;
  const m0 = lo(moving, axis);
  const ms = size(moving, axis);
  const mine = opts.centresOnly ? [{ off: ms / 2, centre: true }] : [{ off: 0, centre: false }, { off: ms / 2, centre: true }, { off: ms, centre: false }];
  for (const o of others) {
    const o0 = lo(o, axis);
    const os = size(o, axis);
    const theirs = opts.centresOnly ? [{ at: o0 + os / 2, centre: true }] : [{ at: o0, centre: false }, { at: o0 + os / 2, centre: true }, { at: o0 + os, centre: false }];
    for (const a of mine) {
      for (const t of theirs) {
        // A centre lines up with a centre; an edge with an edge.
        if (a.centre !== t.centre) continue;
        const delta = t.at - (m0 + a.off);
        if (Math.abs(delta) > opts.within) continue;
        best = better(best, { delta, at: t.at, why: a.centre ? 'centre' : 'edge', with: o.id });
      }
    }
  }
  if (opts.centresOnly) return best;
  // Equal gaps: in the same band across the other axis, two neighbours A then B keep a gap; the
  // thing in hand placed that same gap past B (or before A) repeats it.
  const band = others.filter((o) => overlaps(o, moving, other(axis))).sort((a, b) => lo(a, axis) - lo(b, axis));
  for (let i = 0; i + 1 < band.length; i += 1) {
    const a = band[i]!;
    const b = band[i + 1]!;
    const gap = lo(b, axis) - (lo(a, axis) + size(a, axis));
    if (gap <= 0) continue;
    const cross = (r: SnapRect) => lo(r, other(axis)) + size(r, other(axis)) / 2;
    const after = lo(b, axis) + size(b, axis) + gap;
    const before = lo(a, axis) - gap - ms;
    const pairSpan = { start: lo(a, axis) + size(a, axis), end: lo(b, axis), cross: cross(a) };
    const dAfter = after - m0;
    if (Math.abs(dAfter) <= opts.within) {
      best = better(best, {
        delta: dAfter,
        at: after,
        why: 'gap',
        with: b.id,
        gap: { axis, spans: [pairSpan, { start: lo(b, axis) + size(b, axis), end: after, cross: cross(b) }] },
      });
    }
    const dBefore = before - m0;
    if (Math.abs(dBefore) <= opts.within) {
      best = better(best, {
        delta: dBefore,
        at: before + ms,
        why: 'gap',
        with: a.id,
        gap: { axis, spans: [{ start: before + ms, end: lo(a, axis), cross: cross(a) }, pairSpan] },
      });
    }
  }
  return best;
}

function keepOn(v: number, extent: number, span: number): number {
  return Math.max(0, Math.min(Math.max(0, span - extent), v));
}

/**
 * Where a `w`×`h` thing whose top-left is at (`x`, `y`) settles among `others`. Guides first, then
 * the grid, per axis; always kept whole on the face. A guide that the face's edge pushed the thing
 * off is not drawn: a drawn guide always meets what it lines up with.
 */
export function snapRect(at: { x: number; y: number; w: number; h: number }, others: readonly SnapRect[], opts: SnapOptions): Snapped {
  const moving: SnapRect = { id: '', ...at };
  if (opts.free) {
    return { x: keepOn(at.x, at.w, opts.bounds.w), y: keepOn(at.y, at.h, opts.bounds.h), guides: [], gaps: [] };
  }
  const grid = (v: number) => (opts.grid > 0 ? Math.round(v / opts.grid) * opts.grid : v);
  const hx = bestOn(moving, others, 'x', opts);
  const hy = bestOn(moving, others, 'y', opts);
  const x = keepOn(hx ? at.x + hx.delta : grid(at.x), at.w, opts.bounds.w);
  const y = keepOn(hy ? at.y + hy.delta : grid(at.y), at.h, opts.bounds.h);
  const guides: Guide[] = [];
  const gaps: GapMark[] = [];
  const kept = (h: Hit, axis: Axis) => Math.abs((axis === 'x' ? x : y) - ((axis === 'x' ? at.x : at.y) + h.delta)) < 1e-9;
  for (const [h, axis] of [
    [hx, 'x'],
    [hy, 'y'],
  ] as const) {
    if (!h || !kept(h, axis)) continue;
    if (h.why === 'gap') {
      if (h.gap) gaps.push(h.gap);
      continue;
    }
    const o = others.find((r) => r.id === h.with)!;
    const placed: SnapRect = { id: '', x, y, w: at.w, h: at.h };
    // The line runs across the other axis from the far side of one thing to the far side of the other.
    const cross = other(axis);
    const from = Math.min(lo(o, cross), lo(placed, cross));
    const to = Math.max(lo(o, cross) + size(o, cross), lo(placed, cross) + size(placed, cross));
    guides.push({ axis: axis === 'x' ? 'v' : 'h', at: h.at, from, to, why: h.why, with: h.with });
  }
  return { x, y, guides, gaps };
}
