// A double-click on a thing is the thing's own (`doubleClick.ts`): it opens, fits or steps in, and where it does
// none of those it does nothing. React Flow zooms on a double-click wherever a drag would move the view, and that
// is every thing that cannot be dragged: a Diagram box, a rack under the Pan tool, anything in a save from History
// or on a phone's canvas. Its filter reads one word for both, `nopan`. So the thing says `nopan` for the one event
// that could zoom and no longer, and a drag that starts on it still moves the view (sign-off r167).

import { useEffect, type RefObject } from 'react';

/** The things a double-click belongs to, as React Flow classes their nodes. A wall, a desk or a ceiling is ground
 * where nothing stands on it: a double-click there zooms, as on bare canvas. */
export const OWN_DOUBLE_CLICK =
  '.react-flow__node-rack, .react-flow__node-chassis, .react-flow__node-freeBox, .react-flow__node-label, .react-flow__node-diagramBox, .drawing-shelf, [data-device-chassis]';

/** The class React Flow's filter refuses a pan and a double-click zoom on. */
export const NO_PAN = 'nopan';

/** A double-click, and the end of a touch: React Flow hands a double tap to the same zoom from there. */
const COULD_ZOOM = ['dblclick', 'touchend'] as const;
/** What begins the next gesture, which must find the thing as it was. */
const NEXT_GESTURE = ['mousedown', 'touchstart', 'wheel'] as const;

/** The thing to mark for an event on `target`. Null where there is no thing there, and where it (or what holds
 * it) refuses a pan already, as anything that can be dragged does. */
export function thingToMark(target: EventTarget | null, things: string = OWN_DOUBLE_CLICK): Element | null {
  const thing = (target as Element | null)?.closest?.(things) ?? null;
  return thing == null || thing.closest(`.${NO_PAN}`) != null ? null : thing;
}

/** What `keepDoubleClick` listens on: the drawing's own element, which holds React Flow's. */
type Listens = Pick<HTMLElement, 'addEventListener' | 'removeEventListener'>;

/** Keeps a double-click or a double tap on a thing inside `container` from zooming. Returns its undoing. */
export function keepDoubleClick(container: Listens, things: string = OWN_DOUBLE_CLICK): () => void {
  let marked: Element | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const unmark = () => {
    marked?.classList.remove(NO_PAN);
    marked = null;
    clearTimeout(timer);
  };
  // On the way down, before React Flow's own listener further in hears the event.
  const mark = (event: Event) => {
    unmark();
    const thing = thingToMark(event.target, things);
    if (thing == null) return;
    thing.classList.add(NO_PAN);
    marked = thing;
    // React Flow stops a touch's end on its way up, so the listener below never hears it.
    timer = setTimeout(unmark, 0);
  };
  for (const type of COULD_ZOOM) container.addEventListener(type, mark, true);
  // On the way up, after React Flow has read it.
  container.addEventListener('dblclick', unmark);
  for (const type of NEXT_GESTURE) container.addEventListener(type, unmark, { capture: true, passive: true });
  return () => {
    for (const type of COULD_ZOOM) container.removeEventListener(type, mark, true);
    container.removeEventListener('dblclick', unmark);
    for (const type of NEXT_GESTURE) container.removeEventListener(type, unmark, true);
    unmark();
  };
}

/** `keepDoubleClick` for as long as the drawing is on the page. */
export function useOwnDoubleClick(container: RefObject<HTMLElement | null>): void {
  useEffect(() => {
    const el = container.current;
    return el == null ? undefined : keepDoubleClick(el);
  }, [container]);
}
