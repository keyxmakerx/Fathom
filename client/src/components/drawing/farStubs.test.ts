import { describe, expect, it } from 'vitest';

import { FAR_RACKS, farApart, stubEnds } from './farStubs';

const PITCH = 396;
const rack = (row: number, slot: number) => ({ x: slot * PITCH, y: row * 1000 });
const far = (a: { x: number; y: number } | undefined, b: { x: number; y: number } | undefined) => farApart(a, b, PITCH);

describe('far away (ADR-0061 line 83)', () => {
  it('a cable within one rack, or to a rack up to three along, is not far away', () => {
    expect(FAR_RACKS).toBe(3);
    expect(far(rack(0, 0), rack(0, 0))).toBe(false);
    expect(far(rack(0, 0), rack(0, 1))).toBe(false);
    expect(far(rack(0, 0), rack(0, 3))).toBe(false);
    expect(far(rack(0, 3), rack(0, 0))).toBe(false);
  });
  it('four racks along, or another row (a row, room or site band), is far away', () => {
    expect(far(rack(0, 0), rack(0, 4))).toBe(true);
    expect(far(rack(0, 5), rack(0, 1))).toBe(true);
    expect(far(rack(0, 0), rack(1, 0))).toBe(true);
  });
  it('a rack dragged a little off its row is still in it', () => {
    expect(far(rack(0, 0), { x: PITCH * 2 + 40, y: 120 })).toBe(false);
  });
  it('an end not in a rack is never far away', () => {
    expect(far(rack(0, 0), undefined)).toBe(false);
    expect(far(undefined, undefined)).toBe(false);
  });
  it('a far-away cable stubs even with both ends on screen; a near one only when an end is off screen', () => {
    expect(stubEnds(true, [false, false])).toEqual([true, true]);
    expect(stubEnds(false, [false, false])).toBeNull();
    expect(stubEnds(false, [true, false])).not.toBeNull();
  });
});

describe('tags only where they are seen (i72 fix 3)', () => {
  it('an end off screen draws no stub and no tag', () => {
    expect(stubEnds(true, [true, false])).toEqual([false, true]);
    expect(stubEnds(true, [false, true])).toEqual([true, false]);
    expect(stubEnds(false, [true, false])).toEqual([false, true]);
  });
  it('a far-away cable with both ends off screen draws nothing', () => {
    expect(stubEnds(true, [true, true])).toEqual([false, false]);
  });
  it('a near cable with both ends off screen draws whole: it may cross the screen', () => {
    expect(stubEnds(false, [true, true])).toBeNull();
  });
  it('a cable within one rack never stubs: the screen edge cuts it', () => {
    expect(stubEnds(false, [true, false], true)).toBeNull();
    expect(stubEnds(false, [true, true], true)).toBeNull();
  });
});
