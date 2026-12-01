// Far out, a rack device's ports are not drawn, and each cable ends in a coloured square where its port is
// (`CableEdge.tsx`'s `PortPip`). The square is part of the cable's drawing, which lies under the device, so the
// pointer could not reach it: pointing at one said only what the device is. `ChassisNode.tsx` lays an unseen
// spot over each one. Pointing at the spot is pointing at the cable: the cable lights and its hover card says
// where it goes. A press, a double-click, a right-click and a drag there are still the device's.

const CANVAS_SELECTOR = '.shell__drawing';

// The spot carries `data-cable-end` (the cable) and `data-cable-end-port` (the port its end is at); the coloured
// square carries `data-pip-port`.

type Spot = Pick<HTMLElement, 'closest' | 'dataset'>;

/** Whether the coloured end at a port is drawn just now. It is not when the cable is hidden, runs in a band with
 * others, is cut to a stub, or is a power lead that goes to the rail: the spot then says nothing. */
export function cableEndIsDrawn(spot: Pick<Element, 'closest'>, portId: string): boolean {
  return spot.closest(CANVAS_SELECTOR)?.querySelector(`.drawing-cable__pip[data-pip-port="${CSS.escape(portId)}"]`) != null;
}

/** The cable an element stands for, when the element is a coloured end's spot and the end is drawn. */
export function cableEndOf<T extends Spot>(el: T | null): { el: T; id: string } | null {
  const spot = (el?.closest('[data-cable-end]') ?? null) as T | null;
  const id = spot?.dataset.cableEnd;
  const portId = spot?.dataset.cableEndPort;
  if (spot == null || id == null || portId == null) return null;
  return cableEndIsDrawn(spot, portId) ? { el: spot, id } : null;
}
