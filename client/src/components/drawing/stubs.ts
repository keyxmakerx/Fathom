/** Automatic stubs (ADR-0061 round 7): a cable whose far end is off screen
 * draws a short run out of each end, fading, and ends in a tag naming the far
 * end; clicking the tag pans there. Not a setting. Pure. */

import { placeLabels, type LabelMetrics, type PortPoint } from './cableEnds';

/** How far a stub runs before it has faded out. */
export const STUB_RUN_PX = 56;

export interface Pt {
  x: number;
  y: number;
}

/** One end's stub: the tag it ends in, and the device it pans to. */
export interface StubEnd {
  text: string;
  /** Chassis id of the far end, for the pan. */
  panTo: string;
  /** The frame (header included) of the rack this stub starts in, flow y, so its tag sits clear of it. */
  frame?: { top: number; bottom: number };
  /** Where the tag moves from its stub's tip so it overlaps no other tag, flow px (`packStubTags`). */
  nudge?: { dx: number; dy: number };
  /** Where the stub leaves its port and which way, flow (`stubOut`); without it, the cable's own lead. */
  out?: StubOut;
  /** The far end this stub names, for a tag that names several (`mergePanelTags`). */
  far?: { name: string; rack: string | null; count: number; on?: string | null; port?: string };
  /** No tag at this end: zoomed out below `TAGS_FROM_ZOOM`, or another stub from its device carries it. */
  noTag?: boolean;
  /** One of several stubs leaving its device the same way under one tag (`mergePanelTags`): drawn as a hairline, so
   * a panel's stubs side by side do not merge into one block over the names (`STUB_SHARED_WIDTH_PX`). */
  shared?: boolean;
  /** The far ends a tag names when it stands for several (`mergePanelTags`): a press opens them as a list, and each
   * entry pans to its own. */
  many?: readonly StubFar[];
}

/** One far end in a tag's list: what it says, and the device it pans to. */
export interface StubFar {
  text: string;
  panTo: string;
}

/** A stub's start and its way up (-1) or down (1). */
export interface StubOut {
  x: number;
  y: number;
  dir: 1 | -1;
}

/** How wide a stub under a shared tag draws, flow px. */
export const STUB_SHARED_WIDTH_PX = 1;

/** Below this zoom no stub draws a tag: at a whole hall, one tag a trunk covered the racks (card i72). */
export const TAGS_FROM_ZOOM = 0.25;

/** Where a stub leaves its port: out of the end of the port nearer its rack frame's top or bottom, and that way, so
 * a stub never runs the length of its rack (the core rack's panels sit at its top). Without a frame, `lead`. */
export function stubOut(box: PortPoint, frame: StubEnd['frame'], lead: StubOut): StubOut {
  if (frame == null) return lead;
  const up = box.y - frame.top <= frame.bottom - (box.y + box.h);
  return { x: box.x + box.w / 2, y: up ? box.y : box.y + box.h, dir: up ? -1 : 1 };
}

/** Each end's stub, or null for an end that draws none: the end off screen, whose tag nobody would see. */
export type StubPair = [StubEnd | null, StubEnd | null];

/** A cable or band drawn as stubs: each end's stub, and the box each starts from (a port's, or for a port
 * with no box on the face shown, its device's). */
export interface Stubbed {
  stub: StubPair;
  ends: [PortPoint, PortPoint];
}

/** An end this far (screen px) outside the visible canvas still counts as visible. */
export const STUB_INSET_PX = 24;
/** A stubbed cable returns to a full line only once its end is this far inside the canvas. */
export const STUB_HYSTERESIS_PX = 12;

export interface Rect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

/** The visible canvas in flow coordinates for a viewport and the pane's size. */
export function visibleRect(vp: { x: number; y: number; zoom: number }, size: { width: number; height: number }): Rect {
  return { x0: -vp.x / vp.zoom, y0: -vp.y / vp.zoom, x1: (size.width - vp.x) / vp.zoom, y1: (size.height - vp.y) / vp.zoom };
}

/** Whether `pt` is off screen; sticky, so a cable at the edge does not keep toggling. */
export function endOffScreen(pt: Pt, rect: Rect, zoom: number, wasStub: boolean): boolean {
  const m = (wasStub ? -STUB_HYSTERESIS_PX : STUB_INSET_PX) / zoom;
  return pt.x < rect.x0 - m || pt.x > rect.x1 + m || pt.y < rect.y0 - m || pt.y > rect.y1 + m;
}

/** How far (screen px) inside the visible canvas an end's box must reach to count as on screen. */
export const ON_SCREEN_BY_PX = 1;

/**
 * Whether an end's box is off screen as React Flow sees it. Drawing only what is on screen, it draws a stub only
 * while the stub's device meets the screen (`stubEdges.ts`, `virtualise.ts`), so a stub is drawn for an end only
 * while its box (inside its device's) reaches `ON_SCREEN_BY_PX` into the screen: never a stub, or its tag, that
 * one drawing would show and the other leave out. A stubbed cable returns to a whole line only once the box
 * reaches `STUB_HYSTERESIS_PX` in, so a cable at the edge does not keep toggling.
 */
export function boxOffScreen(box: PortPoint, rect: Rect, zoom: number, wasStub: boolean): boolean {
  const m = (wasStub ? STUB_HYSTERESIS_PX : ON_SCREEN_BY_PX) / zoom;
  return box.x + box.w < rect.x0 + m || box.x > rect.x1 - m || box.y + box.h < rect.y0 + m || box.y > rect.y1 - m;
}

/** "→ sw-09 · in rack R7"; the rack part is left out when the far end sits in none. */
export function stubTagText(hostname: string, rackLabel: string | null, count = 1, on: string | null = null, port = ''): string {
  const name = hostname === '' ? 'unnamed device' : hostname;
  const where = rackLabel != null && rackLabel !== '' ? ` · in rack ${rackLabel}` : on != null && on !== '' ? ` · ${on}` : '';
  return `→ ${name}${port !== '' ? ` ${port}` : ''}${where}${count > 1 ? ` · ×${count}` : ''}`;
}

/** The zoom tags are drawn for: bucketed, so only a real zoom change re-renders them. */
export const tagZoom = (zoom: number): number => Math.max(0.05, Math.round(zoom * 20) / 20);

/** One end's stub run from `p` heading `d`. A vertical stub runs on past its rack's frame edge so the tag at its
 * tip sits in the gap, clear of the frame and any header. */
export function stubRunFor(p: Pt, d: { dx: number; dy: number }, frame: StubEnd['frame'], zoom: number): { d: string; end: Pt } {
  const clearY = frame == null ? undefined : d.dy > 0 ? frame.bottom : frame.top;
  const past = clearY != null && d.dx === 0 && (clearY - p.y) * d.dy >= 0 ? Math.abs(clearY - p.y) + 6 / zoom : 0;
  return stubRun(p, d.dx, d.dy, Math.max(STUB_RUN_PX, past));
}

/** A straight run of `len` px from `from` along the unit direction `(dx, dy)`. */
export function stubRun(from: Pt, dx: number, dy: number, len = STUB_RUN_PX): { d: string; end: Pt } {
  const end = { x: from.x + dx * len, y: from.y + dy * len };
  return { d: `M ${from.x} ${from.y} L ${end.x} ${end.y}`, end };
}

/** The unit direction from `a` toward `b`, snapped to the dominant axis so a stub
 * leaves square to the edge it starts from. */
export function axisToward(a: Pt, b: Pt): { dx: number; dy: number } {
  const ddx = b.x - a.x;
  const ddy = b.y - a.y;
  return Math.abs(ddx) >= Math.abs(ddy) ? { dx: ddx >= 0 ? 1 : -1, dy: 0 } : { dx: 0, dy: ddy >= 0 ? 1 : -1 };
}

/** A stub tag's box (`drawing.css`'s `.drawing-stub__tag`): mono text at 1.2 lines, 2 px by 6 px of padding and a
 * hairline border, with 2 px kept between two tags. Its tip sits at the tag's edge, so the first line is at 0. */
const STUB_TAG_METRICS: LabelMetrics = { charEm: 0.6, padEm: 0, padPx: 14, lineEm: 1.2, gapPx: 8, firstEm: 0 };

/** One tag to be placed: where its stub's tip is, which way it hangs, and the end it belongs to. */
export interface TagSpot {
  key: string;
  /** The device the stub starts from. */
  own: string;
  tip: Pt;
  /** 1: the tag hangs below its tip; -1: above. */
  dir: 1 | -1;
  end: StubEnd;
}

/** Far ends in a tag's list run as people count: a2 before a10. */
const naturalOrder = new Intl.Collator('en', { numeric: true }).compare;

/**
 * One tag per device and side: every stub leaving one patch panel (or any device) the same way names its far ends
 * in one tag with their count (card i72's core rack had a tower of 67). The tag kept is the one nearest the middle
 * of the others; it names the one far end they share, or how many devices in how many racks, and holds them for its
 * list. The rest draw their stubs and no tag. Returns the tags kept, to be spaced by `packStubTags`.
 */
export function mergePanelTags(spots: readonly TagSpot[]): TagSpot[] {
  const groups = new Map<string, TagSpot[]>();
  for (const s of spots) {
    const k = `${s.own}|${s.dir}`;
    const g = groups.get(k);
    if (g == null) groups.set(k, [s]);
    else g.push(s);
  }
  const kept: TagSpot[] = [];
  for (const g of groups.values()) {
    if (g.length === 1) {
      kept.push(g[0]!);
      continue;
    }
    const mid = g.reduce((n, s) => n + s.tip.x, 0) / g.length;
    const lead = g.reduce((a, b) => (Math.abs(b.tip.x - mid) < Math.abs(a.tip.x - mid) ? b : a));
    for (const s of g) {
      s.end.shared = true;
      if (s !== lead) s.end.noTag = true;
    }
    const fars = g.map((s) => ({ ...(s.end.far ?? { name: s.end.text, rack: null, count: 1 }), panTo: s.end.panTo }));
    const count = fars.reduce((n, f) => n + f.count, 0);
    const names = [...new Set(fars.map((f) => f.name))].sort();
    const racks = [...new Set(fars.map((f) => f.rack ?? ''))];
    if (names.length === 1) {
      lead.end.text = stubTagText(names[0]!, fars[0]!.rack, count, fars[0]!.on ?? null, fars.length === 1 ? (fars[0]!.port ?? '') : '');
    } else {
      const where = racks.length === 1 ? ` · in rack ${racks[0]}` : names.length === racks.length ? '' : ` in ${racks.length} racks`;
      const what = racks.length > 1 && names.length === racks.length ? `${racks.length} racks` : `${names.length} devices`;
      lead.end.text = `→ ${what}${where} · ×${count}`;
      lead.end.many = fars
        .map((f) => ({ text: `${f.name === '' ? 'unnamed device' : f.name}${f.rack != null && f.rack !== '' ? ` · in rack ${f.rack}` : ''}${f.count > 1 ? ` · ×${f.count}` : ''}`, panTo: f.panTo }))
        .sort((a, b) => naturalOrder(a.text, b.text));
    }
    kept.push(lead);
  }
  return kept;
}

/** Tags that would land on one another are spaced out, with the packer port labels use (`placeLabels`): tags on
 * one side of an aisle go left to right, and one that would touch its neighbour steps a line further out. Tips
 * a tag's height apart or less count as one stack, from the tip nearest the rack, so racks of different heights
 * side by side still share it. Sets each end's `nudge`. `zoom` is the zoom tags are drawn for (`tagZoom`). */
export function packStubTags(spots: readonly TagSpot[], zoom: number): void {
  const font = 12 / zoom;
  const tall = font * STUB_TAG_METRICS.lineEm + STUB_TAG_METRICS.gapPx;
  // Each stack's base: the tip nearest its racks (the highest for tags hanging down, the lowest for tags above).
  const base = new Map<TagSpot, number>();
  for (const dir of [1, -1] as const) {
    const side = spots.filter((s) => s.dir === dir).sort((a, b) => (a.tip.y - b.tip.y) * dir);
    let start = 0;
    for (let i = 1; i <= side.length; i += 1) {
      if (i < side.length && Math.abs(side[i]!.tip.y - side[i - 1]!.tip.y) <= tall) continue;
      for (let j = start; j < i; j += 1) base.set(side[j]!, side[start]!.tip.y);
      start = i;
    }
  }
  const placed = placeLabels(
    spots.map((s) => ({ key: s.key, x: s.tip.x, y: base.get(s) ?? s.tip.y, dir: s.dir, text: s.end.text })),
    font,
    STUB_TAG_METRICS,
  );
  // Then across stacks: the two sides of one aisle, or stacks side by side, can still meet. Each tag, nearest its
  // rack first, steps a line further out until it touches no tag already placed.
  const w = (s: TagSpot) => s.end.text.length * font * STUB_TAG_METRICS.charEm + STUB_TAG_METRICS.padPx;
  const h = font * STUB_TAG_METRICS.lineEm + STUB_TAG_METRICS.gapPx - 2;
  const order = [...spots].sort((a, b) => Math.abs(placed.get(a.key)?.dy ?? 0) - Math.abs(placed.get(b.key)?.dy ?? 0));
  const CELL = 512;
  const grid = new Map<number, { x: number; y: number; w: number; h: number }[]>();
  const cells = (x0: number, x1: number) => Array.from({ length: Math.floor(x1 / CELL) - Math.floor(x0 / CELL) + 1 }, (_, i) => Math.floor(x0 / CELL) + i);
  for (const s of order) {
    const width = w(s);
    const x = s.tip.x - width / 2;
    let dy = (placed.get(s.key)?.dy ?? 0) + (base.get(s) ?? s.tip.y) - s.tip.y;
    const rectAt = (d: number) => ({ x, y: s.dir > 0 ? s.tip.y + d : s.tip.y + d - h, w: width, h });
    const hits = (r: { x: number; y: number; w: number; h: number }) =>
      cells(r.x, r.x + r.w).some((c) => (grid.get(c) ?? []).some((o) => r.x < o.x + o.w && o.x < r.x + r.w && r.y < o.y + o.h && o.y < r.y + r.h));
    for (let n = 0; n < 200 && hits(rectAt(dy)); n += 1) dy += s.dir * (h + 2);
    const r = rectAt(dy);
    for (const c of cells(r.x, r.x + r.w)) grid.set(c, [...(grid.get(c) ?? []), r]);
    s.end.nudge = dy === 0 ? undefined : { dx: 0, dy };
  }
}
