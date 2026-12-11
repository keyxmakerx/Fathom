// Where the opening fit stops on an empty design (r115 thread 4, finished for alpha): the stand-in rack is fitted
// into the room above the "An empty design" note, so the note never sits on the rack's lower units.

import type { FitSides } from './geometry';

/** Space kept between the bottom of the rack and the top of the note, in screen pixels. */
export const NOTE_GAP_PX = 16;

/** The fit's own padding on every other side, as React Flow reads it (a share of the pane). */
const SIDE_PADDING = 0.1;

type Box = { top: number; bottom: number; height: number };
type Side = `${number}%` | `${number}px`;

/** The fit's padding with the note's room taken off the bottom: `0.1` as before when there is no note, or the
 * note does not reach into the pane. The bottom is in pixels, the rest stays a share of the pane. */
export function paddingClearOf(pane: Box | null, note: Box | null): number | { top: Side; right: Side; left: Side; bottom: Side } {
  if (pane == null || note == null || pane.height <= 0) return SIDE_PADDING;
  const covered = pane.bottom - note.top;
  if (covered <= 0 || note.top < pane.top) return SIDE_PADDING;
  const side: Side = `${SIDE_PADDING * 100}%`;
  return { top: side, right: side, left: side, bottom: `${Math.round(covered + NOTE_GAP_PX)}px` };
}

/** A fit's padding, already clear of the tool row and the zoom buttons (`geometry.paddingClearOf`), with the note's
 * room kept free at the bottom too: whichever of the two reaches higher wins. A plain numeric padding takes the
 * note's padding as it is. */
export function clearOfNote(padding: number | FitSides, pane: Box | null, note: Box | null): number | FitSides | ReturnType<typeof paddingClearOf> {
  const forNote = paddingClearOf(pane, note);
  if (typeof forNote === 'number') return padding;
  if (typeof padding === 'number') return forNote;
  return parseFloat(forNote.bottom) > parseFloat(padding.bottom) ? { ...padding, bottom: forNote.bottom as `${number}px` } : padding;
}
