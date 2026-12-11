// Where cables cross, the pointer picks one of them: the nearest, or the one Tabbed to (`cableHover.ts`). A press
// and a double-click there mean that cable, whichever one they landed on, so the cable's card and Details are
// about the same cable (sign-off r167).

import type { LiveStore } from './liveStore';

/** The cable a press or a double-click on `landedId` means. Where cables cross it is the one the pointer picked,
 * which need not be the one on top; anywhere else it is the one it landed on. */
export function cableMeant(store: LiveStore, landedId: string): string {
  const { hoveredCableId, hoverStack } = store.getState();
  return hoveredCableId != null && hoverStack.includes(hoveredCableId) ? hoveredCableId : landedId;
}
