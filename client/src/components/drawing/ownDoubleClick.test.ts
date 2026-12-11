// A double-click on a thing never zooms. There is no DOM here: an element is its classes and what `closest` finds
// from it, and the drawing is the listeners it was given, run in the order a browser runs them.
import { afterEach, describe, expect, it, vi } from 'vitest';

import { keepDoubleClick, NO_PAN, OWN_DOUBLE_CLICK, thingToMark } from './ownDoubleClick';

interface FakeEl {
  classes: Set<string>;
  parent: FakeEl | null;
  classList: { add(name: string): void; remove(name: string): void };
  closest(selector: string): FakeEl | null;
}

/** `closest` for a list of classes (`.a, .b`), which is all the rule asks for. */
function el(classes: string[], parent: FakeEl | null = null): FakeEl {
  const self: FakeEl = {
    classes: new Set(classes),
    parent,
    classList: { add: (name) => void self.classes.add(name), remove: (name) => void self.classes.delete(name) },
    closest(selector) {
      const wanted = selector.split(',').map((s) => s.trim().replace(/^\./, ''));
      for (let at: FakeEl | null = self; at != null; at = at.parent) if (wanted.some((name) => at!.classes.has(name))) return at;
      return null;
    },
  };
  return self;
}

/** The drawing's element. `send` runs its listeners as a browser would: down, then `inner` (React Flow's own
 * listener, further in), then up. A touch's end is stopped there and never comes up. */
function drawing() {
  const listeners: { type: string; fn: (event: Event) => void; capture: boolean }[] = [];
  const isCapture = (options: unknown) => options === true || (typeof options === 'object' && options != null && (options as { capture?: boolean }).capture === true);
  return {
    listeners,
    addEventListener: ((type: string, fn: (event: Event) => void, options?: unknown) => void listeners.push({ type, fn, capture: isCapture(options) })) as HTMLElement['addEventListener'],
    removeEventListener: ((type: string, fn: (event: Event) => void, options?: unknown) => {
      const at = listeners.findIndex((l) => l.type === type && l.fn === fn && l.capture === isCapture(options));
      if (at >= 0) listeners.splice(at, 1);
    }) as HTMLElement['removeEventListener'],
    send(type: string, target: FakeEl, inner: () => void = () => {}) {
      const event = { type, target } as unknown as Event;
      for (const l of [...listeners]) if (l.type === type && l.capture) l.fn(event);
      inner();
      if (type !== 'touchend') for (const l of [...listeners]) if (l.type === type && !l.capture) l.fn(event);
    },
  };
}

/** What React Flow's filter asks of an event's target. */
const refused = (target: FakeEl) => target.closest(`.${NO_PAN}`) != null;

afterEach(() => vi.useRealTimers());

describe('a double-click on a thing', () => {
  it('is refused a zoom while it passes, and the thing is as it was after', () => {
    const box = el(['react-flow__node', 'react-flow__node-diagramBox']);
    const name = el(['drawing-diagram-box__name'], box);
    const d = drawing();
    keepDoubleClick(d);
    let during: boolean | null = null;
    d.send('dblclick', name, () => (during = refused(name)));
    expect(during).toBe(true);
    expect(refused(name)).toBe(false);
  });

  it('leaves a drag that starts on the thing to move the view', () => {
    const rack = el(['react-flow__node', 'react-flow__node-rack']);
    const d = drawing();
    keepDoubleClick(d);
    d.send('dblclick', rack);
    let during: boolean | null = null;
    d.send('mousedown', rack, () => (during = refused(rack)));
    expect(during).toBe(false);
  });

  it('leaves alone a thing that can be dragged, which refuses already', () => {
    const device = el(['react-flow__node', 'react-flow__node-chassis', NO_PAN]);
    const d = drawing();
    keepDoubleClick(d);
    d.send('dblclick', device);
    expect(device.classes.has(NO_PAN)).toBe(true);
  });

  it('zooms on ground: bare canvas, and a wall where nothing stands on it', () => {
    const pane = el(['react-flow__pane']);
    const wall = el(['react-flow__node', 'react-flow__node-surface']);
    const d = drawing();
    keepDoubleClick(d);
    for (const ground of [pane, wall]) {
      let during: boolean | null = null;
      d.send('dblclick', ground, () => (during = refused(ground)));
      expect(during).toBe(false);
    }
    expect(thingToMark(wall as unknown as EventTarget)).toBeNull();
  });

  it('names a rack, a device, a box, a label and a Diagram box', () => {
    for (const kind of ['rack', 'chassis', 'freeBox', 'label', 'diagramBox']) expect(OWN_DOUBLE_CLICK).toContain(`.react-flow__node-${kind}`);
  });
});

describe('a double tap on a thing', () => {
  it('is refused a zoom at the end of the touch, and the mark is off by the next gesture', () => {
    vi.useFakeTimers();
    const box = el(['react-flow__node', 'react-flow__node-diagramBox']);
    const d = drawing();
    keepDoubleClick(d);
    let during: boolean | null = null;
    d.send('touchend', box, () => (during = refused(box)));
    expect(during).toBe(true);
    // Nothing came back up to take the mark off: the next touch does, before React Flow reads it.
    expect(refused(box)).toBe(true);
    d.send('touchstart', box, () => (during = refused(box)));
    expect(during).toBe(false);
  });

  it('takes the mark off by itself when no gesture follows', () => {
    vi.useFakeTimers();
    const box = el(['react-flow__node', 'react-flow__node-diagramBox']);
    const d = drawing();
    keepDoubleClick(d);
    d.send('touchend', box);
    vi.runAllTimers();
    expect(refused(box)).toBe(false);
  });
});

describe('when the drawing goes', () => {
  it('takes its listeners and any mark with it', () => {
    vi.useFakeTimers();
    const box = el(['react-flow__node', 'react-flow__node-diagramBox']);
    const d = drawing();
    const undo = keepDoubleClick(d);
    d.send('touchend', box);
    undo();
    expect(d.listeners).toEqual([]);
    expect(refused(box)).toBe(false);
  });
});
