import type { Edge, Node } from '@xyflow/react';

import { SAG_CAP_PX } from './cablePhysics';
import { RACK_GAP_PX } from './rows';

/**
 * A rack's reach: an unseen node around its frame, as far as a cable drawn whole between its devices and its
 * neighbours' can go (the i72 plan's fix 4). React Flow's on-screen test for an edge is the box around the two
 * nodes it runs between (`virtualise.ts`); between two devices that box leaves out the cable's dip, which hangs
 * below the lower port by up to `SAG_CAP_PX`, so a cable whose devices were both just off screen went undrawn while
 * its dip was on it. Hung on its racks' reaches instead, its box takes in the dip. A cable drawn whole runs within
 * one row and at most three racks (`farStubs.ts`), so the two reaches it hangs on hold all of it.
 *
 * Only for a drawing large enough to draw only what is on screen; a small one keeps every edge on its devices.
 */
export const REACH_TYPE = 'reach';
/** The handle a reach has, named as every device's own (`ChassisNode.tsx`), so an edge hangs on either alike. */
export const REACH_HANDLE = '__bundle__';
/** Past the frame's sides and top: a cable's lead and the cable runs beside a rack sit in the gap. */
export const REACH_SIDE_PX = RACK_GAP_PX;
/** Below the frame: the lowest port's cable dips at most `SAG_CAP_PX` below it, and a run's lane a little more. */
export const REACH_BELOW_PX = SAG_CAP_PX + RACK_GAP_PX;

export const reachNodeId = (rackId: string): string => `reach:${rackId}`;

/** A rack's reach node, from its own node (`buildDrawingNodes.ts`): where the frame is drawn, and its size. */
export function reachNodeOf(rack: Node): Node {
  const rackId = (rack.data as { rack?: { id: string } }).rack?.id ?? rack.id;
  const width = (rack.width ?? 0) + 2 * REACH_SIDE_PX;
  const height = (rack.height ?? 0) + REACH_SIDE_PX + REACH_BELOW_PX;
  return {
    id: reachNodeId(rackId),
    type: REACH_TYPE,
    position: { x: rack.position.x - REACH_SIDE_PX, y: rack.position.y - REACH_SIDE_PX },
    width,
    height,
    // Seen by nothing and nobody: no pointer, no focus, no selection, no screen reader, no small map.
    style: { width, height, pointerEvents: 'none', visibility: 'hidden' },
    hidden: rack.hidden,
    selectable: false,
    draggable: false,
    focusable: false,
    deletable: false,
    connectable: false,
    domAttributes: { 'aria-hidden': true },
    data: {},
  };
}

/** The reaches last built, kept by the caller between renders. */
export interface ReachHeld {
  byRack: Map<string, { rack: Node; reach: Node }>;
  last: Node[];
}

export const newReachHeld = (): ReachHeld => ({ byRack: new Map(), last: [] });

/** Each rack's reach. A reach keeps its identity while its rack's node keeps its own, and the list keeps its
 * identity while every reach in it does, so React Flow takes nothing as changed. */
export function reachNodesFor(nodes: readonly Node[], held: ReachHeld): Node[] {
  const out: Node[] = [];
  const seen = new Set<string>();
  for (const n of nodes) {
    if (n.type !== 'rack') continue;
    seen.add(n.id);
    let h = held.byRack.get(n.id);
    if (h?.rack !== n) {
      h = { rack: n, reach: reachNodeOf(n) };
      held.byRack.set(n.id, h);
    }
    out.push(h.reach);
  }
  for (const id of held.byRack.keys()) if (!seen.has(id)) held.byRack.delete(id);
  if (out.length !== held.last.length || out.some((r, i) => r !== held.last[i])) held.last = out;
  return held.last;
}

interface ReachableData extends Record<string, unknown> {
  stub?: unknown;
  ends?: readonly [unknown, unknown];
  anchors?: readonly [unknown, unknown];
}

/**
 * A cable or band drawn whole between two rack devices, hung on their racks' reaches. One drawn as stubs stays
 * as it is (its stubs hang on their own devices, `stubEdges.ts`), as does one with an end drawn from React Flow's
 * own handle (no box of its own, such as a port on a wall), whose line starts where the edge does, unless the band
 * carries its anchors.
 */
export function onReach<E extends Edge<ReachableData>>(edge: E, racks: readonly [string | null | undefined, string | null | undefined]): E {
  const [a, b] = racks;
  const ends = edge.data?.ends;
  // A band with neither end boxed carries its own anchors, so it hangs on the reaches too and starts where it did.
  const placed = edge.data?.anchors != null || (ends?.[0] != null && ends[1] != null);
  if (a == null || b == null || edge.data?.stub != null || !placed) return edge;
  return { ...edge, source: reachNodeId(a), sourceHandle: REACH_HANDLE, target: reachNodeId(b), targetHandle: REACH_HANDLE };
}
