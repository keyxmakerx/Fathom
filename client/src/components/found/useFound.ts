// The open design's Found list and the monitor's status, fetched while the design is open. Status is
// asked again every few minutes only while the page is in view, and only when the design has a
// source; the answer lives in memory here and is never written to the design.

import { createContext, useCallback, useEffect, useRef, useState } from 'react';

import { ApiRefusal } from '../../api/errors';
import { fetchFound, fetchStatus, type Found, type StatusAnswer } from '../../api/discovery';
import { fetchMonitor, type MonitorAnswer } from '../../api/monitor';
import { POLL_MS, type Dot } from './status';

/** `refused`: the server answered 403, so this person is not the organisation's Steward and the
 * Found list is not theirs to work (the up or down dots still are, for anyone who can read). */
export type FoundLoad =
  | { status: 'loading' }
  | { status: 'refused' }
  | { status: 'error'; message: string }
  | { status: 'ready'; value: Found };

/** Each drawn chassis's dot, for the canvas; null when no source is read for this design. */
export const StatusDotsContext = createContext<ReadonlyMap<string, Dot> | null>(null);
/** Why the monitors are not read for this person (reading off, no login of their own, a failed read), or null. */
export const MonitorProblemContext = createContext<string | null>(null);

function words(e: unknown): string {
  return e instanceof Error ? e.message : 'That did not work.';
}

export function useFound(organisation: string, designId: string, enabled: boolean): { load: FoundLoad | null; reload: () => void } {
  const [load, setLoad] = useState<FoundLoad | null>(null);
  const [token, setToken] = useState(0);
  useEffect(() => {
    if (!enabled) {
      setLoad(null);
      return;
    }
    let live = true;
    setLoad((l) => (l?.status === 'ready' ? l : { status: 'loading' }));
    fetchFound(organisation, designId).then(
      (value) => live && setLoad({ status: 'ready', value }),
      (e: unknown) => live && setLoad(e instanceof ApiRefusal && e.status === 403 ? { status: 'refused' } : { status: 'error', message: words(e) }),
    );
    return () => {
      live = false;
    };
  }, [organisation, designId, enabled, token]);
  const reload = useCallback(() => setToken((t) => t + 1), []);
  return { load, reload };
}

/** The monitor's last answer and the time, ticking each minute so an old answer greys out on its own. */
export function useStatus(organisation: string, designId: string, enabled: boolean): { answer: StatusAnswer | null; now: number } {
  const [answer, setAnswer] = useState<StatusAnswer | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const last = useRef(0);
  useEffect(() => {
    if (!enabled) {
      setAnswer(null);
      return;
    }
    let live = true;
    const ask = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      last.current = Date.now();
      fetchStatus(organisation, designId).then(
        (a) => live && setAnswer(a),
        // A refusal (no reader, reading off, no Draw for a fresh read) leaves the last answer to grey out.
        () => {},
      );
    };
    ask();
    const poll = setInterval(ask, POLL_MS);
    const tick = setInterval(() => setNow(Date.now()), 60_000);
    const seen = () => {
      setNow(Date.now());
      if (document.visibilityState === 'visible' && Date.now() - last.current >= POLL_MS) ask();
    };
    document.addEventListener('visibilitychange', seen);
    return () => {
      live = false;
      clearInterval(poll);
      clearInterval(tick);
      document.removeEventListener('visibilitychange', seen);
    };
  }, [organisation, designId, enabled]);
  return { answer, now };
}

/** What Prometheus and Alertmanager say (ADR-0115): asked on the same rhythm as the status, held on the server for two minutes,
 * and never written to the design. */
export function useMonitor(organisation: string, designId: string, enabled: boolean): { answer: MonitorAnswer | null; now: number } {
  const [answer, setAnswer] = useState<MonitorAnswer | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const last = useRef(0);
  useEffect(() => {
    if (!enabled) {
      setAnswer(null);
      return;
    }
    let live = true;
    const ask = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      last.current = Date.now();
      fetchMonitor(organisation, designId).then(
        (a) => live && setAnswer(a),
        // A refusal (no reader, reading off, no Draw for a fresh read) leaves the last answer to grey out.
        () => {},
      );
    };
    ask();
    const poll = setInterval(ask, POLL_MS);
    const tick = setInterval(() => setNow(Date.now()), 60_000);
    const seen = () => {
      setNow(Date.now());
      if (document.visibilityState === 'visible' && Date.now() - last.current >= POLL_MS) ask();
    };
    document.addEventListener('visibilitychange', seen);
    return () => {
      live = false;
      clearInterval(poll);
      clearInterval(tick);
      document.removeEventListener('visibilitychange', seen);
    };
  }, [organisation, designId, enabled]);
  return { answer, now };
}
