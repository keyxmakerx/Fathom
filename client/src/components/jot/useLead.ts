// A lead in hand: press a port, drag, release on another port. Shared by jot mode and the bench (ADR-0102).
// UI-SPEC Motion 2: a wrong drop shakes the target once and the lead springs back to the port it came from;
// so does a lead whose plate is pushed back while it is held. Nothing is recorded either way.
import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react';

export interface Pt {
  x: number;
  y: number;
}

export interface Lead {
  /** The port the lead was pressed on. */
  from: string;
  /** Its centre, where the lead starts and where it springs back to. */
  a: Pt;
  /** The free end, under the pointer. */
  to: Pt;
}

/** How long the free end takes to spring back, in ms. */
export const SPRING_MS = 160;
const SHAKE_CLASS = 'jot-port--shake';

/** Pure: the free end `t` of the way (0 to 1) back from `to` to `a`, easing out. */
export function springPoint(a: Pt, to: Pt, t: number): Pt {
  const k = 1 - (1 - Math.min(1, Math.max(0, t))) ** 3;
  return { x: to.x + (a.x - to.x) * k, y: to.y + (a.y - to.y) * k };
}

function reducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true;
}

export interface LeadHand {
  lead: Lead | null;
  start: (e: ReactPointerEvent, portId: string, a: Pt) => void;
  move: (e: ReactPointerEvent) => void;
  end: (e: ReactPointerEvent) => void;
  /** Lets go of the lead in hand, if any: it springs back and nothing is recorded. */
  springBack: () => void;
}

/**
 * `toStage` turns a pointer into stage units. `onConnect` records a cable and says whether it was made;
 * `false` (a refused pair, a port already taken) shakes the port it was dropped on and springs back.
 */
export function useLead(canDraw: boolean, toStage: (clientX: number, clientY: number) => Pt, onConnect: (from: string, to: string) => boolean | void): LeadHand {
  const [lead, setLead] = useState<Lead | null>(null);
  const held = useRef<Lead | null>(null);
  const frame = useRef<number | null>(null);
  const put = (next: Lead | null) => {
    held.current = next;
    setLead(next);
  };
  const stopSpring = () => {
    if (frame.current != null) cancelAnimationFrame(frame.current);
    frame.current = null;
  };
  useEffect(() => stopSpring, []);

  const springBack = useCallback(() => {
    const from = held.current;
    held.current = null;
    if (from == null) return;
    stopSpring();
    if (reducedMotion() || typeof requestAnimationFrame === 'undefined') {
      setLead(null);
      return;
    }
    const t0 = performance.now();
    const step = (now: number) => {
      const t = (now - t0) / SPRING_MS;
      if (t >= 1) {
        frame.current = null;
        setLead(null);
        return;
      }
      setLead({ ...from, to: springPoint(from.a, from.to, t) });
      frame.current = requestAnimationFrame(step);
    };
    frame.current = requestAnimationFrame(step);
  }, []);

  const start = useCallback(
    (e: ReactPointerEvent, portId: string, a: Pt) => {
      e.stopPropagation();
      if (!canDraw) return;
      stopSpring();
      (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
      put({ from: portId, a, to: a });
    },
    [canDraw],
  );
  const move = useCallback(
    (e: ReactPointerEvent) => {
      const now = held.current;
      if (now) put({ ...now, to: toStage(e.clientX, e.clientY) });
    },
    [toStage],
  );
  const end = useCallback(
    (e: ReactPointerEvent) => {
      const now = held.current;
      if (!now) return;
      const hit = document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>('[data-jot-port]') ?? null;
      const to = hit?.dataset.jotPort;
      if (to == null || to === now.from) {
        put(null);
        return;
      }
      if (onConnect(now.from, to) === false) {
        hit?.classList.remove(SHAKE_CLASS);
        void hit?.offsetWidth; // restart the shake if it is still running
        hit?.classList.add(SHAKE_CLASS);
        window.setTimeout(() => hit?.classList.remove(SHAKE_CLASS), 400);
        springBack();
        return;
      }
      put(null);
    },
    [onConnect, springBack],
  );
  return { lead, start, move, end, springBack };
}
