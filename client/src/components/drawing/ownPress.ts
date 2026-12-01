// A thing that answers its own press stops the click there, so that the canvas under it does not answer too.
// The quick card listens for clicks on the document and never hears a stopped one. A thing that should still
// get its card stops its click with `ownPress`, which passes the click on to the card by name.

/** What a press is for, when the element it landed on does not say: where cables cross, the one the pointer picked. */
export interface PressedThing {
  kind: 'cable';
  id: string;
}

/** What is sent on: the click itself, and the thing it is for when that is named. */
export interface OwnPress {
  click: MouseEvent;
  thing?: PressedThing;
}

/** Sent on the window, with an `OwnPress` as its detail. */
export const OWN_PRESS_EVENT = 'fathom:own-press';

/** Stops a click at the thing it landed on, and tells the quick card about it. */
export function ownPress(event: { stopPropagation(): void; nativeEvent: MouseEvent }, thing?: PressedThing): void {
  event.stopPropagation();
  const detail: OwnPress = thing != null ? { click: event.nativeEvent, thing } : { click: event.nativeEvent };
  window.dispatchEvent(new CustomEvent<OwnPress>(OWN_PRESS_EVENT, { detail }));
}
