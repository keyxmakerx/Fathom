// The camera's zoom while a wheel, pinch or glide is still moving it. The bar's percentage comes from the place's
// state, which hears of a zoom only when the move ends (a re-render of the whole place, too dear to do on every
// step at estate size), so it showed the old value for about a quarter of a second (#72). The drawing says the
// percentage here as it moves; only the pill's number reads it.
import { useSyncExternalStore } from 'react';

let pct: number | null = null;
const listeners = new Set<() => void>();

/** The drawing's camera is at `next` percent; null when no drawing is following the camera. */
export function sayZoom(next: number | null): void {
  if (next === pct) return;
  pct = next;
  for (const l of listeners) l();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}
const read = (): number | null => pct;

/** The zoom to show: the moving camera's, or `settled` when none is said. */
export function useShownZoom(settled: number): number {
  return useSyncExternalStore(subscribe, read, read) ?? settled;
}
