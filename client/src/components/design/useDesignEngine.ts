// The one checks engine and mirror for an open design (ADR-0052 §1/§4, ADR-0061 §5, ADR-0091 as built). Held in
// DesignPlace, above the Canvas and Inventory places, so every view's Checks, the config drawer, the inside stop,
// Plans, It's down and Trace use the same module, and switching view does not boot it again.
//
// `Engine.init()` fetches and boots the wasm module (`engine.ts`'s own doc), which is not free, so it happens on
// first need and never at sign-in or on opening the design. A second "first need" before the first boot resolves
// joins the same boot rather than start another.
import { useCallback, useMemo, useRef, useState, type MutableRefObject } from 'react';

import { fetchDesignStamp, pinEngine } from '../../api/engines';
import type { Document } from '../../document/model';
import { Engine, EngineTrap } from '../../engine/engine';
import { Mirror } from '../../engine/mirror';
import { mayLoadHere } from '../checks/checksModel';

/** The design an engine reads for (ADR-0044 Rule 4): it boots with the version of each engine this design reads
 * with, and the first paste that reads with one pins it. */
export interface EngineFor {
  organisationId: string;
  designId: string;
}

/** What the server said to a pin after a read: `stale` when the design is served another version than the one the
 * paste was read with (an install raised what must be destroyed, or a Steward chose another), so the read must be
 * done again with what is served before anything is kept. */
export type PinVerdict = 'kept' | 'stale';

/** After `engine` read a paste for `platform`: pin the version it read with, when the design has no pin for that
 * engine yet or its pin is no longer served. Answers `stale` on the server's 409; any other failure is let go, since
 * the next paste asks again. */
export function pinAfterReading(engine: Engine, where: EngineFor, platform: string): Promise<PinVerdict> {
  const dict = engine.dictionaries.find((d) => d.platform === platform);
  if (dict == null || dict.floor === true || dict.engine == null || dict.version == null) return Promise.resolve('kept');
  const facts = engine.designEngines?.engines.find((e) => e.engine === dict.engine);
  if (facts == null || (facts.pinned === dict.version && facts.moved == null)) return Promise.resolve('kept');
  // One ask per engine at a time: a preview reads a paste twice.
  const pending = asking.get(engine) ?? new Map<string, Promise<PinVerdict>>();
  asking.set(engine, pending);
  const already = pending.get(dict.engine);
  if (already != null) return already;
  const version = dict.version;
  const ask = pinEngine(where.organisationId, where.designId, dict.engine, version, 'read')
    .then(
      (): PinVerdict => {
        facts.pinned = version;
        facts.moved = null;
        return 'kept';
      },
      (e: unknown): PinVerdict => ((e as { status?: unknown } | null)?.status === 409 ? 'stale' : 'kept'),
    )
    .finally(() => pending.delete(facts.engine));
  pending.set(dict.engine, ask);
  return ask;
}

const asking = new WeakMap<Engine, Map<string, Promise<PinVerdict>>>();
/** The pins asked since the last `settled`, per engine. */
const asked = new WeakMap<Engine, Promise<PinVerdict>[]>();

/** Wait for every pin asked since the last call: `stale` if any was refused as stale. */
export async function settled(engine: Engine): Promise<PinVerdict> {
  const list = asked.get(engine) ?? [];
  asked.set(engine, []);
  return (await Promise.all(list)).includes('stale') ? 'stale' : 'kept';
}

/** `onRead` for a design's engine: ask to pin, and remember the answer for `settled`. */
export function onReadFor(engine: Engine, where: EngineFor): (platform: string) => void {
  return (platform) => {
    const list = asked.get(engine) ?? [];
    list.push(pinAfterReading(engine, where, platform));
    asked.set(engine, list);
  };
}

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
  /** Before a paste: boot again if the server no longer serves what this engine loaded (`GET …/engines/stamp`). */
  ensureFresh: () => Promise<void>;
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
        if (where != null) engine.onRead = onReadFor(engine, where);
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

  const ensureFresh = useCallback(async () => {
    const where = whereRef.current;
    const booted = engineRef.current?.designEngines;
    if (where == null || booted == null) return;
    try {
      if ((await fetchDesignStamp(where.organisationId, where.designId)) !== booted.stamp) reboot();
    } catch {
      // The read goes on; a pin refused as stale still sends it round again (`readFresh`).
    }
  }, [reboot]);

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
    () => ({ mirrorRef, engineRef, mirrorLoadedDocRef, version, discardTrapped, ensureMirror, reboot, ensureFresh, loadInto, loadCostMs }),
    [version, discardTrapped, ensureMirror, reboot, ensureFresh, loadInto, loadCostMs],
  );
}

/** `useMirrorFor`'s `readFresh`, apart from React: check the stamp, read, wait for the pins the read asked, and on a
 * stale answer boot again and read once more. */
export async function readFreshWith<T>(
  deps: { ensureFresh: () => Promise<void>; mirror: () => Promise<Mirror>; engine: () => Engine | null; reboot: () => void },
  read: (mirror: Mirror) => T,
): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    await deps.ensureFresh();
    const out = read(await deps.mirror());
    const booted = deps.engine();
    const verdict = booted == null ? 'kept' : await settled(booted);
    if (verdict === 'kept' || attempt > 0) return out;
    deps.reboot();
  }
}

/** The engine for one document: `withMirror` boots and syncs before a use; `mirrorNow` returns what is booted
 * (synced first if stale, unless `load` is false), for Checks' standing run and gesture guard; `warm` gets ready. */
export function useMirrorFor(engine: DesignEngine, doc: Document | null) {
  const { ensureMirror, loadInto, loadCostMs, mirrorRef, mirrorLoadedDocRef } = engine;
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
  /** Read a paste (`read` calls the module) with what the server serves this design now: boot again first if that
   * changed, and once more if a pin the read asked for came back stale. Nothing a read made is kept until this
   * resolves, so a tab never keeps a paste read with dictionaries it is no longer served. */
  const { ensureFresh, reboot, engineRef } = engine;
  const readFresh = useCallback(
    <T,>(read: (mirror: Mirror) => T): Promise<T> => readFreshWith({ ensureFresh, mirror: withMirror, engine: () => engineRef.current, reboot }, read),
    [ensureFresh, withMirror, engineRef, reboot],
  );
  // Ready for what a selected device may ask next (the drawer, the inside stop): boots the engine and brings it
  // up to `doc`, unless that means loading a design whole that Checks' worker measured as dear. Then whatever
  // truly needs the design here pays that once, not the select.
  const warm = useCallback(async (): Promise<void> => {
    const mirror = await ensureMirror();
    if (doc != null && mirrorLoadedDocRef.current !== doc && mayLoadHere(mirror, doc, loadCostMs())) loadInto(mirror, doc);
  }, [ensureMirror, doc, loadInto, loadCostMs, mirrorLoadedDocRef]);
  return { withMirror, mirrorNow, readFresh, warm };
}
