// Runs one trace for the open design: the start, the far end, the optional flow. The engine and mirror are the
// ones the page already holds (RacksPlace); this boots nothing of its own.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import type { Document } from '../../document/model';
import { deviceOfChassis } from '../../document/firmware';
import { haPairOf, rackDevices, type ChassisView, type ClosetView, type FixtureView } from '../../document/view';
import type { TraceResult } from '../../engine/engine';
import type { Mirror } from '../../engine/mirror';
import { searchDesign } from '../shell/search';
import { isTabletNow } from '../phone/usePhone';
import { parseFlow, readAddress } from './traceModel';
import { createTracePlayer, traceKey } from './tracePlayback';
import { createTraceStore, type TraceStore } from './traceStore';
import { cableModes, canStep, clampStep, stepCanvas, stepsOf, type Step, type StepAt } from './traceSteps';

export interface TraceEnd {
  deviceId: string;
  label: string;
}

export interface TraceController {
  open: boolean;
  store: TraceStore;
  from: TraceEnd | null;
  query: string;
  /** A device picked from the list, or null while the box holds an address or nothing. */
  target: TraceEnd | null;
  flowText: string;
  /** True when the flow box holds something that is not `TCP 445` or `UDP 53`. */
  flowBad: boolean;
  suggestions: TraceEnd[];
  result: TraceResult | null;
  error: string;
  /** A trace is asked for and its answer has not come back. */
  pending: boolean;
  openFrom(chassisId: string): void;
  /** A cable's path: from the device at one end to the device at the other (r116, a cable's "Trace this path"). */
  openBetween(fromChassisId: string, toChassisId: string): void;
  /** Opens a whole question at once: from a device to an address or device name, with a flow (may be empty).
   * With `frame`, the canvas moves to the answer's path before the hops light. */
  ask(chassisId: string, to: string, flowText: string, frame?: boolean): void;
  /** Opens a trace already filled in: a lesson's trace step asks for one. `from` may be a device or a port. */
  openWith(from: TraceEnd, to: TraceEnd, flowText: string): void;
  close(): void;
  setQuery(text: string): void;
  pick(end: TraceEnd): void;
  setFlowText(text: string): void;
  /** Plays the hops again, one by one. */
  replay(): void;
  /** While stepping through: every step, where it stands, the step the card is on, and each cable's VLAN mode (for
   * the explainer a cable hop links). Null when not stepping. */
  stepping: Stepping | null;
  /** Starts stepping through from the first hop. */
  startSteps(): void;
  nextStep(): void;
  backStep(): void;
  /** Carries the stepping on into one pool member's walk and its reply (ADR-0093). */
  walkMember(member: number): void;
  /** Back to every hop at once. */
  stopSteps(): void;
}

export interface Stepping {
  steps: Step[];
  at: StepAt;
  step: Step;
  modes: ReadonlyMap<string, 'trunk' | 'access'>;
}

/** The trace end for a device, found by its chassis id wherever it sits: a rack unit, a shelf slot, a wall,
 * desk or ceiling, or nowhere yet. A shelf or surface device's Device is read off the design itself. */
function endFor(view: Pick<ClosetView, 'racks' | 'unplaced'> & Partial<Pick<ClosetView, 'surfaces'>>, doc: Document | null, chassisId: string): TraceEnd | null {
  const end = unitEndFor(view, doc, chassisId);
  // #444 option A: a trace from a unit of an HA pair is a trace from the pair, as each of its steps says.
  const pair = end != null && doc != null ? haPairOf(doc, end.deviceId) : null;
  return end != null && pair != null ? { ...end, label: pair.name } : end;
}

function unitEndFor(view: Pick<ClosetView, 'racks' | 'unplaced'> & Partial<Pick<ClosetView, 'surfaces'>>, doc: Document | null, chassisId: string): TraceEnd | null {
  for (const rack of view.racks) for (const c of rackDevices(rack)) if (c.id === chassisId) return endOf(c);
  const loose = view.unplaced.find((c) => c.id === chassisId);
  if (loose != null) return endOf(loose);
  const label = offRackLabel(view, chassisId);
  if (label == null || doc == null) return null;
  const deviceId = deviceOfChassis(doc, chassisId);
  return deviceId == null ? null : { deviceId, label };
}

function offRackLabel(view: Pick<ClosetView, 'racks'> & Partial<Pick<ClosetView, 'surfaces'>>, chassisId: string): string | null {
  for (const rack of view.racks) for (const shelf of rack.shelves ?? []) for (const o of shelf.occupants) if (o.id === chassisId && o.kind === 'chassis') return o.label;
  const walk = (list: readonly FixtureView[]): string | null => {
    for (const f of list) {
      if (f.id === chassisId && f.kind === 'chassis') return f.label;
      const inner = walk(f.fixtures);
      if (inner != null) return inner;
    }
    return null;
  };
  for (const surface of view.surfaces ?? []) {
    const hit = walk(surface.fixtures);
    if (hit != null) return hit;
  }
  return null;
}

const endOf = (c: ChassisView): TraceEnd => ({ deviceId: c.deviceId, label: c.hostname || c.model });

interface Deps {
  doc: Document | null;
  view: Pick<ClosetView, 'racks' | 'unplaced'> & Partial<Pick<ClosetView, 'surfaces'>>;
  boot: () => Promise<Mirror>;
  mirrorNow: (load?: boolean) => Mirror | null;
  /** The routing table lit on the Routing lens (r101): a start device with VRFs walks in it. */
  table?: string | null;
}

export function useTraceController({ doc, view, boot, mirrorNow, table }: Deps): TraceController {
  const store = useMemo(createTraceStore, []);
  const player = useMemo(() => createTracePlayer(store), [store]);
  const playedKey = useRef('');
  // A pressed question asks for its answer to be framed; the number tells one such answer from the next.
  const wantFrame = useRef(false);
  const frames = useRef(0);
  useEffect(() => () => player.cancel(), [player]);
  const [from, setFrom] = useState<TraceEnd | null>(null);
  const [query, setQueryText] = useState('');
  const [target, setTarget] = useState<TraceEnd | null>(null);
  const [flowText, setFlowText] = useState('');
  const [result, setResult] = useState<TraceResult | null>(null);
  const [error, setError] = useState('');
  const runRef = useRef(0);
  const [stepAt, setStepAt] = useState<StepAt | null>(null);
  // The step the canvas last moved for, so a live edit under the card does not move the camera again.
  const steppedKey = useRef('');

  const flow = parseFlow(flowText);
  const address = target == null ? readAddress(query) : null;
  const to = target?.deviceId ?? address;

  useEffect(() => {
    if (from == null || to == null || flow === null) {
      setResult(null);
      setError('');
      player.cancel();
      playedKey.current = '';
      // The frame stays while the panel is open with no answer in it: only closing ends it.
      store.set({ ...store.get(), result: null, revealed: null });
      return undefined;
    }
    const run = ++runRef.current;
    void (async () => {
      try {
        await boot();
        const mirror = mirrorNow(true);
        if (mirror == null || run !== runRef.current) return;
        const r = mirror.trace(from.deviceId, to, flow === 'none' ? undefined : flow, table ?? undefined);
        if (run !== runRef.current) return;
        setResult(r);
        setError('');
        // A new answer plays hop by hop; the same one coming back after a live edit just updates in place.
        const key = traceKey(r);
        if (key === playedKey.current) store.set({ ...store.get(), result: r });
        else {
          playedKey.current = key;
          // A different walk: stepping through the last one ends without moving the camera back to it.
          steppedKey.current = '';
          setStepAt(null);
          // UI/UX audit R-B: at a tablet's width the panel covers half the drawing, so an answer there frames its path
          // in what is left, as a pressed question does; at a desk a typed answer leaves the camera where it is.
          if (wantFrame.current || isTabletNow()) player.play(r, (frames.current += 1));
          else player.play(r);
        }
        wantFrame.current = false;
      } catch (e) {
        if (run !== runRef.current) return;
        setResult(null);
        setError(e instanceof Error ? e.message : 'The trace could not run.');
        player.cancel();
        playedKey.current = '';
        wantFrame.current = false;
        store.set({ ...store.get(), result: null, revealed: null });
      }
    })();
    return undefined;
    // `doc` re-runs the trace when the design changes under it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [from?.deviceId, to, flowText, doc, table]);

  const suggestions = useMemo(() => {
    if (target != null || query.trim() === '' || address != null) return [];
    const out: TraceEnd[] = [];
    for (const hit of searchDesign(view, query, doc ?? undefined, 24)) {
      const kind = hit.selection?.kind;
      if (hit.group !== 'Devices' || (kind !== 'chassis' && kind !== 'occupant' && kind !== 'fixture')) continue;
      const end = endFor(view, doc, hit.selection.id);
      if (end != null && end.deviceId !== from?.deviceId) out.push(end);
    }
    return out.slice(0, 6);
  }, [view, doc, query, target, address, from?.deviceId]);

  const openFrom = useCallback(
    (chassisId: string) => {
      const end = endFor(view, doc, chassisId);
      if (end == null) return;
      wantFrame.current = false;
      setFrom(end);
      setQueryText('');
      setTarget(null);
      setResult(null);
      setError('');
    },
    [view, doc],
  );

  const openBetween = useCallback(
    (fromChassisId: string, toChassisId: string) => {
      const start = endFor(view, doc, fromChassisId);
      const end = endFor(view, doc, toChassisId);
      if (start == null) return;
      if (end == null) return openFrom(fromChassisId);
      wantFrame.current = false;
      setFrom(start);
      setTarget(end);
      setQueryText(end.label);
      setFlowText('');
      setResult(null);
      setError('');
    },
    [view, doc, openFrom],
  );

  const ask = useCallback(
    (chassisId: string, toText: string, flowWords: string, frame = false) => {
      const end = endFor(view, doc, chassisId);
      if (end == null) return;
      wantFrame.current = frame;
      setFrom(end);
      setQueryText(toText);
      setTarget(null);
      setFlowText(flowWords);
      setResult(null);
      setError('');
    },
    [view, doc],
  );

  const openWith = useCallback((start: TraceEnd, end: TraceEnd, flow: string) => {
    wantFrame.current = false;
    setFrom(start);
    setTarget(end);
    setQueryText(end.label);
    setFlowText(flow);
    setResult(null);
    setError('');
  }, []);

  const close = useCallback(() => {
    runRef.current += 1;
    setFrom(null);
    setQueryText('');
    setTarget(null);
    setFlowText('');
    setResult(null);
    setError('');
    player.cancel();
    playedKey.current = '';
    wantFrame.current = false;
    steppedKey.current = '';
    setStepAt(null);
    store.set({ result: null });
  }, [store, player]);

  const replay = useCallback(() => {
    const r = store.get().result;
    if (r != null) player.play(r);
  }, [store, player]);

  const setQuery = useCallback((text: string) => {
    setQueryText(text);
    setTarget(null);
  }, []);

  const pick = useCallback((end: TraceEnd) => {
    setTarget(end);
    setQueryText(end.label);
  }, []);

  // Stepping through. Each cable's mode is read off the design only while stepping.
  const stepOn = stepAt != null && result != null;
  const modes = useMemo(() => (stepOn ? cableModes(doc) : new Map<string, 'trunk' | 'access'>()), [stepOn, doc]);
  const stepping = useMemo<Stepping | null>(() => {
    if (stepAt == null || result == null) return null;
    const at = clampStep(result, stepAt);
    const steps = stepsOf(result, at.member);
    const step = steps[at.position];
    return step == null ? null : { steps, at, step, modes };
  }, [stepAt, result, modes]);

  // The canvas follows the card: the step's walk, lit up to it, and the camera on its hop. Leaving the steps frames
  // the whole path again.
  useEffect(() => {
    if (result == null) return;
    if (stepping == null) {
      if (steppedKey.current === '') return;
      steppedKey.current = '';
      store.set({ ...store.get(), result, revealed: null, focus: null, frame: (frames.current += 1) });
      return;
    }
    const drawn = stepCanvas(result, stepping.step);
    const key = `${stepping.at.member ?? ''}|${stepping.at.position}`;
    const moved = key !== steppedKey.current;
    steppedKey.current = key;
    const s = store.get();
    store.set({ ...s, result: drawn.result, revealed: drawn.revealed, focus: drawn.focus, frame: moved ? (frames.current += 1) : s.frame });
  }, [stepping, result, store]);

  const startSteps = useCallback(() => {
    if (!canStep(result)) return;
    player.cancel();
    setStepAt({ member: null, position: 0 });
  }, [result, player]);

  const count = stepping?.steps.length ?? 0;
  const nextStep = useCallback(() => setStepAt((at) => (at == null ? at : { ...at, position: Math.min(at.position + 1, Math.max(0, count - 1)) })), [count]);
  const backStep = useCallback(
    () =>
      setStepAt((at) => {
        if (at == null) return at;
        // Back from a member's first hop returns to the pool, on the trace's own walk.
        if (at.member != null && result != null && at.position <= result.hops.length) return { member: null, position: result.hops.length - 1 };
        return { ...at, position: Math.max(0, at.position - 1) };
      }),
    [result],
  );
  const walkMember = useCallback(
    (member: number) => {
      if (result == null || result.members[member] == null) return;
      setStepAt({ member, position: result.hops.length });
    },
    [result],
  );
  const stopSteps = useCallback(() => setStepAt(null), []);

  return {
    open: from != null,
    store,
    from,
    query,
    target,
    flowText,
    flowBad: flow === null,
    suggestions,
    result,
    error,
    pending: from != null && to != null && flow !== null && result == null && error === '',
    openFrom,
    openBetween,
    ask,
    openWith,
    close,
    setQuery,
    pick,
    setFlowText,
    replay,
    stepping,
    startSteps,
    nextStep,
    backStep,
    walkMember,
    stopSteps,
  };
}
