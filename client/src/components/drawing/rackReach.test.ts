import type { Edge, Node } from '@xyflow/react';
import { describe, expect, it } from 'vitest';

import { SAG_CAP_PX } from './cablePhysics';
import { chassisNodeId, rackNodeId } from './nodeId';
import { newReachHeld, onReach, REACH_BELOW_PX, REACH_HANDLE, REACH_SIDE_PX, reachNodeId, reachNodeOf, reachNodesFor } from './rackReach';

const rack = (id: string, x: number, y: number): Node => ({
  id: rackNodeId(id),
  type: 'rack',
  position: { x, y },
  width: 300,
  height: 900,
  data: { rack: { id } },
});

type Data = { stub?: unknown; ends?: readonly [unknown, unknown]; anchors?: readonly [unknown, unknown] };
const box = { x: 0, y: 0, w: 10, h: 10 };
const cable = (data: Data): Edge<Data> => ({
  id: 'c1',
  source: chassisNodeId('a'),
  sourceHandle: 'p1',
  target: chassisNodeId('b'),
  targetHandle: 'p2',
  data,
});

describe("a rack's reach (i72 fix 4)", () => {
  it('takes in the frame, the gap beside and above it, and the deepest dip below it', () => {
    const reach = reachNodeOf(rack('R1', 1000, 2000));
    expect(reach).toMatchObject({ id: reachNodeId('R1'), type: 'reach', position: { x: 1000 - REACH_SIDE_PX, y: 2000 - REACH_SIDE_PX } });
    expect(reach.width).toBe(300 + 2 * REACH_SIDE_PX);
    expect(reach.height).toBe(900 + REACH_SIDE_PX + REACH_BELOW_PX);
    expect(REACH_BELOW_PX).toBeGreaterThan(SAG_CAP_PX);
  });
  it('is seen by nothing: no pointer, focus, selection, drag or screen reader', () => {
    const reach = reachNodeOf(rack('R1', 0, 0));
    expect(reach).toMatchObject({ selectable: false, draggable: false, focusable: false, deletable: false, connectable: false });
    expect(reach.style).toMatchObject({ pointerEvents: 'none', visibility: 'hidden' });
    expect(reach.domAttributes).toEqual({ 'aria-hidden': true });
  });
  it('keeps its identity, and the list its own, while the racks keep theirs', () => {
    const held = newReachHeld();
    const racks = [rack('R1', 0, 0), rack('R2', 400, 0)];
    const first = reachNodesFor([...racks, { id: 'chassis:x', position: { x: 0, y: 0 }, data: {} }], held);
    expect(first.map((n) => n.id)).toEqual([reachNodeId('R1'), reachNodeId('R2')]);
    expect(reachNodesFor(racks, held)).toBe(first);
    const moved = reachNodesFor([racks[0]!, rack('R2', 800, 0)], held);
    expect(moved).not.toBe(first);
    expect(moved[0]).toBe(first[0]);
    expect(moved[1]!.position.x).toBe(800 - REACH_SIDE_PX);
  });
});

describe('a cable drawn whole hangs on its racks’ reaches (i72 fix 4)', () => {
  it('between two rack devices with boxes of their own', () => {
    const out = onReach(cable({ ends: [box, box] }), ['R1', 'R2']);
    expect(out).toMatchObject({ id: 'c1', source: reachNodeId('R1'), sourceHandle: REACH_HANDLE, target: reachNodeId('R2'), targetHandle: REACH_HANDLE });
  });
  it('but not drawn as stubs, with an end out of a rack, or with an end drawn from its own handle', () => {
    const stubbed = cable({ ends: [box, box], stub: [null, null] });
    expect(onReach(stubbed, ['R1', 'R2'])).toBe(stubbed);
    const offRack = cable({ ends: [box, box] });
    expect(onReach(offRack, ['R1', null])).toBe(offRack);
    const handled = cable({ ends: [box, null] });
    expect(onReach(handled, ['R1', 'R2'])).toBe(handled);
  });
});

describe('a band with no port box at either end (rear ports)', () => {
  const anchors = [{ x: 28, y: 1528 }, { x: 424, y: 1528 }] as const;
  // The six lonN-a01-cpp1 to lonN-a0M-pp1 bands of the estate scene dip 65, 126 and 187 px below their devices,
  // which React Flow's own box test (the two devices) left out: they went undrawn while their dips were on screen.
  it.each(['lon1-a01-cpp1 to lon1-a02-pp1', 'lon1-a01-cpp1 to lon1-a03-pp1', 'lon1-a01-cpp1 to lon1-a04-pp1', 'lon2-a01-cpp1 to lon2-a02-pp1', 'lon2-a01-cpp1 to lon2-a03-pp1', 'lon2-a01-cpp1 to lon2-a04-pp1'])(
    'hangs on its racks’ reaches once it carries its anchors: %s',
    () => {
      const out = onReach(cable({ ends: [null, null], anchors }), ['R1', 'R2']);
      expect(out).toMatchObject({ source: reachNodeId('R1'), target: reachNodeId('R2'), sourceHandle: REACH_HANDLE, targetHandle: REACH_HANDLE });
    },
  );
  it('and stays on its devices without them', () => {
    const bare = cable({ ends: [null, null] });
    expect(onReach(bare, ['R1', 'R2'])).toBe(bare);
  });
  it('and with a stub, even with them', () => {
    const stubbed = cable({ ends: [null, null], anchors, stub: [null, null] });
    expect(onReach(stubbed, ['R1', 'R2'])).toBe(stubbed);
  });
});
