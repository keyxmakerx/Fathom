// On a wall, a desk or a ceiling the cables are drawn over the things fixed there: the wall is one node that sits
// under every cable (`buildDrawingNodes.ts`). A cable's unseen hit stroke is wide, and it ends on its own port, so
// it took the pointer wherever it ran over a port or a device. There the cable gives way: the hover, the press, the
// double-click, the menu and the drag belong to the port or the device, as they do in a rack, where a device is
// drawn over the cables. Anywhere else along its run the cable is pointed at and pressed as before.
//
// This file is the rule. `CablesYield.tsx` applies it while the pointer moves; `passToWallThing` is for a press
// that had no pointer movement before it (a touch, a click straight after the camera moved).

/** Set on the drawing while the cables give way (`drawing.css` takes the pointer off them). */
export const YIELD_ATTR = 'data-cables-yield';

/** What gives way: a cable's and a band's unseen hit stroke, and what they draw. Not a cable's tags, badges or
 * tie grips, which are controls of their own. */
export const YIELDS = '.drawing-cable__hit, .drawing-cable__drawn, .drawing-stub__run, .drawing-bundle';

const WALL = '.react-flow__node-surface';
/** What a cable gives way to: a port, a device or other fixture, and a board's name. */
export const WALL_THINGS = ['[data-port-id]', '.drawing-surface__fixture', '.drawing-surface__board-header'].map((thing) => `${WALL} ${thing}`).join(', ');

type Found = Pick<Element, 'closest'>;

/** Whether an element is part of a cable that gives way. */
export function yields(el: Found): boolean {
  return el.closest(YIELDS) != null;
}

/** The port, device or board name on a wall that an element is part of, if any. */
export function wallThingOf(el: Found): Element | null {
  return el.closest(WALL_THINGS);
}

/** The element on a wall that a cable is drawn over at a point, or null. `stack` is everything at the point,
 * top first (`document.elementsFromPoint`): a cable on top, and the first thing under the cables part of a port, a
 * device or a board's name. An undrawn port is not in the stack, so far out the device answers for it. */
export function thingUnder<T extends Found>(stack: readonly T[]): T | null {
  const top = stack[0];
  if (top == null || !yields(top)) return null;
  const under = stack.find((el) => !yields(el));
  return under != null && wallThingOf(under) != null ? under : null;
}

/** A press, a double-click or a right-click that landed on a cable drawn over a wall thing is sent on to that
 * thing, as the same event at the same place. True when it was, and the cable should not answer it. */
export function passToWallThing(event: MouseEvent): boolean {
  if (!(event.target instanceof Element) || !yields(event.target)) return false;
  const under = thingUnder(document.elementsFromPoint(event.clientX, event.clientY));
  if (under == null) return false;
  const init: MouseEventInit = {
    bubbles: true,
    cancelable: true,
    composed: true,
    view: window,
    detail: event.detail,
    clientX: event.clientX,
    clientY: event.clientY,
    screenX: event.screenX,
    screenY: event.screenY,
    button: event.button,
    buttons: event.buttons,
    ctrlKey: event.ctrlKey,
    shiftKey: event.shiftKey,
    altKey: event.altKey,
    metaKey: event.metaKey,
  };
  const sent = new MouseEvent(event.type, init);
  under.dispatchEvent(sent);
  // What the thing did with it holds for the press itself: a menu of ours opened, so not the browser's.
  if (sent.defaultPrevented) event.preventDefault();
  return true;
}
