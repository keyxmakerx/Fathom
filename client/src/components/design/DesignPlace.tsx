import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';

import type { FilterLit } from '../inventory/FilterOnCanvas';
import type { DesignCapability } from '../../api/designs';
import { addNote, notesOf as notesOfDoc, removeNote, type NoteHow } from '../../document/notes';
import { fieldForOwner, fieldsOf as fieldsOfDoc, setFieldValue, type FieldType } from '../../document/fields';
import { useFieldDefinitions } from './useFieldDefinitions';
import { asString, fieldValue, findNode, isNodeOfKind, type Document } from '../../document/model';
import { oldFieldText } from '../ai/oldFieldText';
import { WorkPlaceContext, type WorkPlace } from '../work/WorkFields';
import { WorkPage } from '../work/WorkPage';
import type { WorkAnswer } from '../../api/work';
import { saveLook } from '../drawing/look';
import { saveSheet } from '../inventory/sheetPref';
import { Shell } from '../Shell';
import { ElementHistoryContext } from '../drawing/HistoryList';
import { listTags, renameTag, tagObject, tagsOf as tagsOfDoc, untagObject, withOrganisationTags } from '../../document/tags';
import { useOrganisationTags } from '../useOrganisationTags';
import { pressAgainSentence, skippedSentence } from '../../document/liveDoc';
import { whoWord } from '../collab/changesSince';
import { notOffered, refusedSentence } from './undoWords';
import { UndoConflictError, putBack, redo as redoBatch, redoSkipping, stepsWithout, undo as undoBatch, undoSkipping, undoSteps } from '../../document/undo';
import type { TrailShow } from '../racks/trailFilter';
import { describeRestore, outlineSelectors } from '../../document/historyDiff';
import { restoreTo } from '../../document/restore';
import { viewOf } from '../../document/view';
import { Engine } from '../../engine/engine';
import { refusalSentence } from '../../engine/mirror';
import { buildCsv } from '../../print/csv';
import { AiIdeasPanel, aiIdeasTab, useAiIdeas } from '../ai/AiIdeas';
import { FoundPanel, foundTab, waitingCount } from '../found/FoundPanel';
import { dotsByChassis } from '../found/status';
import { StatusDotsContext, useFound, useStatus } from '../found/useFound';
import { AiPreviewContext, createAiPreviewStore, drawnPreview } from '../ai/aiPreview';
import { decideIdea, fetchIdeaChange, type AiIdea } from '../../api/ai';
import { readChange, type Change } from '../../document/change';
import type { IdeaForPlan } from '../../document/plans';
import { buildCanon } from '../checks/checksModel';
import { nameOf as planNameOf } from '../plans/plansModel';
import { buildCableScheduleRows, cableScheduleHeaderRow, CABLE_SCHEDULE_WIDTHS } from '../../print/cableSchedule';
import { buildCutSheet } from '../../print/cutSheet';
import { cutSheetTableRows } from '../../print/cutSheetTable';
import { buildInventorySheet, type InventoryPrintable } from '../../print/inventoryTable';
import { PrintPanel } from '../../print/PrintPanel';
import { SharePanel } from '../../share/SharePanel';
import { PrintPreview } from '../../print/PrintPreview';
import { buildPrintJob, type PrintJob, type PrintOptions, type PrintSection } from '../../print/printJob';
import { captureViewPng, downloadDataUrl } from '../../print/viewImage';
import { buildXlsx } from '../../print/xlsx';
import { getSession } from '../../state/sessionState';
import { withWhere } from '../../state/whereHistory';
import { rememberOwnName } from '../../ownName';
import type { Selection } from '../drawing';
import { DocsOverlay } from '../docs/DocsOverlay';
import { DocsContext, useDocsApi } from '../docs/useDocsApi';
import { fetchHistory } from '../../api/history';
import { openDesign } from '../../api/payload';
import { readPlain } from '../../document/plain';
import { HistoryPanel, whenLabel } from '../history/HistoryPanel';
import { useHistory } from '../history/useHistory';
import { FirmwareContext } from '../firmware/context';
import { useFirmwareApi } from '../firmware/useFirmware';
import type { UpgradeTemplate } from '../firmware/upgradePlan';
import { modelKey } from '../firmware/rows';
import { EMPTY_STATE, carryInto, formatHash, parseHash } from '../inventory/listState';
import { InventoryPlace } from '../inventory/InventoryPlace';
import { CameFromContext, useCameFromAccess } from '../purchases/CameFrom';
import { placeRequestFor, placeTaken } from '../purchases/placeRequest';
import { PutBackNotice, usePutBackOffer } from '../purchases/PutBackNotice';
import { PasteGateBoundary } from '../paste/PasteGateBoundary';
import { RacksPlace } from '../racks/RacksPlace';
import { useDesignEngine } from './useDesignEngine';
import { Trail } from '../racks/Trail';
import { useGhostRef } from '../shell/ghost';
import type { PaletteAction } from '../shell/palette';
import { PaletteRegistryContext, createPaletteRegistry } from '../shell/paletteRegistry';
import { AboutSheet } from '../about/AboutSheet';
import { ReadingEnginesSheet } from '../engines/ReadingEnginesSheet';
import { ShortcutsSheet } from '../shell/ShortcutsSheet';
import { EDITS_OFF } from '../shell/hintWords';
import { isTypingTarget, matches, shortcutText } from '../shell/shortcuts';
import { createThingsFinder } from '../shell/thingsSearch';
import { applyTheme, getStoredTheme } from '../../theme';
import type { Place, ShellProps } from '../shell/types';
import { CollabContext, type CollabApi } from '../collab/CollabContext';
import { useChangesSince } from '../collab/useChangesSince';
import { ChangeToast } from './ChangeToast';
import { LiveNotices, announcement, hasLiveNotices } from './LiveNotices';
import { presenceViewOf } from './liveSession';
import { recordDesignOpen, recordDeviceOpen } from '../home/recent';
import { canStageFirmwareFor } from '../home/capabilities';
import { loadResume, patchResume } from './resume';
import { describeError, useDesignSession } from './useDesignSession';
import { LearnContext } from '../learn/context';
import { LearnOverlay } from '../learn/LearnOverlay';
import { useLearnApi } from '../learn/useLearnApi';
import { LessonPanel, type LessonTraceAsk, type WalkControls } from '../lessons/LessonPanel';
import { fromDesignLesson, lesson as lessonById, loadRuns, runForDesign, saveRun, type LessonRun } from '../lessons/lessonModel';
import { LessonBuilder, type PublishedLesson } from '../lessons/LessonBuilder';
import { publishedCopy, publishedLesson } from '../../document/lessons';
import { createDesign, renameDesign } from '../../api/designs';
import { writePlain } from '../../document/plain';
import type { SideTab } from '../shell/sideSlot';
import { VaultPlaceContext, type VaultPlace } from '../vault/useVault';
import { ReadingContext, useReadSettings, type ReadingPlace } from '../reading/store';
import { usePhone } from '../phone/usePhone';
import { PhoneTabs } from '../phone/PhoneTabs';
import { downloadBytes } from '../../print/download';
import { ScanSheet } from '../phone/ScanSheet';
import { VerifyOffer } from '../verify/VerifyOffer';
import { VerifySheet } from '../verify/VerifySheet';
import { offerFor, offerForCloset, useVerify } from '../verify/useVerify';
import { canvasSelectionOf, parseScannedText, scanHash, spareHash, type ScanTarget } from '../phone/scan';
import { CloseButton } from '../ui/NavButtons';

export interface DesignPlaceProps extends Omit<ShellProps, 'editor' | 'rail' | 'children' | 'place'> {
  place: Place;
  organisationId: string;
  /** The organisation's display name, for the vault's Emergency Kit and recovery sheet. */
  organisationName?: string;
  designId: string;
  capability: DesignCapability;
  /** The design's scope: what the Share panel shares. */
  scopeId: string;
  onZoomChange: (zoom: number) => void;
  /** A device to open on arrival (Home's Recent row). */
  openDevice?: string;
  /** A scanned label's node to open once the design has loaded (ADR-0075); a fresh object each time. */
  scanRequest?: { designId: string; nodeId: string; /** A door label: `nodeId` is the Room on the floor plan, and this design is the closet it names. */ door?: boolean } | null;
  /** A label scanned in here that belongs to another design: the app opens that one. */
  onOpenScan?: (target: ScanTarget) => void;
  /** Open a purchase on Home (ADR-0111): from "Came from", and after putting units in. */
  onOpenPurchase?: (purchase: string) => void;
  /** Start a purchase on Home for models short of the level kept (ADR-0111). */
  onStartOrder?: (lines: { model: string; quantity: number }[]) => void;
}

/**
 * The parent Racks and Inventory share.
 * `useDesignSession` is called exactly ONCE here, above the `if` that picks
 * which of the two place components actually renders: switching `place`
 * only ever swaps which of `RacksPlace`/`InventoryPlace` is mounted, never
 * remounts `DesignPlace` itself, so the `Document`, the catalogue and the
 * in-flight `SaveQueue` all survive the switch untouched — nothing reloads,
 * and a change queued the moment before someone clicked "Inventory" still
 * goes out.
 *
 * Also holds the one thing "Show on rack"/"Open in inventory"
 * needs to cross the switch: `focus`, the
 * `Selection` Racks should open already showing. Each call gets a fresh
 * object (a new `{ kind, id }` literal) so `RacksPlace`'s own edge-triggered
 * effect can tell "asked again" from "the same selection, unchanged" by
 * identity, the same shape `Drawing.tsx`'s own camera moves already use.
 */
/** ADR-0053 §4: "sealed when present in the last version opened or saved,
 * pending otherwise." `useDesignSession` (off limits this session) exposes
 * no save-completion signal of its own — only `saveRefusal`, which clears
 * on success but says nothing about WHICH save that was for — so this is an
 * honest approximation from what IS observable here: the document just
 * loaded is sealed immediately (it came straight from the server); after
 * that, a document that has not changed again for `SEAL_SETTLE_MS` with no
 * refusal showing is presumed to have made a full round trip. A further
 * local edit inside that window simply restarts the wait for its own,
 * later snapshot — never marks the earlier one sealed early. */
const SEAL_SETTLE_MS = 1_500;
/** Before a design is open, or with nobody signed in: nothing to undo or redo. */
const NO_STEPS: ReturnType<typeof undoSteps> = { undo: [], redo: [] };
const NONE_SET_ASIDE: ReadonlySet<string> = new Set();

/** What a failed undo or redo says in the trail. A refusal says who and what stood in the way, then what pressing
 * again does when a step stands behind the refused one. Any other failure says itself. */
function failureSaid(doc: Document, error: unknown, press: 'undo' | 'redo', more: boolean, nameOf: (account: string) => string): string {
  if (error instanceof UndoConflictError) return [refusedSentence(doc, error.conflict, press, nameOf), pressAgainSentence(press, more)].filter(Boolean).join(' ');
  return error instanceof Error ? error.message : `That ${press} did not complete.`;
}

export function DesignPlace(props: DesignPlaceProps) {
  const { organisationId, organisationName = '', designId, capability, scopeId, onZoomChange, onPlaceChange, openDevice, scanRequest, onOpenScan, onOpenPurchase, onStartOrder, ...shellProps } = props;
  const session = useDesignSession(organisationId, designId, capability);
  // ADR-0091 as built: one checks engine for the design, shared by the Canvas and Inventory places so every view has Checks.
  const designEngine = useDesignEngine({ organisationId, designId });
  const [focus, setFocus] = useState<Selection | null>(null);
  // Selecting a thing from outside the drawing (stepping through what changed) without opening it.
  const [selectRequest, setSelectRequest] = useState<{ selection: Selection } | null>(null);
  const [issueRequest, setIssueRequest] = useState<{ id: string } | null>(null);
  // A relational filter Inventory sent to the canvas (d48); kept until its chip's ✕ clears it.
  const [filterLit, setFilterLit] = useState<FilterLit | null>(null);
  // Firmware asks that the canvas must carry out (it holds the plans): a fresh object per ask.
  const [upgradeRequest, setUpgradeRequest] = useState<{ template: UpgradeTemplate } | null>(null);
  const [planRequest, setPlanRequest] = useState<{ id: string } | null>(null);
  const [ideaPlanRequest, setIdeaPlanRequest] = useState<{ idea: IdeaForPlan; onPlanned: () => void } | null>(null);

  const accountId = getSession()?.accountId ?? null;
  const accountAddress = getSession()?.address ?? null;

  // Purchases, as this design's pages need it (ADR-0111): "Came from", and putting units back.
  const purchaseAccess = useCameFromAccess(organisationId, designId, onOpenPurchase, onStartOrder);
  const putBackOffer = usePutBackOffer(purchaseAccess);
  // Units chosen on a slip, held until the sort panel showing them closes. Leaving the design drops them.
  const [placeRequest, setPlaceRequest] = useState(() => placeRequestFor(designId));
  useEffect(() => placeTaken(), []);
  const placeRequestDone = useCallback(() => setPlaceRequest(null), []);

  // Home's Recent row remembers which designs this person opened, and opens a recent device on arrival.
  useEffect(() => {
    recordDesignOpen(accountId, organisationId, designId);
  }, [accountId, organisationId, designId]);
  // Sign-off r60: the design reopens on the place it was left on (this browser only).
  const placeHere = props.place;
  useEffect(() => {
    patchResume(accountId, designId, { place: placeHere });
  }, [accountId, designId, placeHere]);
  const openedDevice = useRef(false);
  const arrivedDoc = session.doc;
  useEffect(() => {
    if (openDevice == null || openedDevice.current || arrivedDoc == null) return;
    openedDevice.current = true;
    if (findNode(arrivedDoc, openDevice) != null) setFocus({ kind: 'chassis', id: openDevice });
  }, [openDevice, arrivedDoc]);
  const noteDeviceOpened = useCallback(
    (chassisId: string, name: string) => recordDeviceOpen(accountId, organisationId, designId, chassisId, name),
    [accountId, organisationId, designId],
  );

  // ------------------------------------------------------------------
  // Print. `activeRackId` is RacksPlace's own report of what the current
  // selection resolves to; `null` when there is none, which the panel reads as "no active rack".
  const [activeRackId, setActiveRackId] = useState<string | null>(null);
  const [shownCableIds, setShownCableIds] = useState<ReadonlySet<string> | null>(null);
  const [printMode, setPrintMode] = useState<'closed' | 'panel' | 'preview'>('closed');
  const [printJob, setPrintJob] = useState<PrintJob | null>(null);
  // The Inventory table as shown, kept by ref: it changes with every edit and only the pack reads it.
  const inventoryPrintRef = useRef<InventoryPrintable | null>(null);
  const setInventoryPrintable = useCallback((p: InventoryPrintable | null) => {
    inventoryPrintRef.current = p;
  }, []);
  const [sharing, setSharing] = useState(false);

  // History beside the canvas: a picked save is shown read-only with what it changed outlined.
  const [historyOpen, setHistoryOpen] = useState(false);
  const history = useHistory(organisationId, designId, historyOpen, session.doc?.batches.length ?? 0, session.doc ?? null);
  const aiIdeas = useAiIdeas(organisationId, designId);
  const [aiIdeasOpen, setAiIdeasOpen] = useState(false);
  const ideasSheetRef = useGhostRef<HTMLDivElement>();
  // An AI idea's proposed change shown on the canvas before anyone accepts it.
  const aiPreview = useMemo(createAiPreviewStore, []);
  const aiPreviewDoc = useSyncExternalStore(aiPreview.subscribe, () => aiPreview.get().doc, () => aiPreview.get().doc);
  // The change accepting the shown idea would write, built by the server, so what it adds is drawn where it goes.
  const [ideaChange, setIdeaChange] = useState<{ idea: AiIdea; change: Change } | null>(null);
  useEffect(() => {
    if (ideaChange == null || session.doc == null || aiPreview.get().ideaId !== ideaChange.idea.id) return;
    aiPreview.show(ideaChange.idea, drawnPreview(session.doc, ideaChange.idea, ideaChange.change));
  }, [aiPreview, ideaChange, session.doc]);
  const pickedSave = historyOpen ? history.picked : null;
  const outlineKey = pickedSave != null ? pickedSave.outline.join('\n') : '';
  useEffect(() => {
    if (outlineKey === '') return undefined;
    const selector = outlineSelectors(outlineKey.split('\n')).join(',');
    // Only touch an element that lacks the class, so the observer never loops on its own edit.
    const apply = () =>
      document.querySelectorAll(selector).forEach((el) => {
        if (!el.classList.contains('history-changed')) el.classList.add('history-changed');
      });
    apply();
    const observer = new MutationObserver(apply); // nodes mount lazily and React Flow rewrites classes on selection
    observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] });
    return () => {
      observer.disconnect();
      document.querySelectorAll('.history-changed').forEach((el) => el.classList.remove('history-changed'));
    };
  }, [outlineKey]);

  // A design has no name of its own — the deepest scope stands in; the path is what sits between the organisation and it, never repeating either end.
  const designLabel = shellProps.path[shellProps.path.length - 1]?.label ?? '';
  const pathLabel = shellProps.path
    .slice(1, -1)
    .map((p) => p.label)
    .join(' › ');

  const openPrintPanel = useCallback(() => {
    if (session.doc == null) return;
    setPrintMode('panel');
  }, [session.doc]);

  const closePrint = useCallback(() => {
    setPrintMode('closed');
    setPrintJob(null);
  }, []);

  // Ctrl+P: left alone in a text field, opens the panel otherwise. The
  // panel and the preview each carry their own Ctrl+P once open.
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 'p') return;
      const target = event.target as HTMLElement | null;
      const inField = !!target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
      if (inField) return;
      if (printMode !== 'closed') return; // the panel or the preview already owns this key
      event.preventDefault();
      openPrintPanel();
    }
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, [printMode, openPrintPanel]);

  // "?" opens the list of keyboard shortcuts, anywhere but in a field.
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  // r135: "About" in Ctrl K opens the same sheet as the account menu's row.
  const [aboutOpen, setAboutOpen] = useState(false);
  const [enginesOpen, setEnginesOpen] = useState(false);
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (!matches(event, 'shortcuts') || isTypingTarget(event.target)) return;
      event.preventDefault();
      setShortcutsOpen((open) => !open);
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, []);

  // The whole pack for the ticked rows, built from the document as it is now.
  // `viewPng` is the canvas picture; `''` means "count it, don't draw it".
  const buildPackJob = useCallback(
    (sections: ReadonlySet<PrintSection>, options: PrintOptions, viewPng: string | null): PrintJob => {
      const doc = session.doc!;
      const view = viewOf(doc, session.catalogue);
      const allRacks = view.rows.flatMap((row) => row.racks);
      const racks = options.rackScope === 'active' && activeRackId != null ? allRacks.filter((r) => r.id === activeRackId) : allRacks;
      const cableRows = sections.has('cables')
        ? buildCableScheduleRows(doc, view).filter((r) => options.cables !== 'screen' || shownCableIds == null || shownCableIds.has(r.key ?? ''))
        : [];
      const inventory = sections.has('inventory') ? inventoryPrintRef.current : null;
      return buildPrintJob({
        sections,
        racks,
        cables: view.cables,
        shownCableIds,
        cutSheetDevices: sections.has('ports') ? buildCutSheet(doc, view) : [],
        extra: {
          inventory: inventory == null ? [] : [buildInventorySheet(inventory, options.hideSensitive)],
          view: viewPng == null ? [] : [{ kind: 'image', section: 'view', dataUrl: viewPng, heading: { title: `This view · ${designLabel}`, detail: 'the canvas as drawn' } }],
          cables: [
            {
              kind: 'table',
              section: 'cables',
              widths: CABLE_SCHEDULE_WIDTHS,
              columnHeader: cableScheduleHeaderRow(),
              bodyRows: cableRows,
              heading: { title: 'Cable schedule', detail: `${cableRows.length} cable${cableRows.length === 1 ? '' : 's'} · by label` },
            },
          ],
        },
        options,
        meta: { designName: designLabel, path: pathLabel, printedBy: accountAddress ?? '', printedAt: new Date() },
      });
    },
    [session.doc, session.catalogue, activeRackId, shownCableIds, designLabel, pathLabel, accountAddress],
  );

  const showPreview = useCallback((job: PrintJob) => {
    setPrintJob(job);
    setPrintMode('preview');
  }, []);

  const downloadCutSheet = useCallback(
    (format: 'xlsx' | 'csv') => {
      const doc = session.doc;
      if (doc == null) return;
      const view = viewOf(doc, session.catalogue);
      const devices = buildCutSheet(doc, view);
      const rows = cutSheetTableRows(devices);
      if (format === 'csv') {
        downloadBytes('cut-sheet.csv', buildCsv(rows.map((r) => r.cells)), 'text/csv;charset=utf-8');
      } else {
        downloadBytes(
          'cut-sheet.xlsx',
          buildXlsx('Cut sheet', rows.map((r) => r.cells.map((text) => ({ text, bold: r.bold })))),
          'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
        );
      }
    },
    [session.doc, session.catalogue],
  );

  // ------------------------------------------------------------------
  // ADR-0053 §4 — the Trail's own "sealed or pending," approximated per the
  // note above. Reset whenever the open design changes (a fresh
  // `DesignPlace` instance per (organisationId, designId) — `App.tsx` never
  // reuses one across designs — so this only ever needs to reset when the
  // session's own `doc` identity moves from one design's document to
  // another's, which loading always does).
  const [sealedBatchIds, setSealedBatchIds] = useState<ReadonlySet<string>>(() => new Set());
  const openedOnceRef = useRef(false);
  const lastDocRef = useRef<typeof session.doc>(null);
  useEffect(() => {
    const doc = session.doc;
    if (doc == null) {
      openedOnceRef.current = false;
      lastDocRef.current = null;
      setSealedBatchIds(new Set());
      return undefined;
    }
    lastDocRef.current = doc;
    if (!openedOnceRef.current) {
      openedOnceRef.current = true;
      setSealedBatchIds(new Set(doc.batches.map((b) => b.id)));
      return undefined;
    }
    if (session.saveRefusal != null) return undefined; // stays pending while refused
    const timer = setTimeout(() => {
      if (lastDocRef.current === doc) setSealedBatchIds(new Set(doc.batches.map((b) => b.id)));
    }, SEAL_SETTLE_MS);
    return () => clearTimeout(timer);
  }, [session.doc, session.saveRefusal]);

  // ------------------------------------------------------------------
  // ADR-0053 §1/§3 — undo/redo, live off `undoSteps`, computed here (above
  // where Racks and Inventory are chosen between) so the bar's Undo/Redo
  // chips work the same in either place — ADR-0046 §2's "one editor"
  // extended to one undo. Undo takes the first of its steps and Redo the
  // first of its own, so each press goes one change further. A step a press could take nothing of back is set
  // aside (`stepsWithout`): someone else has changed all of it since, or it was refused. The press says why, and
  // the next one goes on to the step behind it instead of trying the same one for ever.
  const doc = session.doc;
  const [setAside, setSetAside] = useState<ReadonlySet<string>>(NONE_SET_ASIDE);
  const putAside = useCallback((batchId: string) => setSetAside((was) => new Set(was).add(batchId)), []);
  const steps = useMemo(() => (doc != null && accountId != null ? stepsWithout(undoSteps(doc, accountId), setAside) : NO_STEPS), [doc, accountId, setAside]);
  const undoCandidates = steps.undo;
  const redoCandidate = steps.redo[0];
  const [undoRefusal, setUndoRefusal] = useState<string | null>(null);
  // The trail starts folded; a refused undo or redo opens it so the refusal is seen.
  const [trailOpen, setTrailOpen] = useState(() => loadResume(accountId, designId).tab === 'trail');
  // What the last press of Undo or Redo said in the live note. A press with nothing to say puts that note away
  // if it is still showing: it spoke of the press before, and of what this one has now done.
  const pressSaidRef = useRef<string | null>(null);
  // Whoever changed it since, as every history writes them: a name, or "a colleague".
  const personName = useCallback((account: string) => whoWord(account, accountId, designId), [accountId, designId]);
  const sayOfPress = useCallback(
    (sentence: string | null) => {
      if (sentence != null) session.tell(sentence);
      else if (pressSaidRef.current != null && session.live.note === pressSaidRef.current) session.dismissNote();
      pressSaidRef.current = sentence;
    },
    [session],
  );

  // A refusal is said in the Trail, which the refusal opens. With the list of saves open that would take the panel
  // from it, so the refusal is said in the live note instead and the list stays.
  const refusalSeen = useCallback(
    (sentence: string) => {
      if (historyOpen) {
        sayOfPress(sentence);
        return;
      }
      setTrailOpen(true);
      sayOfPress(null);
    },
    [historyOpen, sayOfPress],
  );

  const handleUndo = useCallback(() => {
    if (!session.canDraw) return; // ADR-0052 §5: a reader undoes nothing, even via a stray Ctrl+Z
    if (doc == null || accountId == null) return;
    const target = undoCandidates[0];
    if (target == null) return;
    const more = undoCandidates.length > 1;
    try {
      if (session.live.mode !== 'legacy') {
        // Live: a field another person has changed since is left alone, and said so.
        const r = undoSkipping(doc, target.id, { actor: accountId, now: Date.now() });
        if (r.doc !== doc) session.applyDocChange(r.doc);
        else putAside(target.id);
        sayOfPress(r.skipped.length > 0 ? skippedSentence(r.skipped, r.doc === doc, 'undo', more, personName) : null);
      } else {
        session.applyDocChange(undoBatch(doc, target.id, { actor: accountId, now: Date.now() }));
      }
      setUndoRefusal(null);
      putBackOffer.undone(doc, target.id);
    } catch (error) {
      // A refused step is set aside, so the next press goes on. Any other failure may pass, and the step stays.
      const said = failureSaid(doc, error, 'undo', more, personName);
      setUndoRefusal(said);
      refusalSeen(said);
      if (error instanceof UndoConflictError) putAside(target.id);
    }
    // `undoCandidates` is read off `steps`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc, accountId, session, steps, putAside, sayOfPress, refusalSeen, personName, putBackOffer]);

  const handleRedo = useCallback(() => {
    if (!session.canDraw) return; // ADR-0052 §5: a reader redoes nothing, even via a stray Ctrl+Shift+Z
    if (doc == null || accountId == null || redoCandidate == null) return;
    const more = steps.redo.length > 1;
    putBackOffer.dismiss();
    try {
      if (session.live.mode !== 'legacy') {
        const r = redoSkipping(doc, redoCandidate.id, { actor: accountId, now: Date.now() });
        if (r.doc !== doc) session.applyDocChange(r.doc);
        else putAside(redoCandidate.id);
        sayOfPress(r.skipped.length > 0 ? skippedSentence(r.skipped, r.doc === doc, 'redo', more, personName) : null);
      } else {
        session.applyDocChange(redoBatch(doc, redoCandidate.id, { actor: accountId, now: Date.now() }));
      }
      setUndoRefusal(null);
    } catch (error) {
      const said = failureSaid(doc, error, 'redo', more, personName);
      setUndoRefusal(said);
      refusalSeen(said);
      if (error instanceof UndoConflictError) putAside(redoCandidate.id);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc, accountId, session, steps, putAside, sayOfPress, refusalSeen, personName, putBackOffer]);

  // Sign-off d49: a Steward puts back a colleague's change, as a new change naming whose it reverses. Refused by name
  // where later work depends on it, as Undo is; the server lets only a Steward of the folder save it.
  const mayPutBack = capability === 'steward' && session.canDraw;
  const handlePutBack = useCallback(
    (batchId: string) => {
      if (!mayPutBack || doc == null || accountId == null) return;
      try {
        session.applyDocChange(putBack(doc, batchId, { actor: accountId, now: Date.now() }));
        setUndoRefusal(null);
      } catch (error) {
        const said = error instanceof UndoConflictError ? refusedSentence(doc, error.conflict, 'put back', personName) : error instanceof Error ? error.message : 'That put back did not complete.';
        setUndoRefusal(said);
        refusalSeen(said);
      }
    },
    [mayPutBack, doc, accountId, session, personName, refusalSeen],
  );
  // Sign-off d49: what the Trail's Show on canvas hands the drawing.
  const [trailShowing, setTrailShowing] = useState<TrailShow | null>(null);

  // ------------------------------------------------------------------
  // ADR-0053 §4 — "a comment on a pending change is a batch field." Held
  // here, above the change itself: typed before the edit that will carry
  // it, then stamped onto whichever batch turns out to be the very next one
  // the document gains, the moment it arrives — `session.doc` is the
  // authoritative signal for "a new batch landed," not a return value
  // `handleEdit`/undo/redo would each have to thread separately.
  const [pendingComment, setPendingComment] = useState('');
  const lastBatchCountRef = useRef<number | null>(null);
  useEffect(() => {
    const current = session.doc;
    if (current == null) return;
    const count = current.batches.length;
    const prevCount = lastBatchCountRef.current;
    lastBatchCountRef.current = count;
    if (prevCount == null || count <= prevCount) return; // no new batch to attach to
    const comment = pendingComment.trim();
    if (comment.length === 0) return;
    const target = current.batches[current.batches.length - 1];
    if (target.comment !== undefined) return; // already carries one (a redo of a commented undo, say)
    setPendingComment('');
    session.applyDocChange({
      ...current,
      batches: current.batches.map((b) => (b.id === target.id ? { ...b, comment } : b)),
    });
    // Fires off the batch COUNT changing, not `pendingComment`'s own identity (typing must not
    // re-run this).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session.doc]);

  // ------------------------------------------------------------------
  // ADR-0053 §5/§6 — Notes, shared by both places' editors. `OP_REDACT_TEXT`
  // needs only the module booted (`engine.ts`'s own doc: "this door never
  // writes the graph"), never a document loaded into it, so this is its own
  // small boot rather than a second copy of `RacksPlace.tsx`'s own
  // `Mirror`-based one (which exists for the config drawer's paste-into,
  // a document-mutating door this is not).
  const enginePromiseRef = useRef<Promise<Engine> | null>(null);
  const ensureEngine = useCallback((): Promise<Engine> => {
    if (enginePromiseRef.current == null) enginePromiseRef.current = Engine.init();
    return enginePromiseRef.current;
  }, []);

  const notesOfCallback = useCallback((ownerId: string) => (session.doc ? notesOfDoc(session.doc, ownerId) : []), [session.doc]);

  const handleAddNote = useCallback(
    async (ownerId: string, opts: { text: string; how: NoteHow }): Promise<{ refused: string } | void> => {
      const current = session.doc;
      if (current == null) return { refused: 'No design is open.' };
      let text = opts.text;
      let lineCount: number | undefined;
      if (opts.how === 'pasted') {
        lineCount = opts.text.split('\n').length;
        try {
          const engine = await ensureEngine();
          text = engine.redactText(opts.text).text;
        } catch (error) {
          return { refused: refusalSentence(error) };
        }
      }
      try {
        session.applyDocChange(addNote(current, ownerId, { text, how: opts.how, lineCount, actor: accountId ?? undefined }));
      } catch (error) {
        return { refused: error instanceof Error ? error.message : 'That note was refused.' };
      }
    },
    [session, ensureEngine, accountId],
  );

  const handleRemoveNote = useCallback(
    (noteId: string): { refused: string } | void => {
      const current = session.doc;
      if (current == null) return { refused: 'No design is open.' };
      try {
        session.applyDocChange(removeNote(current, noteId, accountId ? { actor: accountId } : undefined));
      } catch (error) {
        return { refused: error instanceof Error ? error.message : 'That removal was refused.' };
      }
    },
    [session, accountId],
  );

  // The explainers (ADR-0066 item 1.1): About cards in a device's panel, the Learn library.
  const learn = useLearnApi(session.doc);

  // A guided lesson runs in its own copy of a sample (round 10 lessons B): this design is one when Home started a
  // lesson in it. Progress is kept per account in this browser.
  const [lessonRuns, setLessonRuns] = useState<LessonRun[]>(() => loadRuns(accountId));
  const lessonRun = runForDesign(lessonRuns, designId);
  // A lesson someone wrote (0.26) runs from the copy itself; a corpus lesson by its id.
  const lessonInDoc = useMemo(() => (session.doc != null ? publishedLesson(session.doc) : null), [session.doc]);
  const writtenLesson = lessonRun?.lessonId.startsWith('design:') ? lessonInDoc : null;
  const activeLesson =
    lessonRun == null ? null : writtenLesson != null && session.doc != null ? fromDesignLesson(session.doc, writtenLesson) : lessonById(lessonRun.lessonId);
  // The builder (ADR-0066 §2): open from the palette on a design of the person's own, never on a lesson copy.
  const [builderOpen, setBuilderOpen] = useState(false);
  const isLessonCopy = lessonRun != null || lessonInDoc != null;
  const publishLesson = useCallback(
    async (lessonId: string): Promise<PublishedLesson> => {
      const current = session.doc;
      if (current == null) throw new Error('No design is open.');
      const copy = publishedCopy(current, lessonId, { sourceDesign: designId, actor: accountId ?? undefined });
      const title = publishedLesson(copy)?.title ?? 'Lesson';
      const made = await createDesign(organisationId, scopeId, writePlain(copy));
      const name = `Lesson: ${title}`;
      try {
        await renameDesign(organisationId, made.designId, name);
        return { name, nameError: null };
      } catch (error) {
        // The copy is made either way; say that it is untitled rather than claim the name.
        return { name, nameError: describeError(error) };
      }
    },
    [session.doc, designId, accountId, organisationId, scopeId],
  );
  const [traceRequest, setTraceRequest] = useState<LessonTraceAsk | null>(null);
  // The lesson step whose walk has reached its last hop (a trace step with `walk`).
  const [walkedStep, setWalkedStep] = useState<number | null>(null);
  const [walkControls, setWalkControls] = useState<WalkControls | null>(null);
  const lessonStepNow = lessonRun?.step ?? null;
  const onTraceWalked = useCallback(() => setWalkedStep(lessonStepNow), [lessonStepNow]);
  const advanceLesson = useCallback(
    (step: number) => {
      if (lessonRun == null) return;
      setLessonRuns(saveRun(accountId, { ...lessonRun, step }));
    },
    [accountId, lessonRun],
  );
  const traceForLesson = useCallback(
    (ask: LessonTraceAsk) => {
      if (props.place !== 'racks') onPlaceChange('racks');
      setWalkedStep(null);
      setTraceRequest({ ...ask });
    },
    [props.place, onPlaceChange],
  );

  // Docs on things, models and the design (ADR-0061 round 7): the panels read them through context.
  const tagsOfCallback = useCallback((ownerId: string) => (session.doc ? tagsOfDoc(session.doc, ownerId) : []), [session.doc]);
  // Sign-off d86: Add tag offers the organisation's list first, fetched once per organisation.
  const orgTagOffers = useOrganisationTags(organisationId);
  const allTagsCallback = useCallback(
    () => (session.doc ? withOrganisationTags(listTags(session.doc), orgTagOffers) : []),
    [session.doc, orgTagOffers],
  );

  const handleAddTag = useCallback(
    (ownerId: string, name: string): { refused: string } | void => {
      const current = session.doc;
      if (current == null) return { refused: 'No design is open.' };
      try {
        session.applyDocChange(tagObject(current, ownerId, name, accountId ? { actor: accountId } : undefined));
      } catch (error) {
        return { refused: error instanceof Error ? error.message : 'That tag was refused.' };
      }
    },
    [session, accountId],
  );

  const handleRemoveTag = useCallback(
    (ownerId: string, tagId: string): { refused: string } | void => {
      const current = session.doc;
      if (current == null) return { refused: 'No design is open.' };
      try {
        session.applyDocChange(untagObject(current, ownerId, tagId, accountId ? { actor: accountId } : undefined));
      } catch (error) {
        return { refused: error instanceof Error ? error.message : 'That removal was refused.' };
      }
    },
    [session, accountId],
  );

  const handleRenameTag = useCallback(
    (tagId: string, name: string): { refused: string } | void => {
      const current = session.doc;
      if (current == null) return { refused: 'No design is open.' };
      try {
        // Not an error, just no change (`renameTag`'s own doc): an unchanged
        // name returns the SAME `Document`, and that is the caller's signal
        // to save nothing rather than push a no-op batch to the queue.
        const next = renameTag(current, tagId, name, accountId ? { actor: accountId } : undefined);
        if (next !== current) session.applyDocChange(next);
      } catch (error) {
        return { refused: error instanceof Error ? error.message : 'That rename was refused.' };
      }
    },
    [session, accountId],
  );

  // ADR-0062 — custom fields, shared with everyone who opens the design.
  const fieldDefs = useFieldDefinitions(organisationId);
  const { refresh: refreshFieldDefs } = fieldDefs;
  useEffect(() => {
    if (props.place === 'inventory') void refreshFieldDefs();
  }, [props.place, refreshFieldDefs]);
  const fieldsOfCallback = useCallback(
    (ownerId: string) => (session.doc ? fieldsOfDoc(session.doc, ownerId, fieldDefs.defs) : []),
    [session.doc, fieldDefs.defs],
  );
  const fieldsWrite = useCallback(
    (write: (current: Document, opts: { actor: string } | undefined) => Document, fallback: string): { refused: string } | void => {
      const current = session.doc;
      if (current == null) return { refused: 'No design is open.' };
      try {
        const next = write(current, accountId ? { actor: accountId } : undefined);
        if (next !== current) session.applyDocChange(next);
      } catch (error) {
        return { refused: error instanceof Error ? error.message : fallback };
      }
    },
    [session, accountId],
  );
  const fieldsActions = {
    fieldsOf: fieldsOfCallback,
    onSetField: (ownerId: string, defId: string, raw: string) =>
      fieldsWrite((d, o) => setFieldValue(d, ownerId, defId, raw, fieldDefs.defs, o), 'That value was refused.'),
    onAddFieldDef: async (ownerId: string, name: string, type: FieldType, choices?: readonly string[]) => {
      const kind = fieldForOwner(ownerId);
      if (kind === undefined) return { refused: 'This kind of thing takes no fields.' };
      return fieldDefs.create(kind, name, type, choices);
    },
    onRemoveFieldDef: (defId: string) => fieldDefs.archive(defId),
  };
  const redact = useCallback(async (text: string) => (await ensureEngine()).redactText(text).text, [ensureEngine]);

  // Sign-off r58: Inventory's device menu hands what only the canvas can do (open, trace, plan) to the
  // canvas, which runs the item named `then` once the device is chosen there.
  const [deviceActionRequest, setDeviceActionRequest] = useState<{ chassisId: string; label: string } | null>(null);
  const showOnRack = useCallback(
    (selection: Selection, then?: string) => {
      setFocus({ ...selection });
      setDeviceActionRequest(then != null && selection.kind === 'chassis' ? { chassisId: selection.id, label: then } : null);
      onPlaceChange('racks');
    },
    [onPlaceChange],
  );

  // #59: a link's chip and Show on canvas select the thing where it is drawn.
  const showThing = useCallback(
    (id: string): boolean => {
      const selection = session.doc != null ? canvasSelectionOf(session.doc, id) : null;
      if (selection == null) return false;
      showOnRack(selection);
      return true;
    },
    [session.doc, showOnRack],
  );
  const docs = useDocsApi({
    organisationId,
    designId,
    doc: session.doc,
    canDraw: session.canDraw,
    accountId,
    applyDocChange: session.applyDocChange,
    ensureEngine,
    show: showThing,
  });

  const showIssue = useCallback(
    (id: string) => {
      setIssueRequest({ id });
      onPlaceChange('racks');
    },
    [onPlaceChange],
  );

  // The Firmware pages are Inventory's: write where to land into the address, then go there (or tell
  // the Inventory that is already open, which reads the address on a popstate).
  const placeNow = props.place;
  const openFirmwareModel = useCallback(
    (model: string) => {
      const hash = formatHash({ ...EMPTY_STATE, kind: model === '' ? 'firmware' : 'models', open: model === '' ? '' : modelKey(model) });
      // Already in Inventory, the entry belongs to it; otherwise the move to Inventory tags it (whereHistory).
      window.history.pushState(placeNow === 'inventory' ? withWhere(null) : null, '', hash);
      if (placeNow === 'inventory') window.dispatchEvent(new PopStateEvent('popstate'));
      else onPlaceChange('inventory');
    },
    [placeNow, onPlaceChange],
  );

  // ADR-0075: the field view. A scanned label opens its item's ordinary Inventory page, the way
  // openFirmwareModel lands on a model; anything that is not a label is looked up in Find.
  const phone = usePhone();
  // Verify (ADR-0094): counts, the count open in the sheet, and the offer a scanned label leaves.
  const verify = useVerify({ organisationId, designId, accountId, canDraw: session.canDraw });
  const verifyCtx = useMemo(() => ({ origin: window.location.origin, designId }), [designId]);
  // Undo and Redo are greyed for one of a few reasons, and say which (`notOffered`). The list of saves open with
  // none chosen is not one of them: the drawing is the design as it is and can be changed, so a change can be
  // taken back, as Ctrl+Z on the drawing always could.
  const editsNow = { canDraw: session.canDraw, phoneCanvas: phone && props.place === 'racks', lookingBack: pickedSave != null };
  const undoOff = notOffered('undo', { ...editsNow, any: undoCandidates.length > 0 });
  // The View only chip says why too: a save on show, the phone's Canvas, or an AI idea drawn to look at.
  const chipWhy: 'save' | 'phoneCanvas' | 'idea' | null = undoOff === 'save' || undoOff === 'phoneCanvas' ? undoOff : aiPreviewDoc != null ? 'idea' : null;
  const redoOff = notOffered('redo', { ...editsNow, any: redoCandidate != null });
  const [scanning, setScanning] = useState(false);
  const [scanMessage, setScanMessage] = useState<string | null>(null);
  const goToInventory = useCallback(
    (hash: string, replace = false) => {
      if (replace) window.history.replaceState(placeNow === 'inventory' ? withWhere(null) : null, '', `/${hash}`);
      else window.history.pushState(placeNow === 'inventory' ? withWhere(null) : null, '', hash);
      if (placeNow === 'inventory') window.dispatchEvent(new PopStateEvent('popstate'));
      else onPlaceChange('inventory');
    },
    [placeNow, onPlaceChange],
  );
  const handleScanned = useCallback(
    (text: string) => {
      const target = parseScannedText(text, window.location.origin);
      if (target == null) {
        // A link that is not this Fathom's label is not followed, and not searched for either.
        if (/^[a-z][a-z0-9+.-]*:\/\//i.test(text.trim())) {
          setScanMessage('That code is a link, but not a label from this Fathom, so it was not opened.');
          return;
        }
        setScanning(false);
        setScanMessage(null);
        goToInventory(formatHash({ ...EMPTY_STATE, find: text.trim() }));
        return;
      }
      if (target.designId !== designId) {
        setScanning(false);
        onOpenScan?.(target);
        return;
      }
      const hash = session.doc ? scanHash(session.doc, target.nodeId) : null;
      if (hash == null) {
        setScanMessage('That label is for something no longer in this design. Send a "Not here" from the rack it was on.');
        return;
      }
      setScanning(false);
      setScanMessage(null);
      goToInventory(hash);
      // ADR-0094: a rack or bin label offers Verify beside opening it.
      if (session.doc) verify.setOffer(offerFor(session.doc, window.location.origin, designId, target.nodeId));
    },
    [designId, onOpenScan, session.doc, goToInventory, verify],
  );
  const requestPlan = useCallback(
    (id: string) => {
      setPlanRequest({ id });
      onPlaceChange('racks');
    },
    [onPlaceChange],
  );
  const scanDoc = session.doc;
  const handledScan = useRef<object | null>(null);
  useEffect(() => {
    if (scanRequest == null || scanRequest.designId !== designId || scanDoc == null || handledScan.current === scanRequest) return;
    handledScan.current = scanRequest;
    // #378: a door label opened this closet's design; Verify counts it as a whole (ADR-0094 decision 2).
    if (scanRequest.door) {
      verify.setOffer(offerForCloset(scanDoc));
      return;
    }
    // Sign-off r74: a plan from the Work tab opens on the canvas, in its plan panel.
    if (isNodeOfKind(scanRequest.nodeId, 'MaintenancePlan')) {
      const plan = findNode(scanDoc, scanRequest.nodeId);
      if (plan != null && plan.absentSince === undefined) requestPlan(scanRequest.nodeId);
      else setScanMessage('That plan is no longer in this design.');
      return;
    }
    const hash = scanHash(scanDoc, scanRequest.nodeId) ?? spareHash(scanDoc, scanRequest.nodeId);
    if (hash != null) {
      goToInventory(hash, true);
      // ADR-0094 decision 9: a label opened from the Camera app offers "Count it in …" to a person who has a count open.
      verify.setOffer(offerFor(scanDoc, window.location.origin, designId, scanRequest.nodeId));
    } else {
      setScanMessage('That label is for something no longer in this design.');
      setScanning(true);
    }
  }, [scanRequest, designId, scanDoc, goToInventory, requestPlan, verify]);

  const requestUpgrade = useCallback(
    (template: UpgradeTemplate) => {
      setUpgradeRequest({ template });
      onPlaceChange('racks');
    },
    [onPlaceChange],
  );
  const vaultDoc = session.doc;
  const vaultPlace = useMemo<VaultPlace | null>(() => {
    if (!vaultDoc) return null;
    const devices = vaultDoc.nodes.filter((n) => n.absentSince === undefined && isNodeOfKind(n.id, 'Device'));
    // A device with no hostname yet reads as the canvas draws it, never as its id; null is for a device gone from the design.
    const names = new Map(devices.map((n) => [n.id, asString(fieldValue(n.fields, 'Device.hostname')) || 'unnamed device']));
    return { organisation: organisationId, organisationName, design: designId, deviceIds: devices.map((n) => n.id), deviceName: (id) => names.get(id) ?? null };
  }, [vaultDoc, organisationId, organisationName, designId]);
  // Device reading (ADR-0082): only on a saved design; Accept is an ordinary edit through the session.
  const readingPlace = useMemo<ReadingPlace | null>(
    () =>
      session.doc && designId
        ? { organisation: organisationId, design: designId, doc: session.doc, canDraw: session.canDraw, onEdit: session.handleEdit }
        : null,
    [organisationId, designId, session.doc, session.canDraw, session.handleEdit],
  );
  // Found and the monitor's up or down (sign-off research-discovery-status): only on a saved design in an
  // organisation that reads devices. The Found tab is the organisation's Steward's alone (the server refuses
  // anyone else); status is asked by anyone who can read the design, while it is open, and never stored.
  const readSettings = useReadSettings(designId ? organisationId : null);
  const readingOn = readSettings?.status === 'ready' && readSettings.value.server && readSettings.value.on && doc != null && !!designId;
  const [foundOpen, setFoundOpen] = useState(false);
  const found = useFound(organisationId, designId, readingOn);
  const statusOn =
    readingOn && (found.load?.status === 'refused' || (found.load?.status === 'ready' && found.load.value.choices.source !== null));
  const status = useStatus(organisationId, designId, statusOn);
  const statusDots = useMemo(() => (statusOn && doc != null ? dotsByChassis(doc, status.answer, status.now) : null), [statusOn, doc, status.answer, status.now]);
  const firmwareApi = useFirmwareApi({
    organisationId,
    designId,
    scopeId,
    doc: session.doc,
    canDraw: session.canDraw,
    canStage: canStageFirmwareFor(capability),
    isSteward: capability === 'steward',
    applyDocChange: session.applyDocChange,
    actor: accountId ?? undefined,
    requestUpgrade,
    openModel: openFirmwareModel,
    openPlan: requestPlan,
  });

  const openInInventory = useCallback(
    (chassisId: string) => {
      // The reverse trip carries no focus today — `InventoryPlace` has no
      // per-row scroll target of its own yet (its opens the
      // editor by selection, not by a remembered row); the chassis id is
      // still named in case a later session adds one.
      void chassisId;
      onPlaceChange('inventory');
    },
    [onPlaceChange],
  );

  // The bar's Undo/Redo, real everywhere `DesignPlace` renders — overrides
  // whatever stub `App.tsx`'s own `common` handed down (Home's own copy,
  // untouched, stays disabled: `DesignPlace` never mounts there). Gated on
  // `session.canDraw` (ADR-0052 §5) the same way `onEdit`/`onAddNote`/
  // `onRemoveNote` already are: a reader's Ctrl+Z or Undo chip does nothing
  // silently rather than writing a batch nobody with read-only access is
  // allowed to write.
  // Quick search (the owner's option A): the open design; a choice shows it on the rack.
  // The view and the Find index are kept between keystrokes; they are rebuilt only when the design changes.
  const paletteRegistry = useMemo(createPaletteRegistry, []);
  const thingsFinder = useMemo(createThingsFinder, []);
  const paletteViewRef = useRef<{ doc: Document; catalogue: typeof session.catalogue; view: ReturnType<typeof viewOf> } | null>(null);
  const paletteView = (d: Document) => {
    const kept = paletteViewRef.current;
    if (kept != null && kept.doc === d && kept.catalogue === session.catalogue) return kept.view;
    const view = viewOf(d, session.catalogue);
    paletteViewRef.current = { doc: d, catalogue: session.catalogue, view };
    return view;
  };
  const search = {
    run: (query: string) => (session.doc ? thingsFinder(session.doc, paletteView(session.doc), query) : []),
    choose: (selection: Selection) => showOnRack(selection),
    estate: { organisationId, designId },
    actions: (): PaletteAction[] => [
      ...paletteRegistry.all(),
      ...(session.canDraw
        ? [
            {
              id: 'undo',
              label: 'Undo',
              hint: shortcutText('undo'),
              keywords: ['back', 'revert'],
              disabled: undoOff != null ? EDITS_OFF[undoOff].short : undefined,
              run: handleUndo,
            },
            {
              id: 'redo',
              label: 'Redo',
              hint: shortcutText('redo'),
              disabled: redoOff != null ? EDITS_OFF[redoOff].short : undefined,
              run: handleRedo,
            },
          ]
        : []),
      ...(doc != null ? [{ id: 'print', label: 'Print', hint: shortcutText('print'), keywords: ['export', 'pdf', 'cut sheet'], run: openPrintPanel }] : []),
      // Not in the field view: it draws no side panels, so there would be nothing to open.
      ...(doc != null && !phone ? [{ id: 'history', label: historyOpen ? 'Close History' : 'Open History', keywords: ['saves', 'restore', 'past'], run: () => toggleHistory() }] : []),
      { id: 'learn', label: 'Open Learn', keywords: ['explainers', 'teach', 'lesson', 'help'], run: () => learn.setView({ kind: 'library' }) },
      ...(doc != null && session.canDraw && !isLessonCopy && pickedSave == null
        ? [{ id: 'build-lesson', label: builderOpen ? 'Close the lesson builder' : 'Build a lesson', keywords: ['lesson', 'teach', 'course', 'quiz'], run: () => setBuilderOpen(!builderOpen) }]
        : []),
      ...(doc != null && pickedSave == null ? [{ id: 'docs', label: 'Open Docs', keywords: ['documentation', 'notes'], run: () => docs.setView({ kind: 'list' }) }] : []),
      { id: 'shortcuts', label: 'Show keyboard shortcuts', hint: shortcutText('shortcuts'), keywords: ['keys', 'help'], run: () => setShortcutsOpen(true) },
      ...(doc != null
        ? [{ id: 'reading-engines', label: 'Reading engines', keywords: ['engine', 'dictionary', 'version', 'paste', 'pin', 'upgrade', 'redaction'], run: () => setEnginesOpen(true) }]
        : []),
      { id: 'about', label: 'About this Fathom', keywords: ['about', 'version', 'build', 'connections', 'self-test', 'check'], run: () => setAboutOpen(true) },
      {
        id: 'theme',
        label: 'Toggle theme',
        keywords: ['dark', 'light', 'mode'],
        run: () => {
          const stored = getStoredTheme();
          const dark = stored != null ? stored === 'dark' : window.matchMedia('(prefers-color-scheme: dark)').matches;
          applyTheme(dark ? 'light' : 'dark');
        },
      },
    ],
  };

  // One trail for the design, the same in Racks and Inventory.
  const trail =
    doc != null ? (
      <Trail
        doc={doc}
        accountId={accountId}
        accountAddress={accountAddress}
        designId={designId}
        sealedBatchIds={sealedBatchIds}
        undoRefusal={undoRefusal}
        pendingComment={pendingComment}
        onPendingCommentChange={setPendingComment}
        mayPutBack={mayPutBack}
        onPutBack={handlePutBack}
        hidden={session.trailHidden}
        onShowOnCanvas={setTrailShowing}
      />
    ) : null;

  // Who else is in this view: initials only, shown as dots in the bar.
  // Past five they fold into "+N", whose names select what each has selected (sign-off rua-ui-audit).
  const presence = session.live.people.map((p) => {
    const selection = doc != null && p.selected != null ? canvasSelectionOf(doc, p.selected) : null;
    return { id: p.account, initials: p.initials, name: p.name, ...(selection != null ? { go: () => setSelectRequest({ selection }) } : {}) };
  });

  // On the canvas: other people's pointers, and what they changed since this person was last here.
  const changesShown = useChangesSince(doc, accountId, designId, session.live.people);
  const { setPointer, subscribePointers } = session;
  const collab = useMemo<CollabApi>(
    () => ({ setPointer, subscribePointers, changes: changesShown, select: (selection) => setSelectRequest({ selection }) }),
    [setPointer, subscribePointers, changesShown],
  );

  // Presence: which view this person is in (ADR-0063 §12).
  const { setPresence } = session;
  const viewId = presenceViewOf(props.place);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  // Sign-off r60: what is selected goes with you between Canvas and Inventory (Diagram and Sheet are the same
  // two places in another look). Inventory opens its page; the canvas selects it.
  const carryDoc = session.doc;
  // What Inventory had open when it was left. Coming back with that same thing (or nothing) picked on the
  // canvas lands on Inventory exactly as it was left: the address still holds its list, filter, sort, open
  // page and tab, and the list's scroll is in the session's memory (owner, 2026-11-02: "still the same screen").
  const inventoryLeftWith = useRef<string | null>(null);
  useEffect(() => {
    if (placeNow === 'inventory') inventoryLeftWith.current = selectedId;
  }, [placeNow, selectedId]);
  // A selection handed to the canvas is used once. Kept, the canvas picked it again on every return, and that
  // stale pick was then carried back into Inventory, opening a page over the list that had been left.
  useEffect(() => {
    if (placeNow === 'inventory') setSelectRequest(null);
  }, [placeNow]);
  const switchPlace = useCallback(
    (next: Place) => {
      if (next !== placeNow && selectedId != null && carryDoc != null) {
        if (next === 'inventory') {
          if (selectedId === inventoryLeftWith.current) return onPlaceChange(next);
          const hash = scanHash(carryDoc, selectedId);
          const target = hash != null ? parseHash(hash) : null;
          if (target != null) return goToInventory(formatHash(carryInto(parseHash(window.location.hash), target)));
        } else {
          const selection = canvasSelectionOf(carryDoc, selectedId);
          if (selection != null) setSelectRequest({ selection });
        }
      }
      onPlaceChange(next);
    },
    [placeNow, selectedId, carryDoc, goToInventory, onPlaceChange],
  );
  useEffect(() => {
    setPresence(viewId, selectedId);
  }, [setPresence, viewId, selectedId]);

  // The same letters for you as others see: the server's own initials, once live.
  const account =
    session.live.mode === 'live' && session.live.self != null
      ? { ...shellProps.account, initials: session.live.self.initials }
      : shellProps.account;
  const liveName = session.live.mode === 'live' ? (session.live.self?.name ?? null) : null;
  const selfAddress = shellProps.account.address;
  useEffect(() => {
    // The live session says the name the server holds now: every other screen's letters follow it (one source, H7).
    if (liveName != null) rememberOwnName(selfAddress, liveName);
  }, [selfAddress, liveName]);

  const sharedShellProps = {
    ...shellProps,
    account,
    presence,
    noticeField: session.live.overwrite?.anchor ?? null,
    noticeElement: session.live.overwrite?.element ?? null,
    announce: announcement(session.live),
    offlineStrip: hasLiveNotices(session.live, 'down') ? (
      <LiveNotices live={session.live} part="down" onRetry={session.retryNow} onKeepTheirs={session.dismissOverwrite} onPutMineBack={session.putMineBack} onDismissNote={session.dismissNote} />
    ) : null,
    notices:
      hasLiveNotices(session.live, 'rest') || putBackOffer.state != null ? (
        <>
          <PutBackNotice offer={putBackOffer} saving={session.live.pendingCount > 0} />
          <LiveNotices
            part="rest"
            live={session.live}
            onKeepTheirs={session.dismissOverwrite}
            onPutMineBack={session.putMineBack}
            onDismissNote={session.dismissNote}
            onAnswerRestore={session.answerRestore}
          />
        </>
      ) : null,
    search,
    trail,
    selectionKey: selectedId,
    resume: { accountId, designId },
    trailOpen,
    onTrailOpenChange: setTrailOpen,
    canUndo: undoOff == null,
    canRedo: redoOff == null,
    undoOff,
    redoOff,
    // The chip beside them says the same reason, where it would say this person may only look.
    viewOnlyWhy: chipWhy,
    onUndo: handleUndo,
    onRedo: handleRedo,
    onPrint: openPrintPanel,
    onHistory: doc != null ? () => toggleHistory() : undefined,
    onShortcuts: () => setShortcutsOpen(true),
    historyOpen,
    // Offered to stewards only; the server refuses anyone else regardless.
    onShare: capability === 'steward' ? () => setSharing(true) : undefined,
  };

  const notesActions = { notesOf: notesOfCallback, onAddNote: handleAddNote, onRemoveNote: handleRemoveNote };
  const tagsActions = {
    tagsOf: tagsOfCallback,
    allTags: allTagsCallback,
    onAddTag: handleAddTag,
    onRemoveTag: handleRemoveTag,
    onRenameTag: handleRenameTag,
  };

  // The closet view for the print panel/preview only — computed while
  // either is actually open, never on every render of the place itself.
  const printView = printMode !== 'closed' && session.doc != null ? viewOf(session.doc, session.catalogue) : null;

  // History opens beside whatever is on screen: the list of saves reads the same everywhere.
  const toggleHistory = () => setHistoryOpen(!historyOpen);
  // A past save is drawn on the canvas and nowhere else, so looking at one from another view goes there.
  const historyHere: typeof history =
    props.place === 'racks'
      ? history
      : {
          ...history,
          pickVersion: (version) => {
            onPlaceChange('racks');
            return history.pickVersion(version);
          },
        };
  // Away from the canvas no save is being looked at: the other views show the design as it is, and a save still
  // marked as picked beside them would say otherwise. Leaving the canvas goes back to now.
  const backToNow = history.back;
  const lookingBack = history.picked != null;
  useEffect(() => {
    if (props.place !== 'racks' && lookingBack) backToNow();
  }, [props.place, lookingBack, backToNow]);
  // The field view draws no side panels (phone.css). History left open there would grey Undo with nothing on screen
  // to say why, so a window narrowed to it closes History.
  useEffect(() => {
    if (phone && historyOpen) setHistoryOpen(false);
  }, [phone, historyOpen]);
  // The sample as it was made: its first save (r30-small; Start again in the design's menu, ui-r1-sample A).
  const loadFirstSave = async () => {
    const saves = await fetchHistory(organisationId, designId);
    if (saves.length === 0) throw new Error('This design has no saves to go back to.');
    const first = Math.min(...saves.map((s) => s.designVersion));
    return readPlain((await openDesign(organisationId, designId, first)).bytes);
  };
  const restorePicked = () => {
    if (pickedSave == null || !session.canDraw) return;
    // A new save of the old content, with one batch saying so; the old saves stay in the chain.
    const when = whenLabel(history.saves?.find((s) => s.designVersion === pickedSave.version)?.atUnix ?? 0);
    if (doc == null || accountId == null) return;
    // Real ops, so a live session sends it and peers see an ordinary change.
    session.applyRestore(restoreTo(doc, pickedSave.doc, `Restored the save from ${when}`, { actor: accountId, now: Date.now() }));
    setHistoryOpen(false);
  };
  // Sign-off r60: names in a save's Changed line, read off that save's own document. Only what can still be
  // selected on the canvas is named: a premises or a VLAN has nowhere to go, and a removed thing is gone.
  const canonOfDoc = useRef(new WeakMap<object, ReturnType<typeof buildCanon>>());
  const historyNameOf = (id: string, d: Document): string | null => {
    if (!findNode(d, id) || session.doc == null || canvasSelectionOf(session.doc, id) == null) return null;
    let canon = canonOfDoc.current.get(d);
    if (canon == null) {
      canon = buildCanon(d);
      canonOfDoc.current.set(d, canon);
    }
    return planNameOf(d, canon, id);
  };
  const historyView = historyOpen
    ? {
        panel: (
          <HistoryPanel
            history={historyHere}
            nameOf={historyNameOf}
            designId={designId}
            accountId={accountId}
            accountAddress={accountAddress}
            canDraw={session.canDraw}
            restoreText={pickedSave != null && doc != null ? describeRestore(doc, pickedSave.doc) : ''}
            onRestore={restorePicked}
          />
        ),
        banner:
          pickedSave != null
            ? {
                words: `Showing the design just after ${whenLabel(history.saves?.find((s) => s.designVersion === pickedSave.version)?.atUnix ?? 0)} · what changed is outlined`,
                onBack: history.back,
              }
            : null,
      }
    : undefined;
  // A past save is a read-only copy: nothing drawn on it is saved.
  // On a phone the canvas is to look at (ADR-0075 decision 1): the same read-only session a picked save gets.
  const racksSession =
    pickedSave != null
      ? { ...session, doc: pickedSave.doc, canDraw: false, applyDocChange: () => {} }
      : aiPreviewDoc != null
        ? // An AI idea drawn with its change made: to look at until it is accepted or hidden.
          { ...session, doc: aiPreviewDoc, canDraw: false, applyDocChange: () => {} }
        : phone
          ? { ...session, canDraw: false, applyDocChange: () => {} }
          : session;

  // r31-bar A and r116: Docs is a tab of the right-hand panel holding the docs list, on every view.
  const docsTab: SideTab | null =
    (doc != null && pickedSave == null) || docs.view != null
      ? {
          id: 'docs',
          label: 'Docs',
          open: docs.view != null,
          onOpen: () => docs.setView({ kind: 'list' }),
          onClose: () => docs.setView(null),
          content:
            docs.view != null ? (
              <DocsContext.Provider value={docs.api}>
                <DocsOverlay view={docs.view} onView={docs.setView} onClose={() => docs.setView(null)} />
              </DocsContext.Provider>
            ) : null,
        }
      : null;

  // ADR-0072 decision 7: AI ideas are one side tab, the same in every place.
  const aiIdeasContent =
    aiIdeasOpen && doc != null ? (
      <AiIdeasPanel
        organisationId={organisationId}
        designId={designId}
        state={aiIdeas}
        canDraw={session.canDraw}
        nameOf={(id) => (findNode(doc, id) ? planNameOf(doc, buildCanon(doc), id) : null)}
        oldValueOf={(element, field) => oldFieldText(doc, element, field)}
        onShow={(id) => {
          if (phone) setAiIdeasOpen(false);
          showIssue(id);
        }}
        onPreview={(idea) => {
          aiPreview.show(idea, null, buildCanon(doc));
          setIdeaChange(null);
          if (idea == null) return;
          fetchIdeaChange(organisationId, designId, idea.id)
            .then(({ change }) => {
              if (aiPreview.get().ideaId === idea.id) setIdeaChange({ idea, change: readChange(new TextEncoder().encode(change)) });
            })
            // A server without it, or a change that no longer fits the design: the outlines on what it names stay.
            .catch(() => {});
          if (phone) setAiIdeasOpen(false);
          if (props.place !== 'racks') onPlaceChange('racks');
        }}
        onPlan={(idea) => {
          // Making the plan is taking the idea up, so it is accepted once the plan is made.
          if (phone) setAiIdeasOpen(false);
          // An idea drawn on the canvas makes the canvas a read-only copy: the plan is made on the design itself.
          aiPreview.show(null);
          setIdeaChange(null);
          setIdeaPlanRequest({
            idea,
            onPlanned: () => void decideIdea(organisationId, designId, idea, 'accept').then(aiIdeas.reload, aiIdeas.reload),
          });
          onPlaceChange('racks');
        }}
      />
    ) : null;
  // On a phone the ideas are a bottom tab and a full-screen sheet instead (ADR-0075).
  const aiTab = phone ? null : aiIdeasTab(aiIdeas, aiIdeasOpen, setAiIdeasOpen, aiIdeasContent);
  const foundContent =
    foundOpen && doc != null ? (
      <FoundPanel
        organisation={organisationId}
        designId={designId}
        doc={doc}
        load={found.load}
        reload={found.reload}
        canDraw={session.canDraw && pickedSave == null}
        actor={accountId ?? undefined}
        onApply={(next) => {
          if (next !== doc) session.applyDocChange(next);
        }}
      />
    ) : null;
  const foundCount = useMemo(() => (doc != null ? waitingCount(doc, found.load) : 0), [doc, found.load]);
  const foundMine = found.load != null && found.load.status !== 'loading' && found.load.status !== 'refused';
  const foundSide = phone || !readingOn || !foundMine ? null : foundTab(foundCount, foundOpen, setFoundOpen, foundContent);
  const designSideTabs = [...(docsTab != null ? [docsTab] : []), ...(aiTab != null ? [aiTab] : []), ...(foundSide != null ? [foundSide] : [])];

  // UI review r1 (ui-r1-work, pick A): Work is the design's fifth view. Pressing it keeps the design open, with the
  // bar, path and side panels as they were, and lists this design's work; "Every site" gives the whole list. Home
  // keeps its own Work tab. A new design, a scanned label or a row opened from the list goes back to the views.
  const [workOpen, setWorkOpen] = useState(false);
  const [workFor, setWorkFor] = useState(designId);
  if (workFor !== designId) {
    setWorkFor(designId);
    setWorkOpen(false);
  }
  useEffect(() => {
    if (scanRequest != null) setWorkOpen(false);
  }, [scanRequest]);
  const workMemory = useRef(new Map<string, WorkAnswer>());
  const workTab: ShellProps['work'] = shellProps.work != null ? { on: workOpen, onOpen: () => setWorkOpen(true) } : undefined;
  const workMainView: NonNullable<ShellProps['mainView']> = {
    value: null,
    onChange: (next) => {
      const target: Place = next === 'diagram' || next === 'canvas' ? 'racks' : 'inventory';
      if (target === 'racks') saveLook(accountId, designId, next === 'diagram' ? 'diagram' : 'rack');
      else saveSheet(next === 'sheet');
      setWorkOpen(false);
      if (target !== props.place) onPlaceChange(target);
    },
  };

  const place =
    workOpen && workTab != null ? (
      <Shell
        {...sharedShellProps}
        place="inventory"
        onPlaceChange={switchPlace}
        work={workTab}
        mainView={workMainView}
        editor={null}
        history={historyView?.panel}
        sideTabs={designSideTabs.length > 0 ? designSideTabs : undefined}
        viewOnly={!session.canDraw}
      >
        <div className="design-work" data-testid="design-work">
          <WorkPage organisationId={organisationId} currentDesign={designId} designName={designLabel} scoped memory={workMemory.current} />
        </div>
      </Shell>
    ) : props.place === 'racks' ? (
      <RacksPlace
        {...sharedShellProps}
        work={workTab}
        engine={designEngine}
        sideTabs={designSideTabs.length > 0 ? designSideTabs : undefined}
        historyView={historyView}
        onPlaceChange={switchPlace}
        session={racksSession}
        trailShow={trailShowing}
        onZoomChange={onZoomChange}
        initialFocus={focus}
        initialDeviceAction={deviceActionRequest}
        aiTargets={aiIdeas.targets}
        onOpenAiIdeas={phone ? undefined : () => setAiIdeasOpen(true)}
        selectRequest={selectRequest}
        initialIssue={issueRequest}
        filterLit={filterLit}
        onClearFilterLit={() => setFilterLit(null)}
        initialUpgrade={upgradeRequest}
        initialPlan={planRequest}
        initialIdeaPlan={ideaPlanRequest}
        traceRequest={traceRequest}
        onTraceWalked={onTraceWalked}
        onTraceWalk={setWalkControls}
        onRequestsHandled={() => {
          setUpgradeRequest(null);
          setPlanRequest(null);
          setIdeaPlanRequest(null);
        }}
        onOpenInventory={openInInventory}
        accountId={accountId}
        notesActions={notesActions}
        tagsActions={tagsActions}
        fieldsActions={fieldsActions}
        onActiveRackChange={setActiveRackId}
        onShownCablesChange={setShownCableIds}
        designId={designId}
        onSelectedChange={setSelectedId}
        onDeviceOpened={noteDeviceOpened}
        loadFirstSave={loadFirstSave}
      />
    ) : (
      <InventoryPlace
        {...sharedShellProps}
        work={workTab}
        history={historyView?.panel}
        engine={designEngine}
        sideTabs={designSideTabs.length > 0 ? designSideTabs : undefined}
        aiTargets={aiIdeas.targets}
        onPlaceChange={switchPlace}
        session={session}
        onShowOnRack={showOnRack}
        onShowIssue={showIssue}
        onOpenPlan={requestPlan}
        onShowFilter={(lit: FilterLit) => {
          setFilterLit(lit);
          onPlaceChange('racks');
        }}
        onSelectedChange={setSelectedId}
        onPrintableChange={setInventoryPrintable}
        notesActions={notesActions}
        tagsActions={tagsActions}
        fieldsActions={fieldsActions}
        fieldDefs={fieldDefs.defs}
        createField={(kind, name, type) => fieldDefs.create(kind, name, type)}
        redact={redact}
        accountId={accountId}
        organisationId={organisationId}
        loadFirstSave={loadFirstSave}
        verify={verify}
        placeRequest={placeRequest?.designId === designId ? placeRequest : null}
        onPlaceRequestDone={placeRequestDone}
        onOpenPurchase={onOpenPurchase}
      />
    );

  // UI review r1 (ui-r1-editor-lens): the device panel's History tab, the same on the canvas and on Inventory's page.
  const elementHistory = useMemo(() => (session.doc != null ? { doc: session.doc, accountId, designId } : null), [session.doc, accountId, designId]);
  // Sign-off r74: the Work tab's parts on this design's plans, issues and spares.
  const workPlace = useMemo<WorkPlace>(
    () => ({ organisationId, designId, accountId, doc: session.doc, canDraw: session.canDraw, applyDocChange: session.applyDocChange, redact }),
    [organisationId, designId, accountId, session.doc, session.canDraw, session.applyDocChange, redact],
  );
  // The place stays mounted while the preview shows, so closing it loses nothing; print CSS hides it, `inert` disables it.
  // `inert`: Firefox 112+, Chrome 102+, Safari 15.5+ (html.global_attributes.inert, read 2026-09-26).
  return (
    <PasteGateBoundary redact={redact}>
    <AiPreviewContext.Provider value={aiPreview}>
      <div className="print-hide-under-preview" inert={printMode === 'preview' || learn.view != null}>
        <FirmwareContext.Provider value={firmwareApi}>
          <VaultPlaceContext.Provider value={vaultPlace}>
          <ReadingContext.Provider value={readingPlace}>
          <PaletteRegistryContext.Provider value={paletteRegistry}>
            <DocsContext.Provider value={docs.api}>
              <LearnContext.Provider value={learn.api}>
                <CameFromContext.Provider value={purchaseAccess}>
                <CollabContext.Provider value={collab}>
                  <WorkPlaceContext.Provider value={workPlace}>
                    <ElementHistoryContext.Provider value={elementHistory}>
                      <StatusDotsContext.Provider value={statusDots}>{place}</StatusDotsContext.Provider>
                    </ElementHistoryContext.Provider>
                  </WorkPlaceContext.Provider>
                </CollabContext.Provider>
                </CameFromContext.Provider>
              </LearnContext.Provider>
            </DocsContext.Provider>
          </PaletteRegistryContext.Provider>
          </ReadingContext.Provider>
          </VaultPlaceContext.Provider>
        </FirmwareContext.Provider>
      </div>
      {learn.view != null && printMode === 'closed' && (
        <LearnContext.Provider value={learn.api}>
          <LearnOverlay view={learn.view} onView={learn.setView} onClose={() => learn.setView(null)} />
        </LearnContext.Provider>
      )}
      {activeLesson != null && lessonRun != null && printMode === 'closed' && pickedSave == null && (
        <LearnContext.Provider value={learn.api}>
          <LessonPanel
            lesson={activeLesson}
            step={lessonRun.step}
            doc={doc}
            selectedId={selectedId}
            onAdvance={advanceLesson}
            onTrace={traceForLesson}
            walked={walkedStep === lessonRun.step}
            walk={walkControls}
            side={props.place === 'racks' ? 'left' : 'right'}
          />
        </LearnContext.Provider>
      )}
      {builderOpen && activeLesson == null && !isLessonCopy && printMode === 'closed' && pickedSave == null && (
        <LessonBuilder
          doc={doc}
          selectedId={selectedId}
          canDraw={session.canDraw}
          apply={(next) => session.applyDocChange(next)}
          onPublish={publishLesson}
          onClose={() => setBuilderOpen(false)}
          side={props.place === 'racks' ? 'left' : 'right'}
        />
      )}
      {printMode === 'panel' && printView && (
        <PrintPanel
          designName={designLabel}
          buildJob={buildPackJob}
          hasView={props.place === 'racks'}
          hasInventory={props.place === 'inventory' && inventoryPrintRef.current != null}
          cablesFiltered={shownCableIds != null}
          rackCount={printView.racks.length}
          activeRackLabel={printView.racks.find((r) => r.id === activeRackId)?.label ?? null}
          captureView={captureViewPng}
          onPrint={showPreview}
          onSavePng={(png) => downloadDataUrl(`${designLabel || 'view'}.png`, png)}
          onCancel={closePrint}
          onDownloadXlsx={() => downloadCutSheet('xlsx')}
          onDownloadCsv={() => downloadCutSheet('csv')}
        />
      )}
      {printMode === 'preview' && printJob && <PrintPreview job={printJob} onClose={closePrint} />}
      {shortcutsOpen && <ShortcutsSheet onClose={() => setShortcutsOpen(false)} />}
      {aboutOpen && <AboutSheet onClose={() => setAboutOpen(false)} />}
      {enginesOpen && <ReadingEnginesSheet organisationId={organisationId} designId={designId} onClose={() => setEnginesOpen(false)} onChanged={designEngine.reboot} />}
      {phone && printMode === 'closed' && (
        <PhoneTabs
          place={props.place}
          onPlaceChange={(next) => {
            setScanning(false);
            setAiIdeasOpen(false);
            setWorkOpen(false);
            onPlaceChange(next);
          }}
          onScan={() => {
            setAiIdeasOpen(false);
            setScanMessage(null);
            setScanning(true);
          }}
          scanning={scanning}
          work={
            workTab && {
              on: workTab.on,
              onOpen: () => {
                setScanning(false);
                setAiIdeasOpen(false);
                workTab.onOpen();
              },
            }
          }
          ideas={aiIdeas.open.length}
          ideasOpen={aiIdeasOpen}
          onIdeas={() => {
            setScanning(false);
            setAiIdeasOpen(true);
          }}
        />
      )}
      {phone && aiIdeasOpen && (
        <div className="phone-scan" role="dialog" aria-modal="true" aria-label="AI ideas" ref={ideasSheetRef}>
          <div className="phone-scan__head">
            <span className="phone-scan__title">AI ideas</span>
            <CloseButton className="phone-scan__close" what="AI ideas" onClick={() => setAiIdeasOpen(false)} />
          </div>
          {aiIdeasContent}
        </div>
      )}
      {verify.active && session.doc ? (
        <VerifySheet
          key={verify.active.id}
          doc={session.doc}
          ctx={verifyCtx}
          store={verify.store}
          count={verify.active}
          canDraw={session.canDraw}
          onClose={verify.close}
          onReview={(id) => {
            verify.close();
            goToInventory(formatHash({ ...EMPTY_STATE, kind: 'counts', open: id }));
          }}
        />
      ) : null}
      {verify.offer && !verify.active && !scanning && session.doc ? <VerifyOffer api={verify} doc={session.doc} ctx={verifyCtx} /> : null}
      {scanning && !verify.active && (
        <ScanSheet
          onResult={handleScanned}
          message={scanMessage}
          onClose={() => {
            setScanning(false);
            setScanMessage(null);
          }}
        />
      )}
      <ChangeToast
        doc={doc}
        accountId={accountId}
        undoBatchId={undoCandidates[0]?.id ?? null}
        redoBatchId={redoCandidate?.id ?? null}
        onUndo={handleUndo}
        onRedo={handleRedo}
        suppressed={pickedSave != null || !session.canDraw}
      />
      {sharing && (
        <SharePanel organisationId={organisationId} scopeId={scopeId} designId={designId} title={designLabel} onClose={() => setSharing(false)} />
      )}
    </AiPreviewContext.Provider>
    </PasteGateBoundary>
  );
}
