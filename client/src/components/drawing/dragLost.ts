// React Flow begins a drag at the first move past its threshold and measures from the pointer there, not from
// where the button went down. What the pointer covered before that is lost, and the node trails the pointer by it
// for the whole drag. Far out that gap is more than half a rack unit, so a device brought back to where the
// pointer pressed sat over the next unit and landed there (sign-off r167). The gap is worked out here, in the
// drawing's own pixels, and added back while a rack or a rack device is dragged.

import type { Pt } from './cableRoute';

const NONE: Pt = { x: 0, y: 0 };

/** Further than this from the press, the start is not this drag's first step, and nothing is added back. */
export const MOST_LOST_PX = 48;

/** Where a mouse or a touch event is on the page. Null where the event does not say. */
export function pointerAt(event: unknown): Pt | null {
  const e = event as { clientX?: unknown; clientY?: unknown; touches?: ArrayLike<{ clientX: number; clientY: number }> } | null;
  if (e == null) return null;
  if (typeof e.clientX === 'number' && typeof e.clientY === 'number') return { x: e.clientX, y: e.clientY };
  const touch = e.touches?.[0];
  return touch != null ? { x: touch.clientX, y: touch.clientY } : null;
}

/** How far the pointer had gone from where it pressed when the drag began, in the drawing's pixels at `zoom`. */
export function dragLost(press: Pt | null, start: Pt | null, zoom: number): Pt {
  if (press == null || start == null || !(zoom > 0)) return NONE;
  const dx = start.x - press.x;
  const dy = start.y - press.y;
  if (Math.hypot(dx, dy) > MOST_LOST_PX) return NONE;
  return { x: dx / zoom, y: dy / zoom };
}
