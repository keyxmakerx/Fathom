// Which thing an element on the canvas belongs to, for the hover card and the quick card. There is no DOM here:
// an element is what `closest` finds for each selector, and its data attributes.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { cableShown, thingOf } from './PortPeek';

class FakeElement {
  private readonly found: Record<string, FakeElement>;
  readonly dataset: Record<string, string>;
  constructor(found: Record<string, FakeElement> = {}, dataset: Record<string, string> = {}) {
    this.found = found;
    this.dataset = dataset;
  }
  closest(selector: string): FakeElement | null {
    return this.found[selector] ?? null;
  }
}

const CANVAS = '.shell__drawing';
const canvas = new FakeElement();
const on = (found: Record<string, FakeElement>) => new FakeElement({ [CANVAS]: canvas, ...found }) as unknown as EventTarget;

beforeEach(() => vi.stubGlobal('Element', FakeElement));
afterEach(() => vi.unstubAllGlobals());

describe('the thing an element belongs to', () => {
  it('is the device for a device in a rack, by the id after "chassis:"', () => {
    const node = new FakeElement({}, { id: 'chassis:dev-1' });
    expect(thingOf(on({ '.react-flow__node-chassis': node }))).toEqual({ el: node, kind: 'device', id: 'dev-1' });
  });

  it('is the device for a box in the Diagram look, whose id is the device\'s own', () => {
    const box = new FakeElement({}, { id: 'dev-2' });
    expect(thingOf(on({ '.react-flow__node-diagramBox': box }))).toEqual({ el: box, kind: 'device', id: 'dev-2' });
  });

  it('is the device on a shelf before the shelf it sits on', () => {
    const device = new FakeElement({}, { deviceChassis: 'dev-3' });
    const shelf = new FakeElement({}, { id: 'shelf:s1' });
    expect(thingOf(on({ '[data-device-chassis]': device, '.react-flow__node-shelf': shelf }))).toEqual({ el: device, kind: 'device', id: 'dev-3' });
    expect(thingOf(on({ '.react-flow__node-shelf': shelf }))).toEqual({ el: shelf, kind: 'shelf', id: 's1' });
  });

  it('is the cable for any part of a cable', () => {
    const cable = new FakeElement({}, { cableId: 'c1' });
    expect(thingOf(on({ '[data-cable-id]': cable }))).toEqual({ el: cable, kind: 'cable', id: 'c1' });
  });

  it('is nothing off the canvas, and nothing on bare canvas', () => {
    const node = new FakeElement({}, { id: 'chassis:dev-1' });
    expect(thingOf(new FakeElement({ '.react-flow__node-chassis': node }) as unknown as EventTarget)).toBeNull();
    expect(thingOf(on({}))).toBeNull();
    expect(thingOf(null)).toBeNull();
  });
});

describe('the cable a card describes', () => {
  const line = { dataset: { cableId: 'on-top' } as DOMStringMap };
  const end = { dataset: { cableId: 'on-top', cableEnd: '' } as DOMStringMap };

  it('is the one picked where cables cross, which need not be the one the pointer is on', () => {
    expect(cableShown(line, 'on-top', { picked: 'picked', among: ['picked', 'on-top'] })).toBe('picked');
    expect(cableShown(line, 'on-top', { picked: 'on-top', among: ['on-top', 'picked'] })).toBe('on-top');
  });

  it('is the one the pointer is on where no cables cross', () => {
    expect(cableShown(line, 'on-top', null)).toBe('on-top');
  });

  it('is the one the pointer is on when it is not one of those crossing: a pick left from somewhere else', () => {
    expect(cableShown(line, 'on-top', { picked: 'picked', among: ['picked', 'another'] })).toBe('on-top');
  });

  it('is its own cable for a coloured end, whatever is picked', () => {
    expect(cableShown(end, 'on-top', { picked: 'picked', among: ['picked', 'on-top'] })).toBe('on-top');
  });
});
