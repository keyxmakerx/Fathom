import { describe, expect, it } from 'vitest';

import { dueForMeasure, meetsScreen, nextBatch } from './bandRemeasure';

const screen = { x0: 0, y0: 0, x1: 1000, y1: 800 };
const boxes: Record<string, { x: number; y: number; width: number; height: number }> = {
  'surface:on': { x: 100, y: 100, width: 300, height: 200 },
  'surface:edge': { x: 1200, y: 100, width: 100, height: 100 },
  'shelf:far': { x: 5000, y: 5000, width: 100, height: 100 },
};
const boxOf = (id: string) => boxes[id] ?? null;

describe('walls and shelves measure their ports again at a new band', () => {
  it('counts a node just past the edge as on screen, and a far one not', () => {
    expect(meetsScreen(boxes['surface:on']!, screen)).toBe(true);
    expect(meetsScreen(boxes['surface:edge']!, screen)).toBe(true);
    expect(meetsScreen(boxes['shelf:far']!, screen)).toBe(false);
  });

  it('measures those on screen once a band, and a far one when it comes into view', () => {
    const at = new Map<string, number>();
    const ids = Object.keys(boxes);
    expect(dueForMeasure(ids, 100, screen, boxOf, at)).toEqual(['surface:on', 'surface:edge']);
    expect(dueForMeasure(ids, 100, screen, boxOf, at)).toEqual([]);
    expect(dueForMeasure(ids, 125, screen, boxOf, at)).toEqual(['surface:on', 'surface:edge']);
    const moved = { x0: 4800, y0: 4800, x1: 5800, y1: 5600 };
    expect(dueForMeasure(ids, 125, moved, boxOf, at)).toEqual(['shelf:far']);
    expect(dueForMeasure(['surface:gone'], 125, screen, boxOf, at)).toEqual([]);
  });

  it('measures the off-screen rest in batches, once a band', () => {
    const at = new Map<string, number>([['a', 100]]);
    const ids = ['a', 'b', 'c', 'd'];
    expect(nextBatch(ids, 100, at, 2)).toEqual(['b', 'c']);
    expect(nextBatch(ids, 100, at, 2)).toEqual(['d']);
    expect(nextBatch(ids, 100, at, 2)).toEqual([]);
    expect(nextBatch(ids, 125, at, 9)).toEqual(['a', 'b', 'c', 'd']);
  });
});
