import { describe, expect, it } from 'vitest';

import { cablePath } from './jotLayout';
import { springPoint } from './useLead';

describe('a lead springing back', () => {
  const a = { x: 10, y: 20 };
  const to = { x: 110, y: 220 };
  it('starts where it was let go and ends on the port it came from', () => {
    expect(springPoint(a, to, 0)).toEqual(to);
    expect(springPoint(a, to, 1)).toEqual(a);
    expect(springPoint(a, to, 3)).toEqual(a);
  });
  it('is more than half way home at half time (it eases out)', () => {
    const mid = springPoint(a, to, 0.5);
    expect(mid.x).toBeLessThan(60);
    expect(mid.y).toBeLessThan(120);
  });
});

describe('a cable on a plate', () => {
  it('starts and ends on the two port centres it names', () => {
    for (const [p, q] of [
      [{ x: 0, y: 0 }, { x: 300, y: 40 }],
      [{ x: 5, y: 5 }, { x: 10, y: 400 }],
      [{ x: 50, y: 50 }, { x: 50, y: 50 }],
    ] as const) {
      const d = cablePath(p, q);
      expect(d.startsWith(`M${p.x} ${p.y} `)).toBe(true);
      expect(d.endsWith(` ${q.x} ${q.y}`)).toBe(true);
    }
  });
});
