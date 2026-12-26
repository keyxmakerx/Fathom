// The document loading, saving and editing machinery Racks and Inventory
// both need — ADR-0046 §2 ("one editor … one graph"):
// switching place must never reload the design or lose an
// unsaved change. Before this, `racks/RacksPlace.tsx` owned all of
// this itself; it is pulled out here, unchanged in behaviour, so a caller
// that mounts this hook ONCE — above wherever `RacksPlace`/`InventoryPlace`
// are chosen between (`components/design/DesignPlace.tsx`) — keeps the same
// `Document`, the same in-flight `SaveQueue`, and the same pending edits
// across a place switch, because the hook itself never unmounts: only the
// place component reading its return value does.
//
// `RacksPlace.tsx` still re-exports `canDrawFor`/`refusalFor` from here (its
// own file no longer defines them) so the two test files that import them
// from `'./RacksPlace'` (`RacksPlace.canDraw.test.ts`,
// `RacksPlace.edit.test.ts`) keep working unchanged.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { fetchCatalogue, fetchModel, type CatalogueModel } from '../../api/catalogue';
import { ApiRefusal } from '../../api/errors';
import type { DesignCapability } from '../../api/designs';
import { LiveFeed, postChange, postPointer, postPresence, type Person } from '../../api/live';
import { rememberNames } from '../collab/changesSince';
import type { Point, PointerInfo } from '../collab/pointers';
import { openDesign } from '../../api/payload';
import { applyEditorChange } from './applyChange';
import { CabledPortError } from '../../document/faceMarks';
import { writeChange } from '../../document/change';
import { namedRefusals, notSavedSentence } from '../../document/refused';
import { ConditionalSave } from './conditionalSave';
import { LiveEditing, type LiveMode, type LiveView, type Outcome, type RefusedReport } from './liveSession';
import type { EditorChange } from '../drawing';
import {
  AlreadyPlacedError,
  DuplicatePortLabelError,
  InvalidFixedToTargetError,
  InvalidPortRangeError,
  ModelMismatchError,
  NotAShelfError,
  PortRangeTooLargeError,
  RackOverlapError,
  RackRangeError,
  SketchOnCatalogueChassisError,
  ShelfResizeError,
  ShelfArrangeError,
  SlotTakenError,
} from '../../document/commands';
import { FieldValueError } from '../../document/edit';
import type { Document } from '../../document/model';
import { readPlain, writePlain } from '../../document/plain';
import { FixedSlotError, SlotAlreadyFittedError, UnknownSlotError } from '../../document/supplies';
import { CageTakenError, SlotTakenByCardError } from '../../document/cards';
import { SwapDoesNotFitError } from '../../document/swapModel';
import { getSession } from '../../state/sessionState';
import { SaveQueue } from '../racks/saveQueue';

/** The server's own wording where the failure was a refusal it sent
 * (`ApiRefusal`, `api/errors.ts`); this client's own honest statement where
 * it was not. Never a guess at which check failed. Moved from
 * `racks/RacksPlace.tsx` verbatim — `components/home/Home.tsx`'s own
 * `describeError` follows the same rule independently. */
export function describeError(error: unknown): string {
  if (error instanceof ApiRefusal) {
    return error.retryAfterSeconds != null
      ? `${error.message} Try again in ${error.retryAfterSeconds}s.`
      : error.message;
  }
  if (error instanceof Error) return error.message;
  return 'That request did not complete.';
}

/** ADR-0052 §5: "canDraw = capability !== 'read'." An unrecognised
 * capability fails OPEN to draw rather than silently losing every save —
 * moved from `racks/RacksPlace.tsx` verbatim. */
export function canDrawFor(capability: DesignCapability): boolean {
  return capability !== 'read';
}

/** A refused whole-design save that names items, said with their names; any other error as it was. `bytes` is
 * what was sent. */
export function saveRefusalFor(error: unknown, bytes: Uint8Array): unknown {
  if (!(error instanceof ApiRefusal) || error.refused === null) return error;
  return new ApiRefusal(error.status, notSavedSentence(namedRefusals(readPlain(bytes), error.refused)), null, error.refused);
}

export function refusalFor(error: unknown): { refused: string } | undefined {
  if (error instanceof FieldValueError) return { refused: error.message };
  if (error instanceof UnknownSlotError || error instanceof SlotAlreadyFittedError || error instanceof FixedSlotError) {
    return { refused: error.message };
  }
  if (
    error instanceof NotAShelfError ||
    error instanceof SlotTakenError ||
    error instanceof AlreadyPlacedError ||
    error instanceof InvalidFixedToTargetError ||
    error instanceof SketchOnCatalogueChassisError ||
    error instanceof InvalidPortRangeError ||
    error instanceof PortRangeTooLargeError ||
    error instanceof DuplicatePortLabelError ||
    error instanceof ModelMismatchError ||
    error instanceof ShelfResizeError ||
    error instanceof ShelfArrangeError
  ) {
    return { refused: error.message };
  }
  if (error instanceof SlotTakenByCardError || error instanceof CageTakenError) return { refused: error.message };
  if (error instanceof CabledPortError) return { refused: error.message };
  if (error instanceof RackRangeError || error instanceof RackOverlapError || error instanceof SwapDoesNotFitError) {
    return { refused: error.message };
  }
  if (error instanceof RangeError) return { refused: error.message };
  return undefined;
}

/** What the live connection has to say; the page shows it, `liveSession.ts` decides it. */
export interface LiveStatus {
  mode: LiveMode;
  /** The stream is up. */
  connected: boolean;
  /** The stream dropped and is being reopened. */
  reconnecting: boolean;
  /** Reconnecting has gone on for a while: what it keeps running into. */
  stuck?: string | null;
  pendingCount: number;
  note: string | null;
  overwrite: LiveView['overwrite'];
  merged: string | null;
  /** A refused restore's question (`liveSession.ts`). */
  ask?: string | null;
  self: Person | null;
  people: Person[];
}

const NO_LIVE: LiveStatus = { mode: 'connecting', connected: false, reconnecting: false, pendingCount: 0, note: null, overwrite: null, merged: null, self: null, people: [] };

export interface DesignSession {
  /** The open design, once both it and the catalogue have answered: `null` until then. Drawn before the
   * catalogue, every catalogued device drew as a sketch and then again at its real shape half a second
   * later, and its cables vanished for a frame in between (sign-off r160). */
  doc: Document | null;
  live: LiveStatus;
  /** Live editing: restore the value another person's change just replaced (an item's `id` from `live.overwrite`). */
  putMineBack: (id: string) => void;
  dismissOverwrite: () => void;
  dismissNote: () => void;
  /** Try the live connection again now (the offline strip's Retry). */
  retryNow: () => void;
  /** One sentence in the live notice's place (e.g. what an undo left alone). */
  tell: (sentence: string) => void;
  /** The view this person is in ("canvas" or "inventory") and what they have selected, for presence. */
  setPresence: (view: string, selected: string | null) => void;
  /** Where this person's pointer is on the canvas, in canvas coordinates; `null` when it left. Sent sparingly, and only while someone else is here. */
  setPointer: (point: Point | null) => void;
  /** Hears everyone else's pointer on the canvas. Returns how to stop listening. */
  subscribePointers: (listener: (pointers: PointerInfo[]) => void) => () => void;
  catalogue: CatalogueModel[];
  /** The open design's id, for per-design browser-local choices (the look). */
  designId?: string;
  /** The organisation it is in, for searches across its other designs (ADR-0079). */
  organisationId?: string;
  loadError: string | null;
  saveRefusal: string | null;
  canDraw: boolean;
  /** A folder's rule keeps this design's trail to people who can draw, and this person cannot (sign-off d49). */
  trailHidden: boolean;
  /** Writes `next` into local state and, for a drawable capability, queues
   * it for save (ADR-0052 §5: a reader's document never reaches the
   * `SaveQueue`). */
  applyDocChange: (next: Document) => void;
  /** As `applyDocChange`, but resolves once a save that carries `next` has landed (void) or has
   * been refused (`{ refused }`), so a caller can undo a promise it made on the strength of it. */
  applyAndConfirm: (next: Document, onRefused?: (report: RefusedReport) => void) => Promise<{ refused: string } | void>;
  /** The design as it is this instant, ahead of the next draw. */
  currentDoc: () => Document | null;
  /** As `applyDocChange`, for "Restore this version": one that cannot go whole is asked about first. */
  applyRestore: (next: Document) => void;
  /** The answer to `live.ask`: restore the rest, or cancel. */
  answerRestore: (rest: boolean) => void;
  /** ADR-0046 §2, "edited from either": the one `EditorChange` dispatcher
   * both places' `EditorFor` calls raise through `EditorActions.onEdit`. */
  handleEdit: (change: EditorChange) => { refused: string } | void;
  /** ADR-0054 §1's Reload: re-opens this design and adopts the version it
   * comes back at as a fresh base — the one place a server-told version is
   * ever adopted, because here the person themselves asked for it, unlike a
   * save refusal's own header, which nothing in this module ever reads for
   * that purpose. Wired to the Reload button `RacksPlace.tsx` and
   * `InventoryPlace.tsx` render in the save-refusal wash a 409 leaves
   * showing; it does not itself touch `doc` or `saveRefusal` before the
   * reopened design actually arrives, so nothing visible is
   * discarded until then. */
  reloadDesign: () => void;
}

/**
 * Fetches the catalogue and the open design once per (organisation, design)
 * pair, holds the `Document` this session edits, and turns every
 * `EditorChange` into a `document/edit.ts`/`document/commands.ts`/
 * `document/supplies.ts` call followed by a save through one `SaveQueue`.
 *
 * Call this ONCE, in a component both places are mounted beneath
 * (`DesignPlace.tsx`) — mounting it separately inside `RacksPlace` and
 * `InventoryPlace` would give each place its own `Document`/`SaveQueue`,
 * exactly the "switching place reloads or loses a change" failure
 * this exists to prevent.
 */
export function useDesignSession(organisationId: string, designId: string, capability: DesignCapability): DesignSession {
  const canDraw = canDrawFor(capability);

  const [doc, setDoc] = useState<Document | null>(null);
  const [catalogue, setCatalogue] = useState<CatalogueModel[]>([]);
  // The catalogue is the same for every design, so it is kept when another design opens.
  const [catalogueReady, setCatalogueReady] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveRefusal, setSaveRefusal] = useState<string | null>(null);
  const [trailHidden, setTrailHidden] = useState(false);
  const [live, setLive] = useState<LiveStatus>(NO_LIVE);
  const liveRef = useRef<LiveEditing | null>(null);
  const viewRef = useRef<{ view: string; selected: string | null } | null>(null);
  const pointerListeners = useRef(new Set<(pointers: PointerInfo[]) => void>());

  // ADR-0054 §1: the base a save is conditioned on, held here rather than in
  // state — it moves on every save that lands, which a document mid-drawing
  // does often, and nothing in this hook needs to re-render off that move by
  // itself (only `saveRefusal`, set separately below on a refusal, does).
  // `null` exactly when no design has finished opening yet, the one state a
  // queued save arriving too early (it cannot: `applyDocChange` needs a
  // `doc`, which is set in the same place this is) would otherwise have
  // nothing valid to send.
  const conditionalSaveRef = useRef<ConditionalSave | null>(null);
  const cancelledRef = useRef(false);

  const load = useCallback(() => {
    cancelledRef.current = false;
    setLoadError(null);

    fetchCatalogue()
      .then((list) => Promise.all(list.map((entry) => fetchModel(entry.vendor, entry.model))))
      .then((models) => {
        if (cancelledRef.current) return;
        setCatalogue(models);
        setCatalogueReady(true);
      })
      .catch((error: unknown) => {
        if (!cancelledRef.current) setLoadError(describeError(error));
      });

    openDesign(organisationId, designId)
      .then((opened) => {
        if (cancelledRef.current) return;
        // The one place a server-told version is ever adopted: reopening is
        // always the person's own asking (the initial open, or Reload after
        // a conflict), never a reaction to a refusal's own header.
        conditionalSaveRef.current = new ConditionalSave(opened.version);
        setTrailHidden(opened.trailHidden);
        const opened0 = readPlain(opened.bytes);
        setSaveRefusal(null);
        liveRef.current?.dispose();
        const session = new LiveEditing(
          {
            me: getSession()?.accountId,
            canDraw,
            reopen: async () => {
              const again = await openDesign(organisationId, designId);
              return { doc: readPlain(again.bytes), version: again.version };
            },
            post: (change, after) => postChange(organisationId, designId, writeChange(change), after),
            postView: (body) => postPresence(organisationId, designId, body),
            postPointer: (point) => postPointer(organisationId, designId, point),
            onPointers: (list) => pointerListeners.current.forEach((fn) => fn(list)),
            onPerson: (person) => rememberNames(getSession()?.accountId ?? null, designId, [person]),
            makeFeed: (since, events, view) => new LiveFeed({ organisationId, designId, since, events, view }),
            save: (next, done) => {
              if (done) waitersRef.current.push(done);
              saveQueueRef.current?.push(writePlain(next));
            },
            onView: (v) => {
              if (cancelledRef.current) return;
              setDoc(v.doc);
              setLive({ mode: v.mode, connected: v.connected, reconnecting: v.reconnecting, stuck: v.stuck, pendingCount: v.pendingCount, note: v.note, overwrite: v.overwrite, merged: v.merged, ask: v.ask, self: v.self, people: v.people });
            },
          },
          opened0,
          opened.version,
        );
        liveRef.current = session;
        setDoc(opened0);
        session.start();
        if (viewRef.current !== null) session.setPresence(viewRef.current.view, viewRef.current.selected);
      })
      .catch((error: unknown) => {
        if (!cancelledRef.current) setLoadError(describeError(error));
      });
  }, [organisationId, designId]);

  useEffect(() => {
    setDoc(null);
    setSaveRefusal(null);
    setLive(NO_LIVE);
    conditionalSaveRef.current = null;
    load();
    return () => {
      cancelledRef.current = true;
      liveRef.current?.dispose();
      liveRef.current = null;
    };
  }, [load]);

  /** ADR-0054 §1's Reload — see the `DesignSession.reloadDesign` doc. */
  const reloadDesign = useCallback(() => {
    const session = liveRef.current;
    if (session != null && session.currentMode !== 'legacy') session.reload();
    else load();
  }, [load]);

  // Callers waiting on the next save to start: it carries everything they applied before it began.
  const waitersRef = useRef<Array<(error: unknown) => void>>([]);
  // Closing the tab with changes the server has not confirmed loses them: they are never kept in browser storage.
  const pendingCount = live.pendingCount;
  useEffect(() => {
    if (pendingCount === 0) return undefined;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = '';
    };
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  }, [pendingCount]);

  const saveQueue = useMemo(
    () =>
      new SaveQueue<Uint8Array>(
        (bytes) => {
          const mine = waitersRef.current.splice(0);
          const conditionalSave = conditionalSaveRef.current;
          if (conditionalSave == null) {
            mine.forEach((w) => w(new Error('save queued before the design finished opening')));
            // Cannot happen through `applyDocChange` (it requires `doc`,
            // which is set in the same step as `conditionalSaveRef`), but a
            // typed `Promise.reject` here is still an honest answer rather
            // than a throw the `SaveQueue` was not built to catch
            // synchronously.
            return Promise.reject(new Error('save queued before the design finished opening'));
          }
          // ADR-0054 §1: this is the one call site that ever appends
          // `?base=` — `conditionalSave.save` reads and moves the base
          // itself; this hook never touches it directly.
          return conditionalSave.save(organisationId, designId, bytes).then(
            () => {
              setSaveRefusal(null);
              mine.forEach((w) => w(null));
            },
            (error: unknown) => {
              const said = saveRefusalFor(error, bytes);
              mine.forEach((w) => w(said));
              throw said;
            },
          );
        },
        (error: unknown) => setSaveRefusal(describeError(error)),
      ),
    [organisationId, designId],
  );

  const saveQueueRef = useRef(saveQueue);
  saveQueueRef.current = saveQueue;

  const applyDocChange = useCallback(
    (next: Document) => {
      const session = liveRef.current;
      if (session != null) {
        session.edit(next);
        return;
      }
      setDoc(next);
      if (!canDraw) return;
      saveQueue.push(writePlain(next));
    },
    [saveQueue, canDraw],
  );

  const applyAndConfirm = useCallback(
    (next: Document, onRefused?: (report: RefusedReport) => void): Promise<Outcome> => {
      if (!canDraw) return Promise.resolve({ refused: 'You can only read this design.' });
      const session = liveRef.current;
      if (session != null && session.currentMode !== 'legacy') return session.confirm(next, onRefused);
      return new Promise((resolve) => {
        waitersRef.current.push((error) => resolve(error == null ? undefined : { refused: describeError(error) }));
        applyDocChange(next);
      });
    },
    [applyDocChange, canDraw],
  );
  const currentDoc = useCallback(() => liveRef.current?.doc ?? null, []);
  const applyRestore = useCallback(
    (next: Document) => {
      const session = liveRef.current;
      if (session != null) session.edit(next, true);
      else applyDocChange(next);
    },
    [applyDocChange],
  );
  const answerRestore = useCallback((rest: boolean) => liveRef.current?.answerRestore(rest), []);
  const putMineBack = useCallback((id: string) => liveRef.current?.putBack(id), []);
  const dismissOverwrite = useCallback(() => liveRef.current?.dismissOverwrite(), []);
  const dismissNote = useCallback(() => liveRef.current?.dismissNote(), []);
  const retryNow = useCallback(() => liveRef.current?.retryNow(), []);
  const tell = useCallback((sentence: string) => liveRef.current?.tell(sentence), []);
  const setPresence = useCallback((view: string, selected: string | null) => {
    viewRef.current = { view, selected };
    liveRef.current?.setPresence(view, selected);
  }, []);
  const setPointer = useCallback((point: Point | null) => liveRef.current?.setPointer(point), []);
  const subscribePointers = useCallback((listener: (pointers: PointerInfo[]) => void) => {
    pointerListeners.current.add(listener);
    return () => void pointerListeners.current.delete(listener);
  }, []);

  const handleEdit = useCallback(
    (change: EditorChange): { refused: string } | void => {
      if (doc == null) return;
      // ADR-0053 §3: every command dispatched here is stamped with the
      // signed-in account's ulid, so its provenance records and tombstones
      // name who really made the change rather than `document/model.ts`'s
      // `LOCAL_ACTOR` read-side sentinel. `useDesignSession` mounts only
      // beneath a signed-in `App` (`App.tsx` renders `DesignPlace` only once
      // `session` is set), so `accountId` is absent only in the moment
      // between an expired session and the shell noticing — `opts.actor`
      // being `undefined` then falls back to each command's own default.
      const accountId = getSession()?.accountId;
      const opts = accountId !== undefined ? { actor: accountId } : undefined;
      // Set by `'duplicate-device'`, `'rack-close-gaps'` and `'rack-copy'` — a `{ refused }`-shaped NOTICE,
      // not a refusal (`contract.ts`'s `EditorActions.onEdit`).
      let placementNotice: string | undefined;
      try {
        const applied = applyEditorChange(doc, change, catalogue, opts);
        const next = applied.doc;
        placementNotice = applied.notice;
        // Closing gaps in a rack with none changes nothing, and nothing is saved.
        if (next !== doc) applyDocChange(next);
        if (placementNotice !== undefined) return { refused: placementNotice };
      } catch (e) {
        return refusalFor(e);
      }
    },
    [doc, catalogue, applyDocChange],
  );

  return {
    doc: catalogueReady ? doc : null,
    designId,
    organisationId,
    live,
    putMineBack,
    dismissOverwrite,
    dismissNote,
    retryNow,
    tell,
    setPresence,
    setPointer,
    subscribePointers,
    catalogue,
    loadError,
    saveRefusal,
    canDraw,
    trailHidden,
    applyDocChange,
    applyAndConfirm,
    currentDoc,
    applyRestore,
    answerRestore,
    handleEdit,
    reloadDesign,
  };
}
