import type { Edge } from '@xyflow/react';

import { chassisNodeId } from './nodeId';
import type { StubPair } from './stubs';

/** What a stubbed edge's data carries: its stubs, and whether it draws only them (`splitStubs`). */
interface StubbedData extends Record<string, unknown> {
  stub?: StubPair;
  stubOnly?: boolean;
}

/** The handle every device has, for an edge that runs from a device to itself (`CableOverlayEdge` hangs on it too). */
const DEVICE_HANDLE = '__bundle__';

/**
 * A stubbed cable or band as React Flow should hold it: one edge per stub, each from its own device to itself
 * (the i72 plan's fix 4). React Flow's on-screen test for an edge is the box around its two devices
 * (`virtualise.ts`); a stub and its tag sit at their own device, so that device's box is the right test, where the
 * box around two devices in different rows was not. A cable that is not stubbed stays one edge.
 *
 * The first stub keeps the edge's id and draws the whole cable while it is lit (pointed at, or selected); the
 * other draws only its stub (`stubOnly`). With no stub on either end (far apart and both off screen) nothing is
 * drawn. `devices` are the chassis at the stub pair's two ends, in its order.
 */
export function splitStubs<E extends Edge<StubbedData>>(edge: E, devices: readonly [string, string]): E[] {
  const stub = edge.data?.stub;
  if (stub == null) return [edge];
  const out: E[] = [];
  for (const i of [0, 1] as const) {
    if (stub[i] == null) continue;
    const node = chassisNodeId(devices[i]);
    const own: StubPair = i === 0 ? [stub[0], null] : [null, stub[1]];
    const first = out.length === 0;
    out.push({
      ...edge,
      id: first ? edge.id : `${edge.id}~far`,
      source: node,
      sourceHandle: DEVICE_HANDLE,
      target: node,
      targetHandle: DEVICE_HANDLE,
      data: { ...edge.data, stub: own, stubOnly: !first },
    });
  }
  return out;
}
