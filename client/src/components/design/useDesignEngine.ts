// The one checks engine and mirror for an open design (ADR-0052 §1/§4, ADR-0061 §5, ADR-0091 as built). Held in
// DesignPlace, above the Canvas and Inventory places, so every view's Checks, the config drawer, the inside stop,
// Plans, It's down and Trace use the same module, and switching view does not boot it again.
//
// `Engine.init()` fetches and boots the wasm module (`engine.ts`'s own doc), which is not free, so it happens on
// first need and never at sign-in or on opening the design. A second "first need" before the first boot resolves
// joins the same boot rather than start another.
import { useCallback, useMemo, useRef, useState, type MutableRefObject } from 'react';

import { pinEngine } from '../../api/engines';
import type { Document } from '../../document/model';
import { Engine, EngineTrap } from '../../engine/engine';
import { Mirror } from '../../engine/mirror';

/** The design an engine reads for (ADR-0044 Rule 4): it boots with the version of each engine this design reads
 * with, and the first paste that reads with one pins it. */
export interface EngineFor {
  organisationId: string;
  designId: string;
}

/** After `engine` read a paste for `platform`: pin the version it read with, when the design has no pin for that
 * engine yet or its pin is no longer served. Nothing is said when it fails: the next paste asks again, and the
 * server refuses a version the design is not served. */
export function pinAfterReading(engine: Engine, where: EngineFor, platform: string): void {
  const dict = engine.dictionaries.find((d) => d.platform === platform);
  if (dict == null || dict.floor === true || dict.engine == null || dict.version == null) return;
  const facts = engine.designEngines?.engines.find((e) => e.engine === dict.engine);
  if (facts == null || (facts.pinned === dict.version && facts.moved == null)) return;
  // One ask per engine at a time: a preview reads a paste twice.
  const pending = asking.get(engine) ?? new Set<string>();
  asking.set(engine, pending);
  if (pending.has(dict.engine)) return;
  pending.add(dict.engine);
  const version = dict.version;
  void pinEngine(where.organisationId, where.designId, dict.engine, version, 'read')
    .then(
      () => {
        facts.pinned = version;
        facts.moved = null;
      },
      () => {},
    )
    .finally(() => pending.delete(facts.engine));
}

const asking = new WeakMap<Engine, Set<string>>();

export interface DesignEngine {
  /** The mirror; null before it has booted, or after a trap until the next need boots another. */
  mirrorRef: MutableRefObject<Mirror | null>;
  /** The engine itself, for the redaction gate Plans runs its notes through. */
  engineRef: MutableRefObject<Engine | null>;
  /** The `Document` the module currently holds, by reference. `writePlain` and `loadPlain` (`mirror.ts`'s `load`)
   * are not free (measured: seconds on a realistic multi-thousand-line capture), so every caller loads the module
   * only when the document it holds is stale. Reference equality is enough: every `document/commands.ts` and
   * `document/edit.ts` call and `mirror.pasteInto`'s readback return a fresh `Document`. */
  mirrorLoadedDocRef: MutableRefObject<Document | null>;
  /** Bumps once the mirror goes from null to real, or is dropped: a ref change alone schedules no render. */
  version: number;
  /** A trapped module is never reused: drop it, so the next need boots another and loads the design whole. */
  discardTrapped: () => void;
  /** Boots the engine once. */
  ensureMirror: () => Promise<Mirror>;
  /** The design's engine versions changed (a Steward chose another): the next need boots with them. */
  reboot: () => void;
  /** Syncs `target` into the module, measuring what it cost. */
  loadInto: (mirror: Mirror, target: Document, discard?: () => void) => void;
  /** How long the last sync of the module took, ms; null before there has been a measurable one. */
  loadCostMs: () => number | null;
}

export function useDesignEngine(where?: EngineFor): DesignEngine {
  const mirrorRef = useRef<Mirror | null>(null);
  const engineRef = useRef<Engine | null>(null);
  const mirrorPromiseRef = useRef<Promise<Mirror> | null>(null);
  const mirrorLoadedDocRef = useRef<Document | null>(null);
  const [version, setVersion] = useState(0);
  // Read at each boot, so a boot after a re-render uses the design as it is now.
  const whereRef = useRef(where);
  whereRef.current = where;

  const discardTrapped = useCallback(() => {
    mirrorRef.current = null;
    mirrorPromiseRef.current = null;
    mirrorLoadedDocRef.current = null;
    setVersion((n) => n + 1);
  }, []);

  const ensureMirror = useCallback((): Promise<Mirror> => {
    if (mirrorRef.current?.trapped) discardTrapped();
    if (mirrorPromiseRef.current == null) {
      const where = whereRef.current;
      const source = where == null ? 'server' : { design: where };
      mirrorPromiseRef.current = Engine.init(undefined, source).then((engine) => {
        if (where != null) engine.onRead = (platform) => pinAfterReading(engine, where, platform);
        const mirror = new Mirror(engine);
        engineRef.current = engine;
        mirrorRef.current = mirror;
        setVersion((n) => n + 1);
        return mirror;
      });
    }
    return mirrorPromiseRef.current;
  }, [discardTrapped]);

  const reboot = useCallback(() => {
    engineRef.current = null;
    discardTrapped();
  }, [discardTrapped]);

  // Checks sizes its wait and its guard by the last sync's cost. After the first full load the next sync is a
  // delta, so one full load says little about it and is not counted; a second full load in a row (the module keeps
  // answering "resync needed") is the real cost and is.
  const loadCostRef = useRef<number | null>(null);
  const fullStreakRef = useRef(0);
  const loadInto = useCallback(
    (mirror: Mirror, target: Document, discard: () => void = discardTrapped) => {
      const t0 = performance.now();
      let kind: ReturnType<Mirror['sync']>;
      try {
        kind = mirror.sync(target);
      } catch (e) {
        if (e instanceof EngineTrap) discard();
        throw e;
      }
      const ms = performance.now() - t0;
      fullStreakRef.current = kind === 'full' ? fullStreakRef.current + 1 : 0;
      if (kind === 'delta' || (kind === 'full' && fullStreakRef.current > 1)) loadCostRef.current = ms;
      mirrorLoadedDocRef.current = target;
    },
    [discardTrapped],
  );
  const loadCostMs = useCallback(() => loadCostRef.current, []);

  return useMemo(
    () => ({ mirrorRef, engineRef, mirrorLoadedDocRef, version, discardTrapped, ensureMirror, reboot, loadInto, loadCostMs }),
    [version, discardTrapped, ensureMirror, reboot, loadInto, loadCostMs],
  );
}

/** The engine for one document: `withMirror` boots and syncs before a use; `mirrorNow` returns what is booted
 * (synced first if stale, unless `load` is false), for Checks' standing run and gesture guard. */
export function useMirrorFor(engine: DesignEngine, doc: Document | null) {
  const { ensureMirror, loadInto, mirrorRef, mirrorLoadedDocRef } = engine;
  const withMirror = useCallback(async (): Promise<Mirror> => {
    const mirror = await ensureMirror();
    if (doc != null && mirrorLoadedDocRef.current !== doc) loadInto(mirror, doc);
    return mirror;
  }, [ensureMirror, doc, loadInto, mirrorLoadedDocRef]);
  const mirrorNow = useCallback(
    (load = true): Mirror | null => {
      const mirror = mirrorRef.current;
      if (mirror == null || doc == null) return null;
      if (load && mirrorLoadedDocRef.current !== doc) loadInto(mirror, doc);
      return mirror;
    },
    [doc, loadInto, mirrorRef, mirrorLoadedDocRef],
  );
  return { withMirror, mirrorNow };
}
