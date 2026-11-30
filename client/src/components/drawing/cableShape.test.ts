import { describe, expect, it } from 'vitest';

import { cableShape } from './cableShape';
import type { PortPoint } from './cableEnds';

// r164: in Physics a cable hangs by gravity from its port, whichever faceplate row the port is in, and
// nothing else bends it: no hook up and over, no lane apart from another cable.
const port = (x: number, y: number, row?: number): PortPoint => ({ x, y, w: 8, h: 8, ...(row != null ? { row } : {}) });
const physics = (ends: [PortPoint, PortPoint], kind: 'copper' | 'power' = 'copper', id = 'c1') =>
  cableShape({ style: 'physics', id, kind, ends, source: { x: 0, y: 0 }, target: { x: 0, y: 0 } });

describe('cableShape, Physics', () => {
  it('a top-row rack port whose far end is below never rises above the port', () => {
    const top = port(100, 100, 0);
    const shape = physics([top, port(300, 400)]);
    const highest = Math.min(...shape.points.map((p) => p.y));
    expect(highest).toBeGreaterThanOrEqual(top.y + top.h - 0.01);
  });

  it('it leaves from the middle of that port and falls away from it, with no hook', () => {
    const top = port(100, 100, 0);
    const shape = physics([top, port(300, 400)]);
    const start = shape.points[0]!;
    expect(start.x).toBeCloseTo(104);
    // Every step along the first stretch goes down or stays level: the cable never comes back up.
    for (let i = 1; i < 8; i++) expect(shape.points[i]!.y).toBeGreaterThanOrEqual(shape.points[i - 1]!.y - 0.01);
  });

  it('a bottom-row port whose far end is above leaves from its top edge, not round under its row', () => {
    const shape = physics([port(100, 300, 1), port(200, 100, 1)]);
    expect(shape.points[0]!.y).toBeCloseTo(300);
    expect(Math.max(...shape.points.map((p) => p.y))).toBeLessThan(300 + 8); // a real cable's sag, never a loop round under its own row
  });

  it('keeps no lane: power and data, and any two ids, between the same ports draw the same line', () => {
    const ends: [PortPoint, PortPoint] = [port(100, 100, 0), port(400, 200, 1)];
    const data = physics(ends, 'copper', 'a');
    expect(physics(ends, 'power', 'b').d).toBe(data.d);
    expect(physics(ends, 'copper', 'zz').d).toBe(data.d);
  });

  it('the port labels still sit by the port row', () => {
    const shape = physics([port(100, 100, 0), port(300, 400)]);
    expect(shape.leads?.a.dir).toBe(-1);
  });
});
