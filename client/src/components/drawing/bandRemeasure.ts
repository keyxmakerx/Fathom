import { useReactFlow, useUpdateNodeInternals } from '@xyflow/react';
import { useEffect, useMemo, useRef } from 'react';

import type { Rect } from './stubs';

/** Flow px around the screen still counted as on it, so a node just past the edge is ready when it scrolls in. */
const MARGIN_PX = 400;

/** Whether a node's box, in flow space, meets the screen widened by the margin. */
export function meetsScreen(box: { x: number; y: number; width: number; height: number }, rect: Rect, margin = MARGIN_PX): boolean {
  return box.x <= rect.x1 + margin && box.x + box.width >= rect.x0 - margin && box.y <= rect.y1 + margin && box.y + box.height >= rect.y0 - margin;
}

/** The ids, of `ids`, on screen and not yet measured at `band`; each is marked measured at it. */
export function dueForMeasure(
  ids: readonly string[],
  band: number,
  rect: Rect,
  boxOf: (id: string) => { x: number; y: number; width: number; height: number } | null,
  measuredAt: Map<string, number>,
): string[] {
  const due: string[] = [];
  for (const id of ids) {
    if (measuredAt.get(id) === band) continue;
    const box = boxOf(id);
    if (box == null || !meetsScreen(box, rect)) continue;
    measuredAt.set(id, band);
    due.push(id);
  }
  return due;
}

/** Up to `max` of `ids` not yet measured at `band`, marked measured: the off-screen rest, a batch at a time. */
export function nextBatch(ids: readonly string[], band: number, measuredAt: Map<string, number>, max: number): string[] {
  const due: string[] = [];
  for (const id of ids) {
    if (due.length >= max) break;
    if (measuredAt.get(id) === band) continue;
    measuredAt.set(id, band);
    due.push(id);
  }
  return due;
}

/** Nodes measured in one idle slice, small enough that a slice fits in the spare time of a frame. */
const IDLE_BATCH = 24;

type Cancel = () => void;
/** Run `fn` when the browser is idle (or soon, where it has no idle callback). */
function whenIdle(fn: () => void): Cancel {
  if (typeof requestIdleCallback === 'function') {
    const h = requestIdleCallback(fn);
    return () => cancelIdleCallback(h);
  }
  const h = setTimeout(fn, 16);
  return () => clearTimeout(h);
}

/**
 * A wall's or a shelf's port glyphs keep their size on screen, so each zoom band moves its ports inside its box, and
 * React Flow, which measures handles only when a node's size changes, has to be told to measure them again or cables
 * end where the ports were (sign-off r160). Measuring every one at each band cost about 0.7 s a crossing at estate
 * size (#72), so those on screen are measured at once, and the rest a small batch at a time while the browser is idle
 * (or at once, if one comes into view first). A cable off screen may end a few pixels from its port for a moment.
 */
export function useBandRemeasure(remeasureKey: string, band: number, rect: Rect): void {
  const rf = useReactFlow();
  const update = useUpdateNodeInternals();
  const measuredAt = useRef(new Map<string, number>());
  const bandRef = useRef(band);
  bandRef.current = band;
  const ids = useMemo(() => (remeasureKey === '' ? [] : remeasureKey.split('|')), [remeasureKey]);
  const { x0, y0, x1, y1 } = rect;
  // A new set of surfaces is measured whole, as before (#72 only had a band crossing to make cheap).
  useEffect(() => {
    if (ids.length === 0) return;
    measuredAt.current.clear();
    for (const id of ids) measuredAt.current.set(id, bandRef.current);
    update(ids as string[]);
  }, [ids, update]);
  useEffect(() => {
    const boxOf = (id: string) => {
      const n = rf.getInternalNode(id);
      if (n == null) return null;
      const { x, y } = n.internals.positionAbsolute;
      return { x, y, width: n.measured.width ?? 0, height: n.measured.height ?? 0 };
    };
    const due = dueForMeasure(ids, band, { x0, y0, x1, y1 }, boxOf, measuredAt.current);
    if (due.length > 0) update(due);
    let cancel: Cancel | null = null;
    const step = () => {
      const batch = nextBatch(ids, band, measuredAt.current, IDLE_BATCH);
      if (batch.length === 0) return;
      update(batch);
      cancel = whenIdle(step);
    };
    cancel = whenIdle(step);
    return () => cancel?.();
  }, [ids, band, x0, y0, x1, y1, rf, update]);
}
