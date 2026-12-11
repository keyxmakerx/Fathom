// Where a cable gives way to what is under it on a wall. There is no DOM here: an element is what `closest`
// finds for the two selectors the rule asks about.
import { describe, expect, it } from 'vitest';

import { thingUnder, WALL_THINGS, wallThingOf, YIELDS, yields } from './cableYield';

interface Fake {
  name: string;
  closest(selector: string): Element | null;
}

const el = (name: string, is: { cable?: boolean; wallThing?: boolean } = {}): Fake => {
  const self: Fake = {
    name,
    closest: (selector) => ((selector === YIELDS && is.cable === true) || (selector === WALL_THINGS && is.wallThing === true) ? (self as unknown as Element) : null),
  };
  return self;
};

const hit = el('a cable hit stroke', { cable: true });
const drawn = el('a cable as drawn', { cable: true });
const port = el('a port on a wall', { wallThing: true });
const device = el('a device on a wall', { wallThing: true });
const wall = el('the bare wall');
const pane = el('the empty canvas');
const tag = el("a cable's tag");

describe('what a cable gives way to', () => {
  it('names what gives way and what it gives way to', () => {
    expect(yields(hit)).toBe(true);
    expect(yields(tag)).toBe(false);
    expect(wallThingOf(port)).toBe(port);
    expect(wallThingOf(wall)).toBeNull();
    // A port, a device and a board's name, each only on a wall.
    expect(WALL_THINGS.split(', ').every((s) => s.startsWith('.react-flow__node-surface '))).toBe(true);
  });

  it('is the port a cable ends on, and the device a cable crosses', () => {
    expect(thingUnder([hit, drawn, port, device, wall, pane])).toBe(port);
    expect(thingUnder([hit, device, wall, pane])).toBe(device);
  });

  it('is found under however many cables cross there', () => {
    expect(thingUnder([hit, drawn, hit, drawn, hit, port, wall])).toBe(port);
  });

  it('is nothing on the bare wall or the empty canvas, where the cable is pressed as before', () => {
    expect(thingUnder([hit, drawn, wall, pane])).toBeNull();
    expect(thingUnder([hit, pane])).toBeNull();
  });

  it('is nothing when no cable is on top: the thing already has the pointer', () => {
    expect(thingUnder([port, device, wall])).toBeNull();
    expect(thingUnder([])).toBeNull();
  });

  it("is nothing under a cable's tag, which is a control of its own", () => {
    expect(thingUnder([tag, hit, port, wall])).toBeNull();
    // And a tag lying between the cable and the port is what is under the cable there.
    expect(thingUnder([hit, tag, port, wall])).toBeNull();
  });
});
