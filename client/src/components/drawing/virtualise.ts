import { useStoreApi } from '@xyflow/react';
import { useEffect, useState } from 'react';

/** Nodes from which the canvas draws only what is on screen: an estate, not a closet (#72). */
export const DRAW_ON_SCREEN_FROM = 800;

/** How often to look whether every node has been measured, until it has. */
const LOOK_EVERY_MS = 250;

/**
 * Whether React Flow should draw only the nodes and cables on screen. Only for a large drawing, and only once every
 * node has been drawn and measured: React Flow places a cable's end from its port as last measured, so a device it
 * has never drawn would have no cables at all. Once on, it stays on.
 */
export function useDrawOnScreen(nodeCount: number): boolean {
  const store = useStoreApi();
  const large = nodeCount >= DRAW_ON_SCREEN_FROM;
  const [on, setOn] = useState(false);
  useEffect(() => {
    if (!large || on) return;
    const look = () => {
      const { nodeLookup } = store.getState();
      if (nodeLookup.size === 0) return false;
      for (const n of nodeLookup.values()) if (!n.hidden && n.internals.handleBounds == null) return false;
      setOn(true);
      return true;
    };
    if (look()) return;
    const timer = setInterval(() => {
      if (look()) clearInterval(timer);
    }, LOOK_EVERY_MS);
    return () => clearInterval(timer);
  }, [large, on, store]);
  return large && on;
}
