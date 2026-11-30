// A cable's coloured end on a rack device, far out. There is no DOM here: an element is what `closest` and
// `querySelector` find, and its data attributes.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { cableEndIsDrawn, cableEndOf } from './cableEndSpot';
import { targetOf, targetWhenShown, thingOf, type Target } from './PortPeek';

class FakeElement {
  readonly dataset: Record<string, string>;
  private readonly found: Record<string, FakeElement>;
  private readonly holds: readonly string[];
  constructor(found: Record<string, FakeElement> = {}, dataset: Record<string, string> = {}, holds: readonly string[] = []) {
    this.found = found;
    this.dataset = dataset;
    this.holds = holds;
  }
  closest(selector: string): FakeElement | null {
    return this.found[selector] ?? null;
  }
  querySelector(selector: string): FakeElement | null {
    return this.holds.includes(selector) ? new FakeElement() : null;
  }
  /** `closest` finds the element itself, too. */
  itself(selector: string): this {
    this.found[selector] = this;
    return this;
  }
}

const pip = (portId: string) => `.drawing-cable__pip[data-pip-port="${portId}"]`;

/** A spot over the end of cable `c1` at port `p1`, on a device in a rack, on a canvas that draws these squares. */
function spotOn(drawn: readonly string[]) {
  const canvas = new FakeElement({}, {}, drawn);
  const device = new FakeElement({}, { id: 'chassis:dev-1' });
  const spot = new FakeElement({ '.shell__drawing': canvas, '.react-flow__node-chassis': device }, { cableEnd: 'c1', cableEndPort: 'p1' }).itself('[data-cable-end]');
  return { spot, device };
}

beforeEach(() => {
  vi.stubGlobal('Element', FakeElement);
  vi.stubGlobal('CSS', { escape: (s: string) => s });
});
afterEach(() => vi.unstubAllGlobals());

describe("a cable's coloured end on a device", () => {
  it('is the cable while its square is drawn at that port', () => {
    const { spot } = spotOn([pip('p1')]);
    expect(cableEndIsDrawn(spot as unknown as Element, 'p1')).toBe(true);
    expect(cableEndOf(spot as unknown as HTMLElement)).toEqual({ el: spot, id: 'c1' });
  });

  it('says nothing when no square is drawn there: the cable is hidden, in a band, or cut to a stub', () => {
    const { spot } = spotOn([pip('p2')]);
    expect(cableEndIsDrawn(spot as unknown as Element, 'p1')).toBe(false);
    expect(cableEndOf(spot as unknown as HTMLElement)).toBeNull();
    expect(cableEndOf(null)).toBeNull();
  });

  it('is the cable for pointing, and the device for a press', () => {
    const { spot, device } = spotOn([pip('p1')]);
    // The hover card asks `targetOf`; the quick card and the menus ask `thingOf`.
    expect(targetOf(spot as unknown as EventTarget)).toEqual({ el: spot, kind: 'cable', id: 'c1' });
    expect(thingOf(spot as unknown as EventTarget)).toEqual({ el: device, kind: 'device', id: 'dev-1' });
  });

  it('is the device for pointing too when its square is not drawn', () => {
    const { spot, device } = spotOn([]);
    expect(targetOf(spot as unknown as EventTarget)).toEqual({ el: device, kind: 'device', id: 'dev-1' });
  });

  it('gives its card to the device when the square has gone by the time the card comes', () => {
    // The pointer came off an open band onto the end; the band closed over the cable before the pause was up.
    const came = { el: spotOn([pip('p1')]).spot, kind: 'cable', id: 'c1' } as unknown as Target;
    expect(targetWhenShown(came)).toBe(came);
    const { spot, device } = spotOn([]);
    expect(targetWhenShown({ el: spot, kind: 'cable', id: 'c1' } as unknown as Target)).toEqual({ el: device, kind: 'device', id: 'dev-1' });
  });

  it('leaves every other target as it was when the card comes', () => {
    // A cable pointed at on its own line, and a device: neither is a coloured end.
    const line = { el: new FakeElement({}, { cableId: 'c1' }), kind: 'cable', id: 'c1' } as unknown as Target;
    const box = { el: new FakeElement({}, { id: 'chassis:dev-1' }), kind: 'device', id: 'dev-1' } as unknown as Target;
    expect(targetWhenShown(line)).toBe(line);
    expect(targetWhenShown(box)).toBe(box);
  });
});
