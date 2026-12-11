// A dragged rack device keeps to the pointer as it was picked up. The numbers are the ones measured on the sample
// as it opens, at 61%: a rack unit is 16 of the drawing's pixels, so half a unit is 4.9 pixels on screen.
import { describe, expect, it } from 'vitest';

import { dragLost, MOST_LOST_PX, pointerAt } from './dragLost';
import { snapDropToU, uToOffsetPx, U_PX } from './geometry';

const ZOOM = 0.60792;
const RACK_U = 12;
const HOME_U = 10;
const home = uToOffsetPx(RACK_U, HOME_U, 1);

/** Where a device lands when the pointer is brought back to where it pressed, having begun `first` pixels away. */
const backAtThePress = (first: number, addBack: boolean) => {
  const lost = dragLost({ x: 446, y: 240 }, { x: 446, y: 240 + first }, ZOOM);
  // React Flow has the device this far behind the pointer for the whole drag.
  const trailing = home - first / ZOOM;
  return snapDropToU(RACK_U, trailing + (addBack ? lost.y : 0), 1);
};

describe('what a drag loses before it begins', () => {
  it('is how far the pointer had gone from the press, in the drawing\'s pixels', () => {
    expect(dragLost({ x: 100, y: 100 }, { x: 103, y: 107 }, 0.5)).toEqual({ x: 6, y: 14 });
    expect(dragLost({ x: 100, y: 100 }, { x: 100, y: 100 }, 2)).toEqual({ x: 0, y: 0 });
  });

  it('is nothing where the press or the start is not known, or the two are not one gesture', () => {
    expect(dragLost(null, { x: 1, y: 1 }, 1)).toEqual({ x: 0, y: 0 });
    expect(dragLost({ x: 1, y: 1 }, null, 1)).toEqual({ x: 0, y: 0 });
    expect(dragLost({ x: 0, y: 0 }, { x: 0, y: 5 }, 0)).toEqual({ x: 0, y: 0 });
    expect(dragLost({ x: 0, y: 0 }, { x: 0, y: MOST_LOST_PX + 1 }, 1)).toEqual({ x: 0, y: 0 });
  });

  it('reads a mouse event and a touch alike', () => {
    expect(pointerAt({ clientX: 4, clientY: 9 })).toEqual({ x: 4, y: 9 });
    expect(pointerAt({ touches: [{ clientX: 7, clientY: 2 }] })).toEqual({ x: 7, y: 2 });
    expect(pointerAt({ touches: [] })).toBeNull();
    expect(pointerAt(null)).toBeNull();
  });
});

describe('a rack device brought back to where the pointer pressed', () => {
  it('landed a unit off once the drag began five pixels or more away, far out', () => {
    expect(backAtThePress(3, false)).toBe(HOME_U);
    expect(backAtThePress(5, false)).toBe(HOME_U + 1);
    expect(backAtThePress(7, false)).toBe(HOME_U + 1);
    expect(backAtThePress(-5, false)).toBe(HOME_U - 1);
  });

  it('lands where it started with the lost step added back', () => {
    for (const first of [1, 3, 5, 7, 12, -5, -7]) expect(backAtThePress(first, true)).toBe(HOME_U);
  });

  it('is measured in rack units of 16 pixels', () => {
    expect(U_PX).toBe(16);
  });
});
