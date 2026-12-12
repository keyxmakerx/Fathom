import { useStoreApi } from '@xyflow/react';
import { useEffect, useState } from 'react';

/** Nodes from which the canvas draws only what is on screen: an estate, not a closet (#72). A setting only the
 * drive harness changes (`drive-estate.mjs` draws everything on a second page, to compare against). */
export const drawOnScreen = { from: 800 };

/** Whether a drawing of this many nodes is large enough to draw only what is on screen. */
export const drawsOnScreen = (nodeCount: number): boolean => nodeCount >= drawOnScreen.from;

/** How often to look whether every node has been measured, until it has. */
const LOOK_EVERY_MS = 250;

/**
 * Whether React Flow should draw only the nodes and cables on screen. Its test for a cable is the box around the
 * two nodes it runs between, which holds all of what Fathom draws for it (the i72 plan's fix 4): a stub is an edge
 * from its own device to itself, drawn only while that device meets the screen (`stubEdges.ts`, `boxOffScreen`),
 * and a cable drawn whole hangs on its racks' reaches, which take in its dip (`rackReach.ts`). Only for a large
 * drawing (`drawsOnScreen`), and only once every node has been drawn and measured: React Flow places a cable's end
 * from its handle as last measured, so a node it has never drawn would have no cables at all. Once on, it stays on.
 */
export function useDrawOnScreen(large: boolean): boolean {
  const store = useStoreApi();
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
