import type { Edge } from '@xyflow/react';
import { describe, expect, it } from 'vitest';

import { chassisNodeId } from './nodeId';
import { splitStubs } from './stubEdges';
import type { StubEnd, StubPair } from './stubs';

const tag = (text: string): StubEnd => ({ text, panTo: text });
const edge = (stub?: StubPair): Edge<{ stub?: StubPair; stubOnly?: boolean }> => ({
  id: 'c1',
  source: chassisNodeId('a'),
  sourceHandle: 'p1',
  target: chassisNodeId('b'),
  targetHandle: 'p2',
  data: { stub },
});

describe('a stubbed cable is an edge per stub, each at its own device (i72 fix 4)', () => {
  it('a cable drawn whole stays one edge between its two devices', () => {
    const e = edge();
    expect(splitStubs(e, ['a', 'b'])).toEqual([e]);
  });
  it('stubs at both ends are two edges, each from its device to itself; the first draws the whole cable when lit', () => {
    const [one, two, ...rest] = splitStubs(edge([tag('→ b'), tag('→ a')]), ['a', 'b']);
    expect(rest).toEqual([]);
    expect(one).toMatchObject({ id: 'c1', source: chassisNodeId('a'), target: chassisNodeId('a'), data: { stub: [tag('→ b'), null], stubOnly: false } });
    expect(two).toMatchObject({ id: 'c1~far', source: chassisNodeId('b'), target: chassisNodeId('b'), data: { stub: [null, tag('→ a')], stubOnly: true } });
  });
  it('a stub at one end only is one edge at that device, keeping the cable id', () => {
    const out = splitStubs(edge([null, tag('→ a')]), ['a', 'b']);
    expect(out).toHaveLength(1);
    expect(out[0]).toMatchObject({ id: 'c1', source: chassisNodeId('b'), target: chassisNodeId('b'), data: { stubOnly: false } });
  });
  it('no stub at either end (far apart, both off screen) is no edge', () => {
    expect(splitStubs(edge([null, null]), ['a', 'b'])).toEqual([]);
  });
});
