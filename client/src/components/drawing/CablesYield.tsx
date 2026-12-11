import { useEffect, type RefObject } from 'react';
import { useReactFlow } from '@xyflow/react';

import { hoverCablesAt } from './cableHover';
import { thingUnder, wallThingOf, YIELD_ATTR, yields } from './cableYield';
import { useLiveStore } from './liveStore';

/** While the pointer is on a port or a device on a wall, the cables drawn over it give way (`cableYield.ts`).
 * Set straight on the drawing, as `CableFocus` is, so a move of the pointer re-renders nothing. */
export function CablesYield({ container }: { container: RefObject<HTMLDivElement | null> }) {
  const store = useLiveStore();
  const rf = useReactFlow();
  useEffect(() => {
    const root = container.current;
    if (root == null) return undefined;
    const set = (on: boolean) => {
      if (store.getState().cablesYield === on) return;
      if (on) root.setAttribute(YIELD_ATTR, '');
      else root.removeAttribute(YIELD_ATTR);
      // The cable the pointer had lit is no longer what the pointer is on.
      store.setState(on ? { cablesYield: true, hoveredCableId: null, hoverStack: [] } : { cablesYield: false });
    };
    const onMove = (event: PointerEvent) => {
      // A drag keeps what it started on. A finger has no hover: its press is passed on instead (`passToWallThing`).
      if (event.buttons !== 0 || event.pointerType === 'touch' || !(event.target instanceof Element)) return;
      // On the thing itself, or on a cable drawn over it.
      const on = wallThingOf(event.target) != null || (yields(event.target) && thingUnder(document.elementsFromPoint(event.clientX, event.clientY)) != null);
      if (on === store.getState().cablesYield) return;
      set(on);
      // Off the thing and straight onto a cable: the cable hears nothing until the pointer moves again, so it is
      // lit from here.
      if (!on && document.elementFromPoint(event.clientX, event.clientY)?.closest('.drawing-cable .drawing-cable__hit') != null) {
        hoverCablesAt(store, rf.screenToFlowPosition({ x: event.clientX, y: event.clientY }));
      }
    };
    // The camera moves the drawing under a pointer that has not moved: start again from the next move.
    const off = () => set(false);
    const onDown = (event: PointerEvent) => {
      if (store.getState().cablesYield && (!(event.target instanceof Element) || wallThingOf(event.target) == null)) set(false);
    };
    root.addEventListener('pointermove', onMove, true);
    root.addEventListener('pointerdown', onDown, true);
    root.addEventListener('wheel', off, { capture: true, passive: true });
    root.addEventListener('pointerleave', off);
    return () => {
      root.removeEventListener('pointermove', onMove, true);
      root.removeEventListener('pointerdown', onDown, true);
      root.removeEventListener('wheel', off, true);
      root.removeEventListener('pointerleave', off);
      set(false);
    };
  }, [container, store, rf]);
  return null;
}
