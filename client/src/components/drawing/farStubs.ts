import type { Pt } from './stubs';

/** ADR-0061 line 83: "A cable whose far end is off screen or far away ends in a stub with a far-end tag,
 * automatically." Which cables are far away, and which of their ends draw a stub. Pure; `Drawing.tsx` asks it
 * for each cable and band, and `stubs.ts` draws what it says.
 *
 * Far away (the i72 plan's default, 12 December 2026): the two ends are in racks in different rows (a row
 * band stands for a row, a room or a site on the canvas), or more than `FAR_RACKS` racks apart in one row.
 * Closer than that a cable draws whole, as it always has, so a cable between neighbouring racks is a line
 * you can follow. An end that is not in a rack (a shelf, a wall) is never far away: those draw as before. */

/** More racks apart than this in one row is far away. */
export const FAR_RACKS = 3;
/** Racks whose tops differ by more than this, flow px, are in different rows: a dragged rack may sit a little off
 * its row's line and is still in it. Rows are a rack's height and a gap apart, far more than this. */
export const SAME_ROW_PX = 200;

/** Are two racks, by where their nodes are drawn, far apart? `pitch` is the step from one rack to the next in a
 * row. By place on the canvas, not by row and bay, because that is what the person sees: a rack with no bay
 * typed still draws in a slot. Unknown racks (an end not in a rack) are not far apart. */
export function farApart(a: Pt | undefined, b: Pt | undefined, pitch: number): boolean {
  if (a == null || b == null) return false;
  return Math.abs(a.y - b.y) > SAME_ROW_PX || Math.abs(a.x - b.x) > (FAR_RACKS + 0.5) * pitch;
}

/** Which ends of a cable draw a stub, or null when it draws whole. `far`: its racks are far apart;
 * `off`: whether each end is off screen. */
export function stubEnds(far: boolean, off: readonly [boolean, boolean]): readonly [boolean, boolean] | null {
  if (!far && !off[0] && !off[1]) return null;
  return BOTH;
}

const BOTH = [true, true] as const;
