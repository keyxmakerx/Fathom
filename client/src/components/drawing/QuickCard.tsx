// The quick card (Key Maker, 31 October): click a device, rack, shelf, cable or port on the canvas and a small
// card comes out beside it, joined by a dotted line, with what it is, its name and its management address ready
// to copy. The card is the short answer and the panel the long one, and a click gives one of them (r116,
// ADR-0091 decision 3): the card while the Details panel is folded, the panel alone while it is open.
//
// It brings back the callout r59 took out, without the rule that hid it: any click on the thing shows it,
// not only a click on a racked device's name. Like the hover peek it is one listener for the whole canvas,
// so the things themselves stay as they are; a port has its own card. It follows the thing as the camera moves, and goes on Escape,
// a click on empty canvas, a double-click (which opens the device) or a drag. What it says is `quickCard.ts`.

import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import '../../styles/canvas-aids.css';

import { copyText } from '../firmware/parts';
import type { Document } from '../../document/model';
import { clickAnswer, nextEscape, openAbove, useDetailsOpen } from '../shell/clickAnswer';
import { useGhostRef } from '../shell/ghost';
import { SHOW_DETAILS_EVENT } from '../shell/useRightTab';
import type { ClosetView } from './contract';
import { OWN_PRESS_EVENT, type OwnPress, type PressedThing } from './ownPress';
import { thingOf } from './PortPeek';
import { StatusLine } from '../found/StatusLine';
import { OPENS_HINT, quickCard, quickPortCard, type QuickCardFacts } from './quickCard';
import { cardAnchor, placeCard, type Placed, type Row } from './quickCardPlace';
import type { PeekTarget } from './thingPeek';

/** What a card can speak for: the peek's things, and a port. */
type CardTarget = PeekTarget | { kind: 'port'; id: string };

const CANVAS_SELECTOR = '.shell__drawing';
/** The Diagram look's drawing (`DiagramDrawing.tsx`). */
const DIAGRAM_SELECTOR = '[data-look="diagram"]';
/** A press that moves further than this is a drag or a pan, not a click. */
const CLICK_SLOP_PX = 4;

interface Pinned {
  target: CardTarget;
  el: HTMLElement;
  /** Where on the thing the click landed, as fractions of its box: a rack is tall and a cable long. */
  fx: number;
  fy: number;
}

/** The element for a target, found again when the canvas has redrawn the one that was clicked. */
function refind(target: CardTarget): HTMLElement | null {
  const id = CSS.escape(target.id);
  const selectors =
    target.kind === 'device'
      ? [`[data-device-chassis="${id}"]`, `.react-flow__node[data-id="chassis:${id}"]`, `.react-flow__node[data-id="free:${id}"]`, `.react-flow__node-diagramBox[data-id="${id}"]`]
      : target.kind === 'cable'
        ? [`[data-cable-id="${id}"]`]
        : target.kind === 'port'
          ? [`[data-port-id="${id}"]`]
          : [`.react-flow__node[data-id="${target.kind}:${id}"]`];
  for (const s of selectors) {
    const el = document.querySelector<HTMLElement>(`${CANVAS_SELECTOR} ${s}`);
    if (el != null) return el;
  }
  return null;
}

/** The shelf a thing sits on, as the row its card hangs off the end of (`quickCardPlace.ts`). At the faceplate
 * stop the selected thing is opened beside the shelf, and the row reaches as far as that box. */
function shelfRowOf(el: HTMLElement): Row | null {
  const shelf = el.closest<HTMLElement>('.react-flow__node-shelf');
  if (shelf == null || shelf === el) return null;
  const s = shelf.getBoundingClientRect();
  const opened = shelf.querySelector('.drawing-shelf__inset')?.getBoundingClientRect();
  return { left: s.left, right: Math.max(s.right, opened?.right ?? s.right) };
}

/** The row a card hangs off the end of: its shelf for a thing on one; for a port, the device it is on. */
function rowOf(kind: CardTarget['kind'], el: HTMLElement): Row | null {
  if (kind === 'device') return shelfRowOf(el);
  if (kind !== 'port') return null;
  const shelf = shelfRowOf(el);
  if (shelf != null) return shelf;
  const device = el.closest<HTMLElement>('.react-flow__node-chassis, .drawing-surface__fixture')?.getBoundingClientRect();
  return device != null ? { left: device.left, right: device.right } : null;
}

export function QuickCard({ view, doc = null }: { view: ClosetView; doc?: Document | null }) {
  const latest = useRef(view);
  latest.current = view;
  const [pinned, setPinned] = useState<Pinned | null>(null);
  const pinnedRef = useRef(pinned);
  pinnedRef.current = pinned;
  // The panel answers while it is open: no card then, and one already out is put away.
  const detailsOpen = useDetailsOpen();
  const detailsOpenRef = useRef(detailsOpen);
  detailsOpenRef.current = detailsOpen;
  useEffect(() => {
    if (detailsOpen) setPinned(null);
  }, [detailsOpen]);
  const cardRef = useRef<HTMLDivElement>(null);
  // Put away, the card leaves a still copy that fades out (`ghost.ts`).
  const cardGhostRef = useGhostRef(cardRef);
  const [placed, setPlaced] = useState<Placed | null>(null);
  const [copied, setCopied] = useState<string | null>(null);

  // Mark the thing, so the hover peek leaves it alone while the card speaks for it.
  useEffect(() => {
    const el = pinned?.el;
    if (el == null) return;
    el.setAttribute('data-quick', '');
    return () => el.removeAttribute('data-quick');
  }, [pinned]);

  useEffect(() => {
    let down: { x: number; y: number } | null = null;
    const close = () => setPinned(null);
    const onDown = (e: PointerEvent) => {
      down = { x: e.clientX, y: e.clientY };
    };
    const onClick = (e: MouseEvent, named?: PressedThing) => {
      const at = down;
      down = null;
      if (!(e.target instanceof Element)) return;
      if (cardRef.current?.contains(e.target)) return;
      if (e.target.closest(CANVAS_SELECTOR) == null) return;
      if (at != null && Math.hypot(e.clientX - at.x, e.clientY - at.y) > CLICK_SLOP_PX) return;
      // Shift, Ctrl or Cmd picks several things: one card cannot speak for all of them.
      if (e.shiftKey || e.ctrlKey || e.metaKey) return close();
      if (clickAnswer(detailsOpenRef.current) === 'panel') return close();
      // A port has its own card; any other click on a device's plate is the device's.
      const portEl = e.target.closest<HTMLElement>('[data-port-id]');
      const portId = portEl?.dataset.portId;
      const landed = portEl != null && portId != null && portEl.closest(CANVAS_SELECTOR) != null ? { el: portEl, kind: 'port' as const, id: portId } : thingOf(e.target);
      // Where cables cross, the press is for the one the pointer picked, which need not be the one it landed on.
      const picked = named != null ? refind(named) : null;
      const t = named == null ? landed : picked != null ? { el: picked, kind: named.kind, id: named.id } : null;
      if (t == null) return close();
      const r = t.el.getBoundingClientRect();
      const fx = r.width > 0 ? (e.clientX - r.left) / r.width : 0.5;
      const fy = r.height > 0 ? (e.clientY - r.top) / r.height : 0.5;
      setCopied(null);
      setPinned({ target: { kind: t.kind, id: t.id }, el: t.el, fx, fy });
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      // The card is the top thing after a peek: Escape puts it away and nothing else, so a second Esc is the one
      // that leaves an opened device (sign-off r60, r116). Search, a sheet or a menu opened over it goes first.
      if (nextEscape({ above: openAbove(), peek: document.querySelector('.port-peek') != null, card: pinnedRef.current != null }) !== 'card') return;
      e.preventDefault();
      e.stopPropagation();
      close();
    };
    // A double-click anywhere but on the card itself, where it selects a word to copy.
    const onDouble = (e: MouseEvent) => {
      if (e.target instanceof Node && cardRef.current?.contains(e.target)) return;
      close();
    };
    // A thing that stops its own click sends it on by name (`ownPress.ts`).
    const onOwnPress = (e: Event) => {
      const press = (e as CustomEvent<OwnPress | null>).detail;
      if (press?.click != null) onClick(press.click, press.thing);
    };
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('click', onClick);
    window.addEventListener(OWN_PRESS_EVENT, onOwnPress);
    // Heard on the way down: a name keeps its double-click to itself (`NameEdit.tsx`), and the card still goes, so
    // that the first Escape after it is the name box's.
    document.addEventListener('dblclick', onDouble, true);
    document.addEventListener('contextmenu', close, true);
    window.addEventListener('keydown', onKey, true);
    return () => {
      document.removeEventListener('pointerdown', onDown, true);
      document.removeEventListener('click', onClick);
      window.removeEventListener(OWN_PRESS_EVENT, onOwnPress);
      document.removeEventListener('dblclick', onDouble, true);
      document.removeEventListener('contextmenu', close, true);
      window.removeEventListener('keydown', onKey, true);
    };
  }, []);

  const facts: QuickCardFacts | null = pinned == null ? null : pinned.target.kind === 'port' ? quickPortCard(doc, view, pinned.target.id) : quickCard(view, pinned.target);

  // Follow the thing while the camera moves: one read of its box a frame, only while the card is up.
  useLayoutEffect(() => {
    if (pinned == null || facts == null) {
      setPlaced(null);
      return;
    }
    let frame = 0;
    let last = '';
    const tick = () => {
      frame = requestAnimationFrame(tick);
      let el = pinned.el;
      if (!el.isConnected) {
        const again = refind(pinned.target);
        if (again == null) {
          setPinned(null);
          return;
        }
        el = again;
        setPinned({ ...pinned, el });
        return;
      }
      const busy = document.querySelector('.react-flow__node.dragging, .react-flow__connectionline') != null;
      const canvas = el.closest(CANVAS_SELECTOR)?.getBoundingClientRect();
      const card = cardRef.current;
      if (canvas == null || card == null) return;
      const r = el.getBoundingClientRect();
      const a = cardAnchor(pinned.target.kind, pinned, r, rowOf(pinned.target.kind, el));
      const next = placeCard(a, { w: card.offsetWidth, h: card.offsetHeight }, canvas, busy);
      const key = `${next.ax}|${next.ay}|${next.bx}|${next.left}|${next.top}|${next.hidden}`;
      if (key !== last) {
        last = key;
        setPlaced(next);
      }
    };
    tick();
    return () => cancelAnimationFrame(frame);
    // `facts` is recomputed every render; only whether there is a card matters here.
  }, [pinned, facts != null]); // eslint-disable-line react-hooks/exhaustive-deps

  if (pinned == null || facts == null) return null;
  // The panel opens and stays open; the card has said its piece.
  const showDetails = () => {
    window.dispatchEvent(new CustomEvent(SHOW_DETAILS_EVENT));
    setPinned(null);
  };
  const copy = async () => {
    if (facts.address == null) return;
    setCopied((await copyText(facts.address)) ? 'Copied' : 'Select it and copy');
    window.setTimeout(() => setCopied(null), 2000);
  };
  const hidden = placed == null || placed.hidden;
  // In the Diagram look a double-click opens nothing, so the card does not say it does.
  const opens = pinned.el.closest(DIAGRAM_SELECTOR) != null ? null : facts.opens;
  return createPortal(
    <>
      {!hidden && (
        <svg className="quick-card__leader" aria-hidden="true">
          <path d={`M ${placed.ax} ${placed.ay} L ${placed.bx} ${placed.ay}`} className="quick-card__line" />
          <circle cx={placed.ax} cy={placed.ay} r={2.5} className="quick-card__dot" />
        </svg>
      )}
      <div
        ref={cardGhostRef}
        className="quick-card"
        role="dialog"
        // The selection's own card: with it open, the arrow keys and Delete are still the selection's (`shell/keyOwner.ts`).
        data-selection-card=""
        aria-label={`${facts.title}, in short`}
        data-testid="quick-card"
        data-print-omit=""
        style={{ left: placed?.left ?? 0, top: placed?.top ?? 0, visibility: hidden ? 'hidden' : 'visible' }}
      >
        <div className="quick-card__head">
          <span className="quick-card__kind">{facts.kind}</span>
          <button type="button" className="quick-card__close" aria-label="Close" title="Close (Esc)" onClick={() => setPinned(null)}>
            ×
          </button>
        </div>
        <div className="quick-card__title">{facts.title}</div>
        {pinned.target.kind === 'device' && (
          <div className="quick-card__address">
            {facts.address != null ? (
              <>
                <span className="quick-card__ip" title="Management address">
                  {facts.address}
                </span>
                <button type="button" className="quick-card__copy" onClick={() => void copy()}>
                  {copied ?? 'Copy'}
                </button>
              </>
            ) : (
              <span className="quick-card__none">No management address</span>
            )}
          </div>
        )}
        {pinned.target.kind === 'device' && <StatusLine chassisId={pinned.target.id} />}
        <dl className="port-peek__rows">
          {facts.rows.map((row) => (
            <div key={row.key} className="port-peek__row">
              <dt>{row.key}</dt>
              <dd className={row.empty ? 'port-peek__value port-peek__value--empty' : 'port-peek__value'}>{row.value}</dd>
            </div>
          ))}
        </dl>
        <div className="quick-card__foot">
          <button type="button" className="quick-card__details" onClick={showDetails}>
            Details
          </button>
          {opens != null && <span className="quick-card__hint">{OPENS_HINT[opens]}</span>}
        </div>
      </div>
    </>,
    document.body,
  );
}
