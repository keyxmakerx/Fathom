// Runs Checks for one open design: standing checks after the document settles, the gesture guard, and the
// panel's own state. The engine and mirror are the design's one pair (`useDesignEngine`, held in DesignPlace);
// this boots nothing of its own.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { isTabletNow } from '../phone/usePhone';

import type { Document } from '../../document/model';
import type { CheckAction, CheckFinding, ChecksResult } from '../../engine/engine';
import type { Mirror } from '../../engine/mirror';
import {
  buildBadgeMap,
  buildCanon,
  defaultOpen,
  escTarget,
  findingKey,
  firstRefusal,
  mayLoadHere,
  involvedKeys,
  isTypingTarget,
  standingDelay,
} from './checksModel';
import { createChecksStore, type ChecksApi } from './checksStore';
import { checksInWorker, WorkerUnavailable } from '../../engine/checksWorkerClient';
import { withSiteLinkFindings } from './siteLinkChecks';

const STORAGE_KEY = 'fathom.checks.panel';

export interface PanelPrefs {
  /** Offset from the docked corner, px. */
  x: number;
  y: number;
  /** null = the user has not chosen: open for refusals and warnings on a wide canvas. */
  open: boolean | null;
}

const DEFAULT_PREFS: PanelPrefs = { x: 0, y: 0, open: null };

export function loadPrefs(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): PanelPrefs {
  try {
    const raw = storage?.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_PREFS;
    const v = JSON.parse(raw) as Partial<PanelPrefs>;
    return {
      x: typeof v.x === 'number' && Number.isFinite(v.x) ? v.x : 0,
      y: typeof v.y === 'number' && Number.isFinite(v.y) ? v.y : 0,
      open: typeof v.open === 'boolean' ? v.open : null,
    };
  } catch {
    return DEFAULT_PREFS;
  }
}

export function savePrefs(prefs: PanelPrefs, storage: Pick<Storage, 'setItem'> | undefined = globalThis.localStorage): void {
  try {
    storage?.setItem(STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Private mode or a full disk: the panel just forgets where it was.
  }
}

export interface RefusalState {
  finding: CheckFinding;
  x: number;
  y: number;
}

export interface ChecksController {
  api: ChecksApi;
  result: ChecksResult | null;
  /** The engine did not run (it failed to start or threw). */
  unavailable: boolean;
  open: boolean;
  setOpen(open: boolean): void;
  prefs: PanelPrefs;
  setOffset(x: number, y: number): void;
  /** Width of the canvas area the panel sits on, px; null until measured. */
  canvasWidth: number | null;
  setCanvasWidth(w: number): void;
  why: CheckFinding | null;
  /** Bumps on every Why? click, so the card scrolls into view and takes focus again. */
  whyToken: number;
  /** `trigger` is the button that asked: Esc or Close returns focus to it. */
  openWhy(f: CheckFinding, trigger?: HTMLElement | null): void;
  closeWhy(): void;
  showKey: string | null;
  toggleShow(f: CheckFinding): void;
  refusal: RefusalState | null;
  dismissRefusal(): void;
  /** A line under the summary with one button: "2 IP plan findings ignored here · Show them again". */
  aside?: CheckAside | null;
}

export interface CheckAside {
  text: string;
  action: CheckAction;
}

interface Inputs {
  doc: Document | null;
  /** Starts the engine once (`useDesignEngine`'s `ensureMirror`). */
  boot: () => Promise<Mirror>;
  /** The mirror; null before it has booted. Synced to `doc` first if stale (`Mirror.sync`), unless `load` is false. */
  mirrorNow: (load?: boolean) => Mirror | null;
  /** How long the last sync of the module took, ms; null before there has been a measurable one. */
  loadCostMs: () => number | null;
  /** Findings the engine cannot make because they need another design or the server: links between sites, the IP plan. */
  extra?: readonly CheckFinding[];
  /** Until the person chooses, the panel stays folded rather than opening for refusals and warnings: Inventory and
   * Sheet, where it would cover the list or the page. */
  foldedUntilChosen?: boolean;
  aside?: CheckAside | null;
}

const NO_EXTRA: readonly CheckFinding[] = [];

export function useChecksController({ doc, boot, mirrorNow, loadCostMs, extra = NO_EXTRA, foldedUntilChosen = false, aside = null }: Inputs): ChecksController {
  const [store] = useState(createChecksStore);
  const [engineResult, setResult] = useState<ChecksResult | null>(null);
  const result = useMemo(() => withSiteLinkFindings(engineResult, extra), [engineResult, extra]);
  const [unavailable, setUnavailable] = useState(false);
  const [prefs, setPrefs] = useState<PanelPrefs>(() => loadPrefs());
  const [why, setWhy] = useState<CheckFinding | null>(null);
  const [showKey, setShowKey] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<RefusalState | null>(null);
  const [canvasWidth, setCanvasWidth] = useState<number | null>(null);
  const [whyToken, setWhyToken] = useState(0);
  const whyTrigger = useRef<HTMLElement | null>(null);
  const latest = useRef({ boot, mirrorNow, loadCostMs });
  latest.current = { boot, mirrorNow, loadCostMs };
  const docRef = useRef(doc);
  docRef.current = doc;
  // Checks' own worker's last delta, ms: it sizes the wait, as the page's last sync does without a worker.
  const workerDeltaMs = useRef<number | null>(null);
  const pointer = useRef({ x: 0, y: 0 });
  const tokenRef = useRef(0);
  // A pointer is down: a drag or a gesture is on, so the standing run waits.
  const pressed = useRef(false);
  useEffect(() => {
    const press = () => {
      pressed.current = true;
    };
    const lift = () => {
      pressed.current = false;
    };
    window.addEventListener('pointerdown', press, true);
    window.addEventListener('pointerup', lift, true);
    window.addEventListener('pointercancel', lift, true);
    window.addEventListener('blur', lift);
    return () => {
      window.removeEventListener('pointerdown', press, true);
      window.removeEventListener('pointerup', lift, true);
      window.removeEventListener('pointercancel', lift, true);
      window.removeEventListener('blur', lift);
    };
  }, []);

  // Where the pointer last was: the refusal card opens there.
  useEffect(() => {
    pointer.current = { x: window.innerWidth / 2, y: window.innerHeight / 2 };
    const track = (e: PointerEvent) => {
      pointer.current = { x: e.clientX, y: e.clientY };
    };
    window.addEventListener('pointermove', track, true);
    window.addEventListener('pointerup', track, true);
    return () => {
      window.removeEventListener('pointermove', track, true);
      window.removeEventListener('pointerup', track, true);
    };
  }, []);

  // Standing checks, once the document has been quiet for a while: longer the dearer the last load was, and never
  // while a pointer is down (a drag or gesture is on). Any further edit restarts the wait.
  useEffect(() => {
    if (doc == null) return undefined;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let waiting = false;
    const run = () => {
      if (pressed.current) {
        waiting = true;
        return;
      }
      const show = (next: ChecksResult) => {
        if (cancelled) return;
        const canon = buildCanon(doc);
        store.set({ badges: buildBadgeMap(next.findings, canon), canon });
        setResult(next);
        setUnavailable(false);
        const shown = store.get().show;
        if (shown != null && !next.findings.some((f) => findingKey(f) === findingKey(shown.finding))) {
          store.set({ show: null });
          setShowKey(null);
        }
      };
      const fail = () => {
        if (!cancelled) setUnavailable(true);
      };
      // On the page's engine: what runs where a worker cannot.
      const onPage = () =>
        latest.current.boot().then(() => {
          if (cancelled) return;
          if (pressed.current) {
            waiting = true;
            return;
          }
          const mirror = latest.current.mirrorNow();
          if (mirror != null) show(mirror.checks());
        });
      const worker = checksInWorker();
      if (worker == null) {
        onPage().catch(fail);
        return;
      }
      // The page's engine still starts, for the gesture guard; the design goes into it only when something on
      // the page needs it.
      latest.current.boot().catch(() => undefined);
      worker
        .run(doc)
        .then((r) => {
          if (r.kind === 'delta') workerDeltaMs.current = r.loadMs;
          show(r.result);
        })
        .catch((e: unknown) => (e instanceof WorkerUnavailable ? onPage() : Promise.reject(e)))
        .catch(fail);
    };
    const arm = () => {
      clearTimeout(timer);
      timer = setTimeout(run, standingDelay(workerDeltaMs.current ?? latest.current.loadCostMs()));
    };
    const release = () => {
      if (waiting && !pressed.current) {
        waiting = false;
        arm();
      }
    };
    window.addEventListener('pointerup', release, true);
    window.addEventListener('pointercancel', release, true);
    window.addEventListener('blur', release);
    arm();
    return () => {
      cancelled = true;
      clearTimeout(timer);
      window.removeEventListener('pointerup', release, true);
      window.removeEventListener('pointercancel', release, true);
      window.removeEventListener('blur', release);
    };
  }, [doc, store]);

  const guardCable = useCallback<ChecksApi['guardCable']>((from, to, medias, ownPort) => {
    let mirror: Mirror | null = null;
    try {
      // A sync measured as dear is not paid here (a safety net: a delta sync is cheap): use what the module holds
      // (unknown ports give no rows; it fails open).
      mirror = latest.current.mirrorNow(mayLoadHere(latest.current.mirrorNow(false), docRef.current, latest.current.loadCostMs()));
    } catch {
      // Not loadable now: go ahead.
    }
    const hit = firstRefusal(mirror, from, to, medias, ownPort);
    setRefusal(hit == null ? null : { finding: hit, x: pointer.current.x, y: pointer.current.y });
    return hit != null;
  }, []);

  const clearShow = useCallback(() => {
    store.set({ show: null });
    setShowKey(null);
  }, [store]);

  const toggleShow = useCallback(
    (f: CheckFinding) => {
      const key = findingKey(f);
      if (store.get().show != null && findingKey(store.get().show!.finding) === key) {
        clearShow();
        return;
      }
      tokenRef.current += 1;
      store.set({ show: { finding: f, keys: involvedKeys(f, store.get().canon), token: tokenRef.current } });
      setShowKey(key);
    },
    [store, clearShow],
  );

  const api = useMemo<ChecksApi>(() => ({ store, guardCable, clearShow }), [store, guardCable, clearShow]);

  const update = useCallback((patch: Partial<PanelPrefs>) => {
    setPrefs((p) => {
      const next = { ...p, ...patch };
      savePrefs(next);
      return next;
    });
  }, []);

  // The default reads the canvas as it is with the panel folded. Read with the panel open it chased its own tail:
  // opening narrowed the canvas under the threshold, which folded it, which widened the canvas again, and at 768
  // the panel's room stood open and blank beside a 500px drawing (the director's INV-6 drive, 2026-12-12).
  const foldedWidthRef = useRef<number | null>(null);
  const wasOpenRef = useRef(false);
  if (!wasOpenRef.current && canvasWidth != null) foldedWidthRef.current = canvasWidth;
  const open = prefs.open ?? (foldedUntilChosen ? false : defaultOpen(result, foldedWidthRef.current, isTabletNow()));
  wasOpenRef.current = open;

  // A Show belongs to the open panel: folding it ends the Show.
  useEffect(() => {
    if (!open && showKey != null) clearShow();
  }, [open, showKey, clearShow]);

  const closeWhy = useCallback(() => {
    setWhy(null);
    const back = whyTrigger.current;
    whyTrigger.current = null;
    if (back?.isConnected) back.focus();
  }, []);
  const dismissRefusal = useCallback(() => setRefusal(null), []);

  // Esc closes the topmost of: the refusal card, a running Show, the Why card. Not while typing or while a
  // dialog (the paste card, the colour picker) is up: that Esc is theirs. Nothing is stopped; what it closes is
  // marked handled with preventDefault, which the canvas's own Esc checks.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      if (isTypingTarget(e.target as HTMLElement | null) || isTypingTarget(document.activeElement)) return;
      if (document.querySelector('[role="dialog"], [role="menu"], [aria-modal="true"]') != null) return;
      const which = escTarget({ refusal: refusal != null, show: showKey != null, why: why != null });
      if (which == null) return;
      e.preventDefault();
      if (which === 'refusal') dismissRefusal();
      else if (which === 'show') clearShow();
      else closeWhy();
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [refusal, showKey, why, clearShow, closeWhy, dismissRefusal]);

  return {
    api,
    result,
    unavailable,
    open,
    setOpen: (o) => update({ open: o }),
    prefs,
    setOffset: (x, y) => update({ x, y }),
    canvasWidth,
    setCanvasWidth,
    why,
    whyToken,
    openWhy: (f, trigger) => {
      whyTrigger.current = trigger ?? null;
      setWhy(f);
      setWhyToken((n) => n + 1);
      if (!open) update({ open: true });
    },
    closeWhy,
    showKey,
    toggleShow,
    refusal,
    dismissRefusal,
    aside,
  };
}
