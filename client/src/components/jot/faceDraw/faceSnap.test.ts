import { describe, expect, it } from 'vitest';

import { snapRect, type SnapOptions, type SnapRect } from './faceSnap';

const opts: SnapOptions = { grid: 1, within: 2, bounds: { w: 482.6, h: 44.45 } };

describe('placing a thing on a face', () => {
  it('falls to the fine grid when no guide is near', () => {
    const s = snapRect({ x: 100.4, y: 10.6, w: 12, h: 10 }, [], opts);
    expect(s).toMatchObject({ x: 100, y: 11, guides: [], gaps: [] });
  });

  it('lines up a centre with a centre, and the guide meets both things', () => {
    const con: SnapRect = { id: 'con', x: 300, y: 5, w: 12, h: 10 };
    const s = snapRect({ x: 300.9, y: 25, w: 12, h: 10 }, [con], { ...opts, bounds: { w: 482.6, h: 88.9 } });
    expect(s.x).toBe(300);
    const v = s.guides.find((g) => g.axis === 'v')!;
    expect(v).toMatchObject({ at: 306, why: 'centre', with: 'con', from: 5, to: 35 });
  });

  it('lines up an edge with an edge', () => {
    const a: SnapRect = { id: 'a', x: 50, y: 5, w: 20, h: 10 };
    const s = snapRect({ x: 50, y: 21.5, w: 12, h: 10 }, [a], { ...opts, within: 2, bounds: { w: 482.6, h: 88.9 } });
    expect(s.x).toBe(50);
    expect(s.guides.find((g) => g.axis === 'v')).toMatchObject({ why: 'edge', at: 50 });
  });

  it('repeats the gap two neighbours keep, and marks both gaps', () => {
    const igc6: SnapRect = { id: 'igc6', x: 100, y: 10, w: 12, h: 10 };
    const igc7: SnapRect = { id: 'igc7', x: 116, y: 10, w: 12, h: 10 };
    // Gap 4; the next one sits at 128 + 4 = 132.
    const s = snapRect({ x: 133.2, y: 10.4, w: 12, h: 10 }, [igc6, igc7], { ...opts, within: 1.5, bounds: { w: 482.6, h: 88.9 } });
    expect(s.x).toBe(132);
    expect(s.gaps).toEqual([
      {
        axis: 'x',
        spans: [
          { start: 112, end: 116, cross: 15 },
          { start: 128, end: 132, cross: 15 },
        ],
      },
    ]);
  });

  it('places freely with Ctrl, only kept on the face', () => {
    const a: SnapRect = { id: 'a', x: 50, y: 5, w: 12, h: 10 };
    expect(snapRect({ x: 50.7, y: 5.3, w: 12, h: 10 }, [a], { ...opts, free: true })).toEqual({ x: 50.7, y: 5.3, guides: [], gaps: [] });
    expect(snapRect({ x: 600, y: -4, w: 12, h: 10 }, [], { ...opts, free: true })).toMatchObject({ x: 470.6, y: 0 });
  });

  it('draws no guide the face edge pushed the thing off', () => {
    const a: SnapRect = { id: 'a', x: 476, y: 5, w: 12, h: 10 };
    const s = snapRect({ x: 475, y: 30, w: 12, h: 10 }, [a], { ...opts, bounds: { w: 482.6, h: 88.9 } });
    expect(s.x).toBeCloseTo(470.6);
    expect(s.guides.filter((g) => g.axis === 'v')).toEqual([]);
  });
});
