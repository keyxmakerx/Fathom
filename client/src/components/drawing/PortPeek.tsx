// The port peek: point at a port (or tab to it) and a small frosted card says where it goes, which VLAN it
// carries and which cable is in it. One listener for the whole canvas, so the ports themselves stay as
// they are: it watches for any element marked `data-port-id` (rack, shelf and wall plates) or
// `data-jot-port` (an opened device). The card never takes a click and stays away while a cable or a
// device is being dragged. What it says is `portPeek.ts`.
//
// Sign-off r59: the same card for a device, a rack, a shelf and a cable (`thingPeek.ts`), in place of the
// callout a click on a device's name used to draw. A click always opens the panel; a pause says what it is.
//
// The pause has to be the person's. After a press, a key or the wheel nothing shows until the pointer has moved:
// what comes to a pointer at rest (the camera glides, a card over the canvas goes away) was not pointed at. And
// what the pointer was on is put away until the pointer has left it: another part of the same thing is not
// pointing at it afresh.

import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import '../../styles/canvas-aids.css';

import type { Document } from '../../document/model';
import { openAbove } from '../shell/clickAnswer';
import { pointerAtRest } from '../shell/hints';
import { cableEndOf } from './cableEndSpot';
import type { ClosetView } from './contract';
import { portPeek } from './portPeek';
import { thingPeek, type PeekTarget } from './thingPeek';

const PORT_SELECTOR = '[data-port-id], [data-jot-port]';
const CANVAS_SELECTOR = '.shell__drawing';
/** Pointing at a port this long shows the card. */
export const PEEK_DELAY_MS = 300;
/** A tab to a port is deliberate, so the card comes sooner. */
const FOCUS_DELAY_MS = 120;
/** A rack or a shelf is large and pointed across on the way to something else, so it waits longer. */
const BIG_DELAY_MS = 600;
const GAP = 8;
const EDGE = 8;

interface PeekCard {
  title: string;
  rows: readonly { key: string; value: string; empty: boolean }[];
}

interface Shown {
  card: PeekCard;
  kind: 'port' | PeekTarget['kind'];
  /** Centre of the port, and its top and bottom edges, in window pixels. */
  x: number;
  top: number;
  bottom: number;
}

function portOf(target: EventTarget | null): HTMLElement | null {
  const el = target instanceof Element ? target.closest<HTMLElement>(PORT_SELECTOR) : null;
  return el != null && el.closest(CANVAS_SELECTOR) != null ? el : null;
}

const idOf = (el: HTMLElement): string | undefined => el.dataset.portId ?? el.dataset.jotPort;

/** The things besides ports, most specific first: a device inside a shelf before the shelf, and so on. */
const THINGS: readonly { kind: PeekTarget['kind']; selector: string; id: (el: HTMLElement) => string | undefined }[] = [
  { kind: 'device', selector: '[data-device-chassis]', id: (el) => el.dataset.deviceChassis },
  { kind: 'device', selector: '.react-flow__node-chassis', id: (el) => after(el.dataset.id, 'chassis:') },
  { kind: 'device', selector: '.react-flow__node-freeBox', id: (el) => after(el.dataset.id, 'free:') },
  // A box in the Diagram look, whose id is its device's (`DiagramDrawing.tsx`).
  { kind: 'device', selector: '.react-flow__node-diagramBox', id: (el) => el.dataset.id },
  { kind: 'cable', selector: '[data-cable-id]', id: (el) => el.dataset.cableId },
  { kind: 'shelf', selector: '.react-flow__node-shelf', id: (el) => after(el.dataset.id, 'shelf:') },
  { kind: 'rack', selector: '.react-flow__node-rack', id: (el) => after(el.dataset.id, 'rack:') },
];

function after(value: string | undefined, prefix: string): string | undefined {
  return value != null && value.startsWith(prefix) ? value.slice(prefix.length) : undefined;
}

export type Target = { el: HTMLElement; kind: 'port' } | { el: HTMLElement; kind: PeekTarget['kind']; id: string };

/** What the pointer is over, on the canvas: a port first, then the most specific thing. Far out, a cable's
 * coloured end on a device is the cable (`cableEndSpot.ts`). That is for pointing only: a press there is the
 * device's, which is why `thingOf` does not know it. */
export function targetOf(target: EventTarget | null): Target | null {
  const port = portOf(target);
  if (port != null) return { el: port, kind: 'port' };
  const end = target instanceof Element ? cableEndOf(target as HTMLElement) : null;
  if (end != null) return { el: end.el, kind: 'cable', id: end.id };
  return thingOf(target);
}

/** What a target stands for when its card comes. A coloured end stood for its cable when the pointer came to it;
 * if the end has gone since (its band closed over it), the device under it answers, as wherever no end is drawn. */
export function targetWhenShown(t: Target): Target | null {
  if (t.kind !== 'cable' || t.el.dataset.cableEnd == null) return t;
  return cableEndOf(t.el) != null ? t : thingOf(t.el);
}

/** Where cables cross under the pointer: the one picked, and the cables it was picked among. */
export interface Crossing {
  picked: string;
  among: readonly string[];
}

/** The cable a card describes when the pointer is on the cable `id`, drawn in `el`. Where that cable is one of
 * those crossing under the pointer it is the one picked, which is the one lit and need not be the one on top
 * (`cableMeant.ts`). A coloured end stands for its own cable only. */
export function cableShown(el: { dataset: DOMStringMap }, id: string, crossing: Crossing | null): string {
  return crossing != null && el.dataset.cableEnd == null && crossing.among.includes(id) ? crossing.picked : id;
}

/** The crossing under the pointer, as its line has it (`CableCrossingKeys`). Null where no cables cross there. */
function crossingNow(): Crossing | null {
  const line = document.querySelector<HTMLElement>('.drawing-cable-crossing[data-picked]');
  const picked = line?.dataset.picked;
  return line != null && picked != null && picked !== '' ? { picked, among: (line.dataset.among ?? '').split(' ') } : null;
}

function quickCardUpFor(cableId: string): boolean {
  return document.querySelector(`${CANVAS_SELECTOR} [data-cable-id="${CSS.escape(cableId)}"][data-quick]`) != null;
}

/** The most specific thing (not a port) at or around `target`, on the canvas. */
export function thingOf(target: EventTarget | null): Exclude<Target, { kind: 'port' }> | null {
  if (!(target instanceof Element) || target.closest(CANVAS_SELECTOR) == null) return null;
  for (const t of THINGS) {
    const el = target.closest<HTMLElement>(t.selector);
    const id = el != null ? t.id(el) : undefined;
    if (el != null && id != null) return { el, kind: t.kind, id };
  }
  return null;
}

/** One name for a target whichever of its elements the pointer is on: a cable is drawn as more than one. */
export function keyOf(t: { el: { dataset: DOMStringMap }; kind: Target['kind']; id?: string } | null): string | null {
  if (t == null) return null;
  return t.kind === 'port' ? `port:${t.el.dataset.portId ?? t.el.dataset.jotPort ?? ''}` : `${t.kind}:${t.id ?? ''}`;
}

/** What a press, a key or the wheel put away, and the element it is drawn in. */
export interface PutAway {
  key: string;
  el: Pick<Node, 'contains'>;
}

/** Whether the pointer is still on what was put away: on the thing itself, or on something drawn inside it (a
 * port of the device, a device on the shelf). Until it has left, the thing's card stays away. */
export function stillOn(away: PutAway | null, key: string | null, target: Node | null): boolean {
  return away != null && (key === away.key || (target != null && away.el.contains(target)));
}

/** A cable is being drawn or a device dragged: no card now. */
function busy(): boolean {
  return document.querySelector('.react-flow__connectionline, .react-flow__node.dragging, .jot__wire') != null;
}

function focusVisible(el: HTMLElement): boolean {
  try {
    return el.matches(':focus-visible');
  } catch {
    return true;
  }
}

export function PortPeek({ doc, view }: { doc: Document | null; view: ClosetView }) {
  const latest = useRef({ doc, view });
  latest.current = { doc, view };
  const [shown, setShown] = useState<Shown | null>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | null = null;
    let current: HTMLElement | null = null;
    let savedTitle: string | null = null;
    // Where the pointer was last seen and what it was on; where it was at the last press, key or turn of the
    // wheel; and what it was on then, which stays away until the pointer has left it.
    let at: { x: number; y: number } | null = null;
    let on: Target | null = null;
    let rest: { x: number; y: number } | null = null;
    let away: PutAway | null = null;

    const release = () => {
      if (current != null) {
        current.removeAttribute('data-peeking');
        if (savedTitle != null) current.setAttribute('title', savedTitle);
      }
      current = null;
      savedTitle = null;
    };
    const hide = () => {
      if (timer != null) clearTimeout(timer);
      timer = null;
      release();
      setShown(null);
    };
    const schedule = (t: Target, delay: number, at?: { x: number; y: number }) => {
      const el = t.el;
      if (el === current) return;
      hide();
      current = el;
      // The browser's own tooltip would say the same thing a second later; ours replaces it while pointed at.
      savedTitle = el.getAttribute('title');
      if (savedTitle != null) el.removeAttribute('title');
      el.setAttribute('data-peeking', '');
      timer = setTimeout(() => {
        timer = null;
        if (!el.isConnected || busy()) return;
        // The coloured end the pointer came to has gone while it waited there (its band closed): the device answers.
        const now = targetWhenShown(t);
        if (now !== t) {
          if (on != null && on.el === el) on = now;
          if (now != null) schedule(now, 0, at);
          else hide();
          return;
        }
        if (t.kind === 'port') {
          const id = idOf(el);
          const card = id != null ? portPeek(latest.current.doc, latest.current.view, id) : null;
          if (card == null) return;
          const r = el.getBoundingClientRect();
          setShown({ card, kind: 'port', x: r.left + r.width / 2, top: r.top, bottom: r.bottom });
          return;
        }
        // Read now, after the pause: by then the crossing has made its pick.
        const id = t.kind === 'cable' ? cableShown(el, t.id, crossingNow()) : t.id;
        // The picked cable's own card is up already (`QuickCard.tsx`): a peek would say the same again.
        if (id !== t.id && quickCardUpFor(id)) return;
        const card = thingPeek(latest.current.view, { kind: t.kind, id });
        if (card == null) return;
        // A rack is tall and a cable long: the card goes by the pointer, not the middle of the thing.
        const r = el.getBoundingClientRect();
        const x = at?.x ?? r.left + r.width / 2;
        const y = at?.y ?? r.top + r.height / 2;
        setShown({ card, kind: t.kind, x, top: y - 12, bottom: y + 12 });
      }, delay);
    };

    const point = (e: PointerEvent) => {
      const t = targetOf(e.target);
      if (t == null || e.buttons !== 0) return;
      // The quick card is already up for this thing (`QuickCard.tsx`): a peek would say the same again.
      if (t.el.hasAttribute('data-quick')) return;
      // The same for a cable's coloured end, whose card is up on the cable itself.
      if (t.kind === 'cable' && t.el.hasAttribute('data-cable-end') && quickCardUpFor(t.id)) return;
      schedule(t, t.kind === 'rack' || t.kind === 'shelf' ? BIG_DELAY_MS : PEEK_DELAY_MS, { x: e.clientX, y: e.clientY });
    };
    const onOver = (e: PointerEvent) => {
      if (e.pointerType === 'touch') return;
      at = { x: e.clientX, y: e.clientY };
      on = targetOf(e.target);
      // Off what was put away, it can be pointed at afresh. On another part of it, it cannot: every part of a
      // device the pointer crosses is a new element, and each once brought the card straight back.
      if (!stillOn(away, keyOf(on), e.target instanceof Node ? e.target : null)) away = null;
      if (pointerAtRest(rest, e.clientX, e.clientY)) return;
      rest = null;
      if (away == null || keyOf(on) !== away.key) point(e);
    };
    const onMove = (e: PointerEvent) => {
      if (e.pointerType === 'touch') return;
      at = { x: e.clientX, y: e.clientY };
      if (rest == null || pointerAtRest(rest, e.clientX, e.clientY)) return;
      // The pointer has stirred: what came under it while it rested is now pointed at. What it was already on
      // was put away by the press or the key, and stays away.
      rest = null;
      if (away == null || keyOf(targetOf(e.target)) !== away.key) point(e);
    };
    const onOut = (e: PointerEvent) => {
      if (current == null) return;
      const el = current;
      if (!(e.target instanceof Node) || !el.contains(e.target)) return;
      if (e.relatedTarget instanceof Node && el.contains(e.relatedTarget)) return;
      // Into a thing inside this one (a device in a shelf): `pointerover` there takes over.
      hide();
    };
    const onFocusIn = (e: FocusEvent) => {
      const el = portOf(e.target);
      if (el != null && focusVisible(el)) schedule({ el, kind: 'port' }, FOCUS_DELAY_MS);
    };
    const onFocusOut = (e: FocusEvent) => {
      const el = portOf(e.target);
      if (el != null && el === current) hide();
    };
    const settle = () => {
      rest = at;
      const key = keyOf(on);
      away = on != null && key != null ? { key, el: on.el } : null;
    };
    const onAnyAction = (e?: Event) => {
      if (e instanceof MouseEvent) at = { x: e.clientX, y: e.clientY };
      settle();
      if (current != null || timer != null) hide();
    };
    const onKey = (e: KeyboardEvent) => {
      settle();
      if (e.key !== 'Escape') return;
      // A card in view is the top thing: Escape puts it away and nothing else (sign-off r60). Under Search, a
      // sheet or a menu it still goes, but the Escape is theirs.
      if (document.querySelector('.port-peek') != null && !openAbove()) {
        e.preventDefault();
        e.stopPropagation();
      }
      onAnyAction();
    };

    document.addEventListener('pointerover', onOver);
    document.addEventListener('pointermove', onMove, { passive: true });
    document.addEventListener('pointerout', onOut);
    document.addEventListener('focusin', onFocusIn);
    document.addEventListener('focusout', onFocusOut);
    document.addEventListener('pointerdown', onAnyAction, true);
    document.addEventListener('wheel', onAnyAction, { capture: true, passive: true });
    document.addEventListener('keydown', onKey, true);
    return () => {
      document.removeEventListener('pointerover', onOver);
      document.removeEventListener('pointermove', onMove);
      document.removeEventListener('pointerout', onOut);
      document.removeEventListener('focusin', onFocusIn);
      document.removeEventListener('focusout', onFocusOut);
      document.removeEventListener('pointerdown', onAnyAction, true);
      document.removeEventListener('wheel', onAnyAction, true);
      document.removeEventListener('keydown', onKey, true);
      if (timer != null) clearTimeout(timer);
      release();
    };
  }, []);

  // Below the port, centred on it; kept inside the window, and above the port when there is no room below.
  useLayoutEffect(() => {
    if (shown == null) {
      setPos(null);
      return;
    }
    const card = cardRef.current;
    const w = card?.offsetWidth ?? 0;
    const h = card?.offsetHeight ?? 0;
    const left = Math.max(EDGE, Math.min(shown.x - w / 2, window.innerWidth - w - EDGE));
    const below = shown.bottom + GAP;
    const top = below + h > window.innerHeight - EDGE ? Math.max(EDGE, shown.top - GAP - h) : below;
    setPos({ left, top });
  }, [shown]);

  if (shown == null) return null;
  return createPortal(
    <div
      ref={cardRef}
      data-fathom-layer=""
      className={shown.kind === 'port' ? 'port-peek' : 'port-peek port-peek--thing'}
      role="tooltip"
      data-testid={shown.kind === 'port' ? 'port-peek' : 'thing-peek'}
      data-print-omit=""
      style={{ left: pos?.left ?? 0, top: pos?.top ?? 0, visibility: pos == null ? 'hidden' : 'visible' }}
    >
      <div className="port-peek__title">{shown.card.title}</div>
      <dl className="port-peek__rows">
        {shown.card.rows.map((row) => (
          <div key={row.key} className="port-peek__row">
            <dt>{row.key}</dt>
            <dd className={row.empty ? 'port-peek__value port-peek__value--empty' : 'port-peek__value'}>{row.value}</dd>
          </div>
        ))}
      </dl>
    </div>,
    document.body,
  );
}
