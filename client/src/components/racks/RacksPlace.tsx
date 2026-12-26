import type { TrailShow } from './trailFilter';
import { useCallback, useContext, useDeferredValue, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { useAiPreview } from '../ai/aiPreview';
import { FIT_CARD_EVENT } from '../drawing/Parts';
import { useSteadyHandlers } from '../drawing/useSteady';
import { askPanel } from '../drawing/Editor';
import { devicePaletteActions } from '../drawing/devicePaletteActions';
import { createShelfChange, takeOutChange } from '../drawing/editorChanges';
import { LINK_SITE_EVENT } from '../drawing/SiteLink';
import { SHOW_DETAILS_EVENT } from '../shell/useRightTab';
import { DEVICE_WORDS, PASTE_NEIGHBOURS, deviceMenuItems, type MenuActions } from '../drawing/contextMenuItems';
import { WriteOffDialog, type WriteOffTarget } from '../inventory/WriteOffDialog';
import { deviceMenuActions, firmwareNeedsVersion as firmwareNeedsVersionOf } from '../drawing/deviceMenuActions';
import { useTermix } from '../termix/useTermix';
import { LabelsPreview } from '../../print/LabelsPreview';
import type { LabelItem } from '../../print/labels';
import { listOverlays } from '../../document/overlays';
import { captureOf } from '../../document/capture';
import { guessModel } from '../../document/guessModel';
import { previewSwapIn } from '../../document/swapModel';
import { completeCable, connectPorts, disconnect, IncompatibleConnectorError, PortAlreadyTerminatedError, type Sheath } from '../../document/cables';
import {
  SURFACE_FORMS,
  createBoard,
  addSketchPort,
  addSketchPortRange,
  createSketchDevice,
  createSurface,
  isSurfaceForm,
  moveChassis,
  movePlacement,
  placeChassis,
  removeChassis,
  resizeShelf,
} from '../../document/commands';
import { openCanvasSpots } from './canvasSpots';
import { requestRename } from '../drawing/NameEdit';
import type { PaletteAction } from '../shell/palette';
import { usePaletteActions } from '../shell/paletteRegistry';
import { viewActions } from '../shell/viewActions';
import { canvasToolRow, zoomButtons } from '../shell/CanvasBar';
import { shortcutText } from '../shell/shortcuts';
import { createLabel, createLine, moveFree, removeFree, setLabel } from '../../document/freeform';
import { FieldValueError, isDeviceRole, setDeviceField } from '../../document/edit';
import { useResumeView } from './useResumeView';
import type { CameraHub } from '../drawing/camera';
import { edgesIn, edgesOut, parseNodeId, type Document } from '../../document/model';
import { tiePlan } from '../../document/portTies';
import { rackDevices, viewOf, type ChassisView, type ClosetView } from '../../document/view';
import { refusalSentence } from '../../engine/mirror';
import { useDesignEngine, useMirrorFor, type DesignEngine } from '../design/useDesignEngine';
import { useDnsActions } from '../design/useDnsActions';
import { useHostnameActions } from '../design/useHostnameActions';
import { useWifiActions } from '../design/useWifiActions';
import { JotView } from '../jot/JotView';
import { BenchView } from '../bench/BenchView';
import { pullOut } from '../bench/benchItems';
import type { BenchItem } from '../bench/benchLayout';
import { ShelfRoom } from './ShelfRoom';
import { deviceChassis, jotPlates, jotSpot, originOf } from '../jot/jotLayout';
import { PasteCard, type PasteState } from '../paste/PasteCard';
import { DockerCard } from '../paste/DockerCard';
import { appliedNotice, containerViews, looksLikeDocker } from '../paste/dockerPaste';
import { readingLine } from '../engines/ReadingEnginesSheet';
import { SuggestCard } from '../suggest/SuggestCard';
import { FolderCard } from '../paste/FolderCard';
import { applyFolder, dragHasFiles, filesFromDrop, planFolder, type FolderFile, type FolderRow } from '../paste/configFolder';
import { createSuggestStore, SuggestContext } from '../suggest/suggestStore';
import { looksLikeFacts } from '../../document/facts';
import { looksLikeMacTable } from '../../document/hosts';
import { looksLikeNeighbours } from '../../document/neighbours';
import type { PastePlatform } from '../../engine/frames';
import { devicePlatform, pastePlatform, platformChoices, previewPaste, worthReading, type PasteChoice } from '../paste/pasteConfig';
import { READ_AS_PASTE } from '../reading/store';
import { countsOfCapture, pastedNotice } from '../paste/pastedNotice';
import { ConfigDrawer } from '../config/ConfigDrawer';
import { canDrawFor, refusalFor, type DesignSession } from '../design/useDesignSession';
import { useFaceDrawing } from '../jot/faceDraw/useFaceDrawing';
import { MultiDevicePanel } from '../drawing/MultiDevicePanel';
import { Drawing, EditorFor, Palette, type NotesActions, type Selection, type TagsActions, type FieldsActions } from '../drawing';
import { holderOf } from '../drawing/editorChanges';
import {
  cableGroupsStorageKey,
  closetCableIdSet,
  closetHiddenCableCount,
  computeCableDraw,
  isCableGroupsFiltered,
  loadCableGroupsState,
  migratedOrDefaultCableGroupsState,
  resolveStoredGroups,
  withAllCablesShown,
  withCableHidden,
  withCableShown,
  withHiddenCablesPruned,
  type StoredCableGroupsState,
} from '../drawing/cableGroups';
import { CableGroupsPopover } from '../drawing/CableGroupsPopover';
import { loadCableView, peekCableView, storeCableView } from '../drawing/cableViewStore';
import { CAMERA_STOPS } from '../drawing/geometry';
import { DiagramDrawing } from '../drawing/DiagramDrawing';
import { NetworkDrawing } from '../drawing/NetworkDrawing';
import { ArrangementSwitch } from '../drawing/ArrangementSwitch';
import { arrangementSpots, placeInArrangement } from '../../document/arrangement';
import { deriveNetworks } from '../../document/networks-derive';
import { NetworkPage, deviceHostname } from '../inventory/NetworksPanel';
import { layerWords } from '../drawing/layerLabels';
import { useLearn } from '../learn/context';
import { learnNotes } from '../learn/learnNotes';
import { layerOn, loadLayers, saveLayers, type LayerId, type LayerSet } from '../drawing/layers';
import { loadDiagramArrangement, loadDiagramStyle, saveDiagramArrangement, saveDiagramStyle, type DiagramArrangement, type DiagramStyle } from '../drawing/diagramStyle';
import { loadCableColour, loadCableStyle, saveCableColour, saveCableStyle, type CableColour, type CableStyle } from '../drawing/cableStyle';
import { LOOKS, LOOK_LABEL, loadLook, saveLook, type Look } from '../drawing/look';
import { Segmented } from '../shell/Segmented';
import { usePhone } from '../phone/usePhone';
import { InsideStop } from '../inside/InsideStop';
import { HypervisorInside } from '../inside/HypervisorInside';
import { hasHypervisorInside } from '../inside/hypervisor';
import { ChecksSurface } from '../checks/ChecksPanel';
import { totalCount } from '../checks/checksModel';
import { MissingLinksChip } from '../drawing/MissingLinksChip';
import { missingLinksOf } from '../drawing/missingLinks';
import { findDevice, findShelf } from '../drawing/lookup';
import { mediaCandidates } from '../checks/checksModel';
import { CheckMarksContext, ChecksContext } from '../checks/checksStore';
import { PlannedMarksContext } from '../checks/PlannedMark';
import { useChecksController } from '../checks/useChecksController';
import { routingMarks, tableLit, tableNames } from '../drawing/routingLens';
import { linksMarks } from '../drawing/linksLens';
import { RoutingContext, type RoutingApi } from '../drawing/RoutingTab';
import { PowerLensContext } from '../drawing/powerFade';
import { FilterChip, type FilterLit } from '../inventory/FilterOnCanvas';
import { powerLensKeys } from '../../document/powerChain';
import { TracePanel } from '../trace/TracePanel';
import { useTraceElsewhere } from '../trace/traceElsewhere';
import { InSideSlot, type SideTab } from '../shell/sideSlot';
import { SaveBanner, type SaveBannerProps } from '../history/SaveBanner';
import { focusToAnswer } from './focusRequest';
import { TraceContext } from '../trace/traceStore';
import { canStep, stepHeading } from '../trace/traceSteps';
import { useTraceController, type TraceEnd } from '../trace/useTraceController';
import { recordFirstSteps, sampleOfDesign } from '../home/firstSteps';
import { sample as sampleSpec } from '../home/sampleNetwork';
import { SampleChip } from '../home/SampleChip';
import { restoreTo } from '../../document/restore';
import { readyQuestions } from '../home/sampleQuestions';
import { PracticeNote, ReadyQuestions, sampleCard } from '../trace/ReadyQuestions';
import { TieCard } from '../ties/TieCard';
import { PlanBand } from '../plans/PlanBand';
import { STAGE_WORD } from '../plans/plansModel';
import { headerText } from '../troubleshoot/troubleModel';
import { saveSheet } from '../inventory/sheetPref';
import { PlansSurface } from '../plans/PlansSurface';
import { PlansContext } from '../plans/plansStore';
import { usePlansController } from '../plans/usePlansController';
import { DeviceIssues } from '../troubleshoot/DeviceIssues';
import { AlsoIn } from './AlsoIn';
import { SelectThing } from '../shell/ThingName';
import { canvasSelectionOf } from '../phone/scan';
import { alsoInOf } from './alsoIn';
import { TroublePanel } from '../troubleshoot/TroublePanel';
import { TroubleContext } from '../troubleshoot/troubleStore';
import { useTroubleController } from '../troubleshoot/useTroubleController';
import type { PathPart, ShellProps } from '../shell/types';
import { withStartAgain } from '../shell/path';
import { Shell } from '../Shell';
import { addFreeBoxDoc, addSurfaceDeviceDoc, duplicateFreeDoc } from './freeActions';
import { addFreeBoxFromTemplateDoc } from './freeActions';
import { addTemplatePorts, placePorts, resetPortPlaces, type PortPlace, type TemplatePort } from '../../document/plate';
import { newUlid } from '../../document/ulid';
import type { DescribedModel } from '../describe/DescribeModel';
import { nameStem, portsSummary } from '../describe/describe';
import { useFaceplateTemplates } from '../jot/faceplateTemplates';
import { NoteAuthorsContext } from '../drawing/noteByline';
import { addRack, createPremises, ensureRackToPlaceInto, nextName } from '../../document/emptyDesign';
import type { PaletteItem } from '../drawing/contract';
import { DEFAULT_FACEPLATES, SKETCH_DEVICE_PALETTE_ITEM, isBoardPaletteItem, isSketchDevicePaletteItem, paletteFromCatalogue, paletteRows } from './palette';
import { highestFreeU, hostnamesOf, nextHostname, rackSpotForPick, racksInPickOrder } from './pick';
import { FirmwareContext } from '../firmware/context';
import type { UpgradeTemplate } from '../firmware/upgradePlan';
import type { IdeaForPlan } from '../../document/plans';
import { deviceOfChassis } from '../../document/firmware';
import './racks.css';
import { SkeletonRacks } from '../ui/Skeleton';
import { useSavedViews } from './useSavedViews';
import { findEdge, findNode } from '../../document/model';
import { colourKeyShown, useCanvasAids } from '../drawing/canvasAids';
import { colourKeyCount } from '../drawing/colourKey';
import { ColourKeyFor } from '../drawing/ColourKey';
import { PortPeek } from '../drawing/PortPeek';
import { QuickCard } from '../drawing/QuickCard';
import { JumpTrail } from './JumpTrail';
import { showAidsFor } from './showAids';
import { selectionName } from './selectionName';
import { useJumpBack } from './useJumpBack';
import { levelsFor } from './jumpTree';
import { EMPTY_HINT, autoOpenEquipment } from './emptyHints';
import { cameraStopAt } from '../drawing/geometry';
import { cameraForStop } from './zoomAim';
import { siteLinkTouching } from '../../document/siteLinks';
import { useAddressLinkFindings } from '../checks/addressLinks';
import { useIpPlanFindings } from '../checks/ipPlanChecks';
import { useSiteLinkFindings } from '../checks/siteLinkChecks';
import { usePlanLoaders } from '../plans/usePlanLoaders';

// `canDrawFor`/`refusalFor` now live in `components/design/useDesignSession.ts`,
// re-exported here unchanged, so the two
// test files that import them from `'./RacksPlace'`
// (`RacksPlace.canDraw.test.ts`, `RacksPlace.edit.test.ts`) keep passing
// without themselves needing to know the logic moved.
export { canDrawFor, refusalFor };

/** Folds every batch added after the first `from` into one, so a placement
 * built from several commands (the device, its spot, its default ports) is
 * one undo step. */
export function oneUndoStep(doc: Document, from: number): Document {
  const added = doc.batches.slice(from);
  if (added.length < 2) return doc;
  const merged = { ...added[0]!, ops: added.flatMap((b) => b.ops) };
  return { ...doc, batches: [...doc.batches.slice(0, from), merged] };
}

/**
 * The `Actor` opts every command `handlePlace`/`handleMove` dispatches is
 * stamped with — the signed-in account's own ulid, the same shape
 * `useDesignSession.ts`'s `handleEdit` already builds from
 * `getSession()?.accountId`. Pulled out as its own named, exported function
 * (rather than an inline ternary at four call sites) so it is a thing this
 * file's own test can call directly: a regression that drops the argument
 * from one of those four calls, or that reintroduces `undefined` for a real
 * signed-in `accountId`, previously landed a batch stamped
 * `document/model.ts`'s `LOCAL_ACTOR` — one nobody could undo (ADR-0053
 * §1/§3) and the Trail could only read as `'local'`
 * (`components/racks/trail.ts`'s `whoLabel`).
 */
export function actorOpts(accountId: string | null): { actor: string } | undefined {
  return accountId != null ? { actor: accountId } : undefined;
}

/** Not a valid formatted node id (`document/model.ts`'s ids are always
 * `<kebab-kind>:<ulid>`) — a sentinel `Drawing` can hand back to `onPlace`
 * that can never collide with a real rack. Stands in for the rack an empty
 * design does not have yet, so there is something to drop the first device
 * onto; see `handlePlace`. */
const PENDING_RACK_ID = 'pending-rack';

const PENDING_RACK_VIEW: ClosetView['racks'][number] = {
  id: PENDING_RACK_ID,
  label: 'Rack 1',
  heightU: 42,
  unitNumbering: 'ascending',
  chassis: [],
  shelves: [],
  freeRuns: [{ fromU: 1, toU: 42 }],
  row: null,
  bay: null,
};

/**
 * ADR-0051 §1 — "+ add a surface". There is no
 * premises editor (`EditorFor`'s own `Selection` has no `'premises'` kind
 * yet) and no separate page header for the Racks place
 * (`shell/types.ts`'s `ShellProps` has no header slot); the rail — this
 * place's one persistent control surface, today just `Palette` — is the
 * nearest thing that exists, so this sits above it. A design with no
 * premises yet gets one alongside the surface (`handleAddSurface`).
 */
function AddSurfaceControl({ onAdd }: { onAdd: (label: string, form: string) => { refused: string } | void }) {
  const [open, setOpen] = useState(false);
  const [label, setLabel] = useState('');
  const [form, setForm] = useState<string>(SURFACE_FORMS[0]);
  const [refusal, setRefusal] = useState<string | null>(null);

  if (!open) {
    return (
      <button type="button" className="canvas-add" onClick={() => setOpen(true)}>
        + Add a surface…
      </button>
    );
  }

  function commit() {
    const result = onAdd(label, form);
    if (result?.refused) {
      setRefusal(result.refused);
      return;
    }
    setRefusal(null);
    setOpen(false);
    setLabel('');
  }

  return (
    // Sign-off ui-r1-rules: a surface, of kind Wall, Floor, Desk or Ceiling; Cancel sits beside the form's own action.
    <div className="canvas-add-form">
      <input placeholder="Name" aria-label="Surface name" value={label} onChange={(e) => setLabel(e.target.value)} />
      <select value={form} aria-label="Kind of surface" onChange={(e) => setForm(e.target.value)}>
        {SURFACE_FORMS.map((f) => (
          <option key={f} value={f}>
            {f.charAt(0).toUpperCase() + f.slice(1)}
          </option>
        ))}
      </select>
      <button type="button" className="btn btn-main" onClick={commit}>
        Add
      </button>
      <button type="button" className="btn btn-quiet" onClick={() => setOpen(false)}>
        Cancel
      </button>
      {refusal != null ? <div className="racks-place__refusal">{refusal}</div> : null}
    </div>
  );
}

export interface RacksPlaceProps extends Omit<ShellProps, 'editor' | 'rail' | 'children'> {
  /** The design's one engine and mirror (`useDesignEngine`, held in DesignPlace). Absent in tests: the place makes its own. */
  engine?: DesignEngine;
  /** The document, the catalogue, the
   * `SaveQueue` and the one `handleEdit` dispatcher — held by
   * `useDesignSession` and mounted exactly once, in `DesignPlace.tsx`,
   * above wherever this component and `InventoryPlace` are chosen between.
   * Neither place calls the hook itself, so switching place remounts only
   * the place component, never the session: nothing reloads, no queued
   * save is lost. */
  session: DesignSession;
  /** Sign-off d49: the Trail's Show on canvas, drawn as tracked changes while no plan is open. */
  trailShow?: TrailShow | null;
  /** The camera's continuous zoom, kept in agreement with the bar's
   * stepped `zoom`/`onZoomIn`/`onZoomOut` by the caller (`App.tsx`) — the
   * same single number, two ways to move it. */
  onZoomChange: (zoom: number) => void;
  /** "Show on rack": `InventoryPlace.tsx`'s
   * caller (`DesignPlace.tsx`) hands in a `Selection` to open already
   * chosen, e.g. the chassis a device row named. Selected the moment the
   * document is ready, with the camera asked to the faceplate stop
   * (`CAMERA_STOPS.faceplate`) the same motion a shelf-occupant open
   * already uses (`Drawing.tsx`'s Motion #10). Absent on every ordinary
   * open — nothing is pre-selected just because a design loaded. */
  initialFocus?: Selection | null;
  /** Sign-off r58: a device menu item (`DEVICE_WORDS`) to run on arrival, handed from Inventory's menu. */
  initialDeviceAction?: { chassisId: string; label: string } | null;
  /** Ids an open AI idea names, and how to open the AI ideas tab, for a device panel's "Also in" (sign-off r60). */
  aiTargets?: ReadonlySet<string>;
  onOpenAiIdeas?: () => void;
  /** Select a thing as if it were clicked, without opening it; a fresh object per ask. */
  selectRequest?: { selection: Selection } | null;
  /** A saved issue to open on arrival ("Show on canvas" on an Inventory issue page); a fresh object per ask. */
  initialIssue?: { id: string } | null;
  /** A relational filter shown on the canvas (d48): its results lit, the rest faded, a chip to clear it. */
  filterLit?: FilterLit | null;
  onClearFilterLit?: () => void;
  /** A firmware upgrade plan to make on arrival (a Firmware page asked); cleared by `onRequestsHandled` once made. */
  initialUpgrade?: { template: UpgradeTemplate } | null;
  /** A plan to open on arrival (a link on the Firmware pages). */
  initialPlan?: { id: string } | null;
  /** A draft plan to make from an AI idea on arrival; `onPlanned` runs once it is made. */
  initialIdeaPlan?: { idea: IdeaForPlan; onPlanned: () => void } | null;
  /** A trace to show, already filled in (a lesson's trace step); a fresh object per ask. */
  traceRequest?: { from: TraceEnd; to: TraceEnd; flowText: string; walk?: boolean } | null;
  /** The learner stepped a requested walk to its last hop (a lesson's trace step with `walk`). */
  onTraceWalked?: () => void;
  /** Where a lesson's walk stands, with its hop controls (null when none is running); the lesson card shows them on a phone. */
  onTraceWalk?: (walk: { hop: number; of: number; heading: string; title: string; why: string; back: () => void; next: () => void } | null) => void;
  onRequestsHandled?: () => void;
  /** "Open in inventory," rendered
   * beside the editor for a selected chassis. Omitted (no button at all)
   * where no caller supplies it, the same "no action, not a disabled one"
   * shape `EditorActions.onSelect` already follows. */
  onOpenInventory?: (chassisId: string) => void;
  /** The signed-in account, stamped on each change as its actor. `null` in the
   * moment between an expired session and the shell noticing. */
  accountId: string | null;
  /** ADR-0053 §5/§6 — Notes, threaded straight into `EditorFor`'s own
   * `actions` below. */
  notesActions: NotesActions;
  /** ADR-0059 — Tags, threaded straight into `EditorFor`'s own `actions`
   * below, `notesActions`'s own shape. */
  tagsActions: TagsActions;
  /** ADR-0062 — custom fields in the canvas panel, the same editor Inventory shows. */
  fieldsActions: FieldsActions;
  /** The rack the current selection resolves to, for the Print panel's
   * "this rack" — `null` when the selection names nothing rack-shaped. */
  onActiveRackChange?: (rackId: string | null) => void;
  /** The History panel, shown in the editor's place, and the line over the canvas while a
   * past save is shown, with its own way back. Absent unless History is open. */
  historyView?: { panel: ReactNode; banner: SaveBannerProps | null };
  /** The cable ids the Cables list shows, or `null` when it shows them all — for "as shown on screen" in print. */
  onShownCablesChange?: (ids: ReadonlySet<string> | null) => void;
  /** The Cables list's own storage key (`fathom.cables.<designId>`), one
   * per design, never the document. */
  designId: string;
  /** What is selected, by element id, for presence (ADR-0063 §12). */
  onSelectedChange?: (id: string | null) => void;
  /** A device was opened (double-click): Home's Recent row remembers it. */
  onDeviceOpened?: (chassisId: string, name: string) => void;
  /** The design as it was first saved: Start again puts the sample back to it (r30-small, ui-r1-sample A). */
  loadFirstSave?: () => Promise<Document>;
}

/**
 * The Racks place for one open design: reads the `Document`/`SaveQueue`
 * `session` prop (shared with `InventoryPlace` over the same design,
 * `DesignPlace.tsx`) and turns every `Drawing`
 * action into a command from `document/commands.ts` followed by a save.
 * Every change saves — the server is where the data lives — through the
 * session's one `SaveQueue`, so a save already running is never joined by a
 * second one for the same design.
 */
/** An engine refusal as a sentence: no code quoting, a capital to start. */
function tidySentence(text: string): string {
  const plain = text.replace(/`/g, '').trim();
  return plain.charAt(0).toUpperCase() + plain.slice(1);
}

const NO_TARGETS: ReadonlySet<string> = new Set();

/** What floats over the drawing: a fit keeps the closet clear of all three. */
const fitCovers = () => ({ tools: canvasToolRow(), zoom: zoomButtons(), card: sampleCard(), hint: document.querySelector('.drawing-empty-hint') });

/** Other words Ctrl K finds a device's actions by. */
const PALETTE_KEYWORDS: Readonly<Record<string, readonly string[]>> = {
  [DEVICE_WORDS.trace]: ['path', 'follow', 'cable'],
  [DEVICE_WORDS.suggestCables]: ['lldp', 'neighbours', 'neighbors', 'cables', 'discover'],
  [DEVICE_WORDS.addPort]: ['connector', 'interface'],
  [DEVICE_WORDS.fitCard]: ['module', 'line card', 'slot', 'linecard', 'nim', 'fpc'],
  [DEVICE_WORDS.duplicate]: ['copy', 'clone'],
  [DEVICE_WORDS.remove]: ['remove', 'delete'],
  [DEVICE_WORDS.writeOff]: ['retire', 'scrap', 'broken', 'sold', 'lost', 'stolen', 'recycle', 'dispose'],
  [DEVICE_WORDS.keepSpare]: ['stock', 'spare', 'store', 'shelf'],
  [DEVICE_WORDS.copyLink]: ['qr', 'url', 'share'],
  [DEVICE_WORDS.printLabel]: ['qr', 'sticker', 'tape'],
  [DEVICE_WORDS.swapModel]: ['model', 'replace', 'catalogue'],
  [DEVICE_WORDS.giveModel]: ['model', 'catalogue'],
  [DEVICE_WORDS.termix]: ['ssh', 'terminal', 'console'],
};

const NO_ROOM_ADD = 'No room in this rack for another device.';

export function RacksPlace(props: RacksPlaceProps) {
  const {
    session,
    onZoomChange,
    initialFocus,
    initialDeviceAction,
    aiTargets,
    onOpenAiIdeas,
    selectRequest,
    initialIssue,
    filterLit,
    onClearFilterLit,
    initialUpgrade,
    initialPlan,
    initialIdeaPlan,
    traceRequest,
    onTraceWalked,
    onTraceWalk,
    onRequestsHandled,
    onOpenInventory,
    accountId,
    notesActions,
    tagsActions,
    fieldsActions,
    onActiveRackChange,
    historyView,
    onShownCablesChange,
    designId,
    onSelectedChange,
    onDeviceOpened,
    loadFirstSave,
    engine,
    trailShow = null,
    ...shellProps
  } = props;
  const { doc, catalogue, loadError, saveRefusal, canDraw, applyDocChange, handleEdit, reloadDesign } = session;
  const [selection, setSelection] = useState<Selection | null>(initialFocus ?? null);
  const selectedId = selection?.id ?? null;
  // Several devices picked together on the canvas (Shift+click or a marquee), edited from one panel.
  const [groupIds, setGroupIds] = useState<string[]>([]);
  const [groupClear, setGroupClear] = useState(0);
  useEffect(() => {
    onSelectedChange?.(selectedId);
  }, [onSelectedChange, selectedId]);
  const resumeView = useResumeView({ accountId, designId, doc, hasFocus: initialFocus != null, selection, setSelection });
  // Rack or Diagram: this person's choice for this design, kept in this browser.
  const phone = usePhone();
  const [look, setLookState] = useState<Look>(() => loadLook(accountId, session.designId));
  useEffect(() => setLookState(loadLook(accountId, session.designId)), [accountId, session.designId]);
  // Set by the first switch, so the Rack look refits on its return.
  const [lookSwitched, setLookSwitched] = useState(false);
  const changeLook = useCallback(
    (next: Look) => {
      setLookState(next);
      setLookSwitched(true);
      saveLook(accountId, session.designId, next);
    },
    [accountId, session.designId],
  );
  // Boxes or Icons in the Diagram look: this person's choice, kept in this browser.
  const [diagramStyle, setDiagramStyleState] = useState<DiagramStyle>(() => loadDiagramStyle(accountId, session.designId));
  useEffect(() => setDiagramStyleState(loadDiagramStyle(accountId, session.designId)), [accountId, session.designId]);
  // The cable style is this person's own, across designs (round 15).
  const [cableStyle, setCableStyleState] = useState<CableStyle>(() => loadCableStyle(accountId));
  useEffect(() => setCableStyleState(loadCableStyle(accountId)), [accountId]);
  const changeCableStyle = useCallback(
    (next: CableStyle) => {
      setCableStyleState(next);
      saveCableStyle(accountId, next);
    },
    [accountId],
  );
  // Every cable in colour, or only the one pointed at: this person's own, like the style.
  const [cableColour, setCableColourState] = useState<CableColour>(() => loadCableColour(accountId));
  useEffect(() => setCableColourState(loadCableColour(accountId)), [accountId]);
  const changeCableColour = useCallback(
    (next: CableColour) => {
      setCableColourState(next);
      saveCableColour(accountId, next);
    },
    [accountId],
  );
  const changeDiagramStyle = useCallback(
    (next: DiagramStyle) => {
      setDiagramStyleState(next);
      saveDiagramStyle(accountId, session.designId, next);
    },
    [accountId, session.designId],
  );
  // By cable or By network in the Diagram look (ADR-0095): this person's choice, kept in this browser. The band
  // selected in By network opens its network's page in the panel.
  const [arrangement, setArrangementState] = useState<DiagramArrangement>(() => loadDiagramArrangement(accountId, session.designId));
  useEffect(() => setArrangementState(loadDiagramArrangement(accountId, session.designId)), [accountId, session.designId]);
  const [bandKey, setBandKey] = useState<string | null>(null);
  // Decision 5: a selected band opens its network's page in the panel, not a quick card (a VPN keeps its own card).
  useEffect(() => {
    if (bandKey != null && !bandKey.startsWith('vpn:')) window.dispatchEvent(new Event(SHOW_DETAILS_EVENT));
  }, [bandKey]);
  const onLensChange = shellProps.onLensChange;
  const changeArrangement = useCallback(
    (next: DiagramArrangement) => {
      setArrangementState(next);
      setBandKey(null);
      saveDiagramArrangement(accountId, session.designId, next);
      // Decision 6: Links is lit on arriving in By network; any other lens can be chosen after.
      if (next === 'by_network') onLensChange?.('links');
    },
    [accountId, session.designId, onLensChange],
  );
  // The Show menu's ticked layers: this person's, this design's, this browser's.
  const [layers, setLayers] = useState<LayerSet>(() => loadLayers(accountId, session.designId));
  useEffect(() => setLayers(loadLayers(accountId, session.designId)), [accountId, session.designId]);
  const toggleLayer = useCallback(
    (id: LayerId) =>
      setLayers((prev) => {
        const next = { ...prev, [id]: !prev[id] };
        saveLayers(accountId, session.designId, next);
        return next;
      }),
    [accountId, session.designId],
  );
  // The Views menu: named camera + Show layers, per person and design, kept in this browser.
  const cameraHub = useRef<CameraHub>({ control: null, pending: null }).current;
  const applyLayers = useCallback(
    (next: LayerSet) => {
      setLayers(next);
      saveLayers(accountId, session.designId, next);
    },
    [accountId, session.designId],
  );
  // Opening a saved view is a step in Jump back's trail; the trail is built further down.
  const jumpMarkView = useRef<(name: string) => void>(() => {});
  const viewsMenu = useSavedViews({ accountId, designId, hub: cameraHub, look, layers, applyLayers, changeLook, setRackCamera: resumeView.setCamera, onWillGo: (name) => jumpMarkView.current(name) });
  // Bumped by the bar's percentage button; the drawing fits every rack.
  const [fitRequest, setFitRequest] = useState(0);
  // A short-lived note over the canvas for a menu action that did nothing
  // visible (no room for a device). Clears itself.
  const [canvasNotice, setCanvasNotice] = useState<string | null>(null);
  useEffect(() => {
    if (canvasNotice == null) return;
    const t = setTimeout(() => setCanvasNotice(null), 5000);
    return () => clearTimeout(t);
  }, [canvasNotice]);
  // The same kind of note for a paste that landed: what was read, in counts. Clears itself.
  const [pastedNote, setPastedNote] = useState<string | null>(null);
  useEffect(() => {
    if (pastedNote == null) return;
    const t = setTimeout(() => setPastedNote(null), 5000);
    return () => clearTimeout(t);
  }, [pastedNote]);

  // "Show on rack" (`InventoryPlace.tsx`): a caller landing here with
  // something already chosen selects it and asks
  // for the faceplate stop the moment the document is ready (an
  // `initialFocus` handed in before `doc` loads waits for it rather than
  // selecting an id `EditorFor` cannot yet resolve to anything). Fires once
  // per distinct `initialFocus` value — `DesignPlace.tsx` gives every "Show
  // on rack" click a fresh object, so identity itself is the "asked again"
  // signal, the same edge-triggered shape `Drawing.tsx`'s own camera moves
  // already use. `doc` is a new object after every change, so the request
  // answered last is kept: a change is not a request (`focusRequest.ts`).
  const [openRequest, setOpenRequest] = useState<{ id: string; view: 'config' | 'inside' } | null>(null);
  // A device on a shelf or a wall has no config drawer to bring the camera to it; the drawing is asked to show it.
  const [showRequest, setShowRequest] = useState<{ deviceId: string } | null>(null);
  const answeredFocus = useRef<Selection | null>(null);
  useEffect(() => {
    const focus = focusToAnswer(initialFocus, doc != null, answeredFocus.current);
    if (focus == null) return;
    answeredFocus.current = focus;
    setSelection(focus);
    if (focus.kind === 'chassis') setOpenRequest({ id: focus.id, view: 'config' });
    if (focus.kind === 'chassis' || focus.kind === 'occupant' || focus.kind === 'fixture') setShowRequest({ deviceId: focus.id });
    onZoomChange(CAMERA_STOPS.faceplate);
    // Edge-triggered on the `initialFocus` object identity and `doc` becoming available;
    // `onZoomChange` is a stable setter from `App.tsx`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialFocus, doc]);
  useEffect(() => {
    if (selectRequest != null) setSelection(selectRequest.selection);
  }, [selectRequest]);

  // ADR-0052 §1/§4: the config drawer's engine, which Checks, Plans, It's down, Trace and the inside stop share.
  // DesignPlace holds it (`useDesignEngine`) so every view uses the one module; a test that renders this place on
  // its own gets one of its own. The drawer and the inside stop load the module only when the document it holds is
  // stale, at the moment they are about to use it; Checks boots it and keeps it current once the document is quiet.
  const ownEngine = useDesignEngine();
  const designEngine = engine ?? ownEngine;
  const { mirrorRef, engineRef, mirrorLoadedDocRef, discardTrapped, ensureMirror, loadInto, loadCostMs } = designEngine;
  const { withMirror, mirrorNow, readFresh, warm } = useMirrorFor(designEngine, doc);
  const wifi = useWifiActions({ doc, canDraw, accountId, applyDocChange, withMirror, organisationId: session.organisationId });
  const hostnames = useHostnameActions({ doc, canDraw, accountId, applyDocChange, withMirror });
  const dns = useDnsActions({ doc, canDraw, accountId, applyDocChange, withMirror });
  const linkFindings = useSiteLinkFindings(doc, session.organisationId, session.designId);
  const planChecks = useIpPlanFindings(doc, session.organisationId, session.designId);
  const addressFindings = useAddressLinkFindings(doc, canDraw ? applyDocChange : undefined, accountId ?? undefined);
  const extraFindings = useMemo(() => [...linkFindings, ...planChecks.findings, ...addressFindings], [linkFindings, planChecks.findings, addressFindings]);
  const planAside = useMemo(
    () =>
      planChecks.ignored > 0
        ? { text: `${planChecks.ignored} IP plan ${planChecks.ignored === 1 ? 'finding' : 'findings'} ignored in this browser`, action: { label: 'Show again', run: async () => planChecks.unignore() } }
        : null,
    [planChecks],
  );
  const checks = useChecksController({ doc, boot: ensureMirror, mirrorNow, loadCostMs, extra: extraFindings, aside: planAside });
  // Maintenance plans (ADR-0061 round 7): the same engine and mirror; every command goes through applyDocChange.
  const redact = useCallback(() => {
    const engine = engineRef.current;
    return engine == null ? null : (t: string) => engine.redactText(t).text;
  }, [engineRef]);
  const planLoaders = usePlanLoaders(session.organisationId, session.designId);
  const plans = usePlansController({
    doc,
    boot: ensureMirror,
    mirrorNow,
    loadCostMs,
    redact,
    applyDocChange,
    actor: actorOpts(accountId),
    authorName: shellProps.account?.initials,
    canEdit: canDraw,
    // Sign-off r73: the checks after the work read Fathom's own Checks; Troubleshoot opens It's down from a step.
    findings: checks.result?.findings ?? null,
    onTroubleshoot: (from) => troubleRef.current?.start(from.deviceId, { stepId: from.stepId, said: from.said }),
    onOpenIssue: (id) => troubleRef.current?.openIssue(id),
    // What open orders hold, and work in other designs, show beside the plan's other work.
    ...planLoaders,
    designId: session.designId,
    trailShow,
  });
  // "It's down" (ADR-0061 troubleshooting): the draft stays in memory; Plan a fix opens the plan in the plans surface.
  const trouble = useTroubleController({
    doc,
    boot: ensureMirror,
    mirrorNow,
    redact,
    applyDocChange,
    actor: actorOpts(accountId),
    authorName: shellProps.account?.initials,
    canEdit: canDraw,
    openPlan: (id) => {
      plans.openPlan(id);
      plans.setPanelOpen(true);
    },
    foldPlans: () => plans.setPanelOpen(false),
  });
  // The plans controller is made first and reaches It's down through this.
  const troubleRef = useRef<typeof trouble | null>(null);
  troubleRef.current = trouble;
  const issueHandled = useRef<unknown>(null);
  useEffect(() => {
    if (initialIssue == null || doc == null || issueHandled.current === initialIssue) return;
    issueHandled.current = initialIssue;
    trouble.openIssue(initialIssue.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once per ask: the object's identity is the signal
  }, [initialIssue, doc]);

  // Firmware asks (the Firmware pages, or a device's firmware row): make or open the plan once, then say so.
  const firmware = useContext(FirmwareContext);
  const upgradeHandled = useRef<unknown>(null);
  useEffect(() => {
    if (initialUpgrade == null || doc == null || upgradeHandled.current === initialUpgrade) return;
    upgradeHandled.current = initialUpgrade;
    void plans.planFirmware(initialUpgrade.template).then(() => onRequestsHandled?.());
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once per ask: the object's identity is the signal
  }, [initialUpgrade, doc]);
  const planHandled = useRef<unknown>(null);
  useEffect(() => {
    if (initialPlan == null || doc == null || planHandled.current === initialPlan) return;
    planHandled.current = initialPlan;
    plans.openPlan(initialPlan.id);
    plans.setPanelOpen(true);
    onRequestsHandled?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once per ask: the object's identity is the signal
  }, [initialPlan, doc]);
  const ideaHandled = useRef<unknown>(null);
  useEffect(() => {
    if (initialIdeaPlan == null || doc == null || ideaHandled.current === initialIdeaPlan) return;
    ideaHandled.current = initialIdeaPlan;
    void plans.planIdea(initialIdeaPlan.idea).then((made) => {
      if (made) initialIdeaPlan.onPlanned();
      onRequestsHandled?.();
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once per ask: the object's identity is the signal
  }, [initialIdeaPlan, doc]);
  const planFirmwareFor = useCallback(
    (chassisId: string) => {
      const dev = doc ? deviceOfChassis(doc, chassisId) : null;
      if (dev) firmware?.planUpgrade([dev]);
    },
    [doc, firmware],
  );
  const firmwareNeedsVersion = useCallback((chassisId: string) => firmwareNeedsVersionOf(doc, chassisId), [doc]);

  const selectedChassisId = selection?.kind === 'chassis' ? selection.id : null;

  // First need: a chassis is selected at all (the faceplate/inside stops
  // are a further zoom on the same selection, not a separate action) —
  // warms the engine so the drawer or the inside stop, whichever the
  // camera reaches next, does not wait on a fresh boot. Best-effort: a
  // refusal here surfaces instead from `handlePasteInto`, the one place
  // this session actually acts on the module's reply.
  useEffect(() => {
    if (selectedChassisId == null) return;
    warm().catch(() => {});
  }, [selectedChassisId, warm]);

  const [pasteRefusal, setPasteRefusal] = useState<string | null>(null);
  // ADR-0052 §1: "the drawer's gutter lights the port it built" — hover and
  // a click both name a line's own port label; hover wins while it is
  // active (UI-SPEC "Config": "click a line and the port it built lights"),
  // the last click stays lit once the pointer leaves.
  const [hoverPortLabel, setHoverPortLabel] = useState<string | null>(null);
  const [selectedLinePortLabel, setSelectedLinePortLabel] = useState<string | null>(null);
  const litPortLabel = hoverPortLabel ?? selectedLinePortLabel;

  // All three are facts about ONE device's own drawer — a refusal from the
  // last chassis's paste, a line hovered or clicked in the last chassis's
  // own capture — and none of them names the device they are about. Left
  // alone across a selection change, the next chassis's drawer would show
  // the previous one's refusal, or light a port on this chassis for a line
  // that only ever built something on the last one (the normal case for two
  // devices sharing a port label like `ge-0/0/0`). Reset the moment the
  // selected chassis itself changes, not only at design load or paste time.
  useEffect(() => {
    setPasteRefusal(null);
    setHoverPortLabel(null);
    setSelectedLinePortLabel(null);
  }, [selectedChassisId]);

  // The drawer's paste asks "which device is this from?" only when the device has no platform of its own
  // and the engine cannot tell; the text is held for that one question and dropped on any other outcome.
  const [drawerAsk, setDrawerAsk] = useState<{ deviceId: string; text: string; candidates: PastePlatform[] } | null>(null);
  // The device whose tie list is open: after a paste onto it, or from a trace or troubleshooting stop.
  const [tieFor, setTieFor] = useState<string | null>(null);
  const handlePasteInto = useCallback(
    (deviceId: string, text: string, platform?: PastePlatform) => {
      setPasteRefusal(null);
      setDrawerAsk(null);
      // Read with what the server serves this design now (`readFresh`); kept only once that is settled.
      readFresh((mirror) => mirror.pasteInto(deviceId, text, platform ?? (doc ? devicePlatform(doc, deviceId) : null) ?? undefined, accountId ?? undefined).doc)
        .then((nextDoc) => {
          // Door three, ADR-0052 §4: "the human answer ADR-0010 asks for" —
          // `pasteInto`'s own reply already carries `PasteResult`, but the
          // drawer's own gutter (built/kept/destroyed) is derived from the
          // saved document's own provenance on reopen (`document/capture.ts`'s
          // `captureOf`, ADR-0052 §3) rather than kept from this reply, so
          // only the `Document` it returns is used here.
          // The module holds exactly this document only when the paste was left as `LOCAL`'s: its own
          // `OP_EXPORT_PLAIN` is what `nextDoc` was read back from (`mirror.ts`'s `pasteInto`), so the next
          // call to reach for the mirror need not pay `writePlain`/`loadPlain` again. Once `nextDoc` names
          // the signed-in account on what the paste wrote, the module's copy still says `LOCAL`, so the next
          // call loads this one in first.
          mirrorLoadedDocRef.current = accountId == null ? nextDoc : null;
          applyDocChange(nextDoc);
          const pasted = captureOf(nextDoc, deviceId);
          if (pasted != null) setPastedNote(pastedNotice(countsOfCapture(pasted)));
          if ((tiePlan(nextDoc, deviceId)?.rows.length ?? 0) > 0) setTieFor(deviceId);
        })
        // `mirror.ts`'s own `refusalSentence` — the one place an
        // `EngineError`'s code is read into the drawer's own sentence
        // (ADR-0052 §5's amendment on a second paste, among others); this
        // file's own `describeError` is for the server's refusals, a
        // different vocabulary.
        .catch((error: unknown) => {
          const candidates = platformChoices(error);
          if (candidates !== null) setDrawerAsk({ deviceId, text, candidates });
          else setPasteRefusal(refusalSentence(error));
        });
    },
    [readFresh, applyDocChange, doc, mirrorLoadedDocRef, accountId],
  );

  // ADR-0052 §5 — "when a chassis is selected
  // at the faceplate stop and canDraw or a capture exists." `Drawing.tsx`
  // decides WHEN this runs (a chassis selected, the camera at the
  // faceplate stop); this decides WHAT it draws — the real `ConfigDrawer`
  // when either half of that "or" holds, `null` (nothing mounts, no dim)
  // otherwise, mirroring `captureOf`'s own read of `doc`'s provenance
  // rather than the paste reply this session just got (ADR-0052 §3: "on
  // reopen the gutter is derived from provenance spans... never stored
  // twice" — true of every render, not only a reopen).
  const renderConfigDrawer = useCallback(
    (chassis: ChassisView) => {
      const capture = doc != null ? captureOf(doc, chassis.deviceId) : null;
      if (!canDraw && capture == null) return null;
      return (
        // Keyed to the device: `Drawing.tsx` mounts this at the same
        // position under the faceplate regardless of which chassis is
        // selected, so with no key React would keep the previous device's
        // `ConfigDrawer` instance (and therefore its own paste-box state)
        // mounted across a selection change. A fresh key forces a fresh
        // instance — a fresh, empty paste box — every time the selected
        // device changes.
        <ConfigDrawer
          key={chassis.deviceId}
          chassis={chassis}
          capture={capture}
          canDraw={canDraw}
          onPaste={(text) => handlePasteInto(chassis.deviceId, text)}
          onLineHover={setHoverPortLabel}
          onLineSelect={setSelectedLinePortLabel}
          refusal={pasteRefusal}
        />
      );
    },
    [doc, canDraw, handlePasteInto, pasteRefusal],
  );

  // ADR-0051 "Inside a box" — `mirror.inside`
  // is synchronous once the module holds the document (`Mirror`'s own
  // contract), but the module itself may still be booting the first time a
  // chassis reaches this stop — `mirrorRef.current == null` then, and
  // nothing renders rather than call a method on a mirror that is not
  // there yet; the engine's `version` bump (`useDesignEngine`) is what asks this to run
  // again the moment it is.
  const renderInsideStop = useCallback(
    (chassis: ChassisView) => {
      // A hypervisor's inside is drawn from the design itself: its bridges and guests (ADR-0103).
      if (doc != null && hasHypervisorInside(doc, chassis.deviceId)) return <HypervisorInside doc={doc} chassis={chassis} litPortLabel={litPortLabel} />;
      if (mirrorRef.current == null) return null;
      // Loaded on demand, the same reference-equality dedupe `withMirror`
      // above uses: this stop needs the module in step with `doc` right
      // now, synchronously (`Mirror.inside` has no async door to await
      // one), but only pays the reload when the module is actually stale.
      // A trapped or refused mirror is dropped, never thrown from a render: the discard is deferred
      // (it sets state) and the stop shows nothing until the next need boots another.
      const mirror = mirrorRef.current;
      const discardLater = () =>
        queueMicrotask(() => {
          if (mirrorRef.current === mirror) discardTrapped();
        });
      try {
        if (doc != null && mirrorLoadedDocRef.current !== doc) loadInto(mirror, doc, discardLater);
        const faces = mirror.inside(chassis.deviceId);
        return <InsideStop chassis={chassis} faces={faces} litPortLabel={litPortLabel} onPasteConfig={canDraw ? () => setOpenRequest({ id: chassis.id, view: 'config' }) : undefined} />;
      } catch {
        discardLater();
        return null;
      }
    },
    [litPortLabel, doc, loadInto, discardTrapped, canDraw, mirrorRef, mirrorLoadedDocRef],
  );

  const realView = useMemo<ClosetView>(
    () => (doc ? viewOf(doc, catalogue) : { premisesId: '', racks: [], cables: [], rows: [], surfaces: [], unplaced: [], free: [], lines: [], labels: [] }),
    [doc, catalogue],
  );
  // An AI idea the ideas panel is showing, made on a copy: the shelf view draws a shelf as the idea would leave it.
  const aiShown = useAiPreview();
  const proposedView = useMemo<ClosetView | undefined>(() => (aiShown.doc != null ? viewOf(aiShown.doc, catalogue) : undefined), [aiShown.doc, catalogue]);

  // An empty design (no premises yet, or a premises with no racks) has
  // nothing to drop a device onto — this stand-in rack gives it one. It is
  // never written to the document; `handlePlace` mints the real Premises
  // and Rack (`ensureRackToPlaceInto`) only when something is actually
  // dropped onto it, never on load.
  const displayView = useMemo<ClosetView>(
    () =>
      realView.racks.length > 0 || realView.free.length > 0 || realView.labels.length > 0
        ? realView
        : {
            premisesId: realView.premisesId,
            racks: [PENDING_RACK_VIEW],
            cables: realView.cables,
            rows: [{ label: null, racks: [PENDING_RACK_VIEW] }],
            surfaces: realView.surfaces,
            unplaced: realView.unplaced,
            free: realView.free,
            lines: realView.lines,
            labels: realView.labels,
          },
    [realView],
  );
  const words = useMemo(() => layerWords(doc, displayView, layers), [doc, displayView, layers]);
  // The Routing lens (sign-off r101): routed against switched, on the same boxes.
  const routing = useMemo(() => (shellProps.lens === 'routing' ? routingMarks(doc, displayView) : undefined), [shellProps.lens, doc, displayView]);
  // The Links lens (r109): VLAN colours, hollow trunks and weight by speed, drawn in the Diagram look.
  const links = useMemo(() => (shellProps.lens === 'links' && look === 'diagram' ? linksMarks(doc, displayView) : undefined), [shellProps.lens, look, doc, displayView]);
  // The Routing lens's table picker (r101): one table lit, the rest faded; a trace walks in it.
  const [pickedTable, setPickedTable] = useState<string | null>(null);
  const tableChoice = useMemo(() => {
    if (shellProps.lens !== 'routing' || doc == null) return undefined;
    const names = tableNames(doc, displayView);
    if (names.length === 0) return undefined;
    const current = pickedTable != null && names.includes(pickedTable) ? pickedTable : 'default';
    return { names, current, lit: tableLit(doc, displayView, current), onPick: setPickedTable };
  }, [shellProps.lens, doc, displayView, pickedTable]);
  const learn = useLearn();
  const learnExplainers = learn?.explainers;
  const notes = useMemo(
    () => (layerOn(layers, 'learn') && learnExplainers != null ? learnNotes(doc, displayView, learnExplainers) : undefined),
    [doc, displayView, layers, learnExplainers],
  );
  const vpns = useMemo(() => (doc != null && layerOn(layers, 'vpns') ? listOverlays(doc) : undefined), [doc, layers]);
  const byNetwork = look === 'diagram' && arrangement === 'by_network';
  const netDerived = useMemo(() => (doc != null && byNetwork ? deriveNetworks(doc) : null), [doc, byNetwork]);
  const netOverlays = useMemo(() => (doc != null && byNetwork ? listOverlays(doc) : []), [doc, byNetwork]);
  const netSpots = useMemo(() => (doc != null && byNetwork ? arrangementSpots(doc, 'by_network') : new Map<string, { x: number; y: number }>()), [doc, byNetwork]);
  const netHostname = useCallback((deviceId: string) => (doc == null ? '' : deviceHostname(doc, deviceId)), [doc]);
  const placeByNetwork = useCallback(
    (moves: { id: string; x: number; y: number }[]) => {
      if (doc != null) applyDocChange(placeInArrangement(doc, 'by_network', moves, actorOpts(accountId)));
    },
    [doc, applyDocChange, accountId],
  );

  // The Cables list, each person's own per design. With an organisation it lives on the server
  // (sign-off r114, `cableViewStore.ts`); the first render draws the memory copy when there is one
  // (switching back to a design), else the empty state, which draws exactly what the default
  // (every group unticked) draws. Nothing is written until the server has answered, so a default
  // never overwrites a list saved from another browser.
  const EMPTY_CABLE_GROUPS_STATE: StoredCableGroupsState = { groups: [], none: false, hiddenCableIds: [] };
  const cableOrg = session.organisationId ?? null;
  const [cableGroupsDesignId, setCableGroupsDesignId] = useState(designId);
  const [cableGroupsState, setCableGroupsStateRaw] = useState<StoredCableGroupsState>(
    () => peekCableView(cableOrg, designId) ?? EMPTY_CABLE_GROUPS_STATE,
  );
  const [cableGroupsNeedsDefault, setCableGroupsNeedsDefault] = useState(() => peekCableView(cableOrg, designId) == null);
  const [cableViewReady, setCableViewReady] = useState(cableOrg === null);
  const [cableViewOnServer, setCableViewOnServer] = useState(false);

  // Switching design without remounting this component: reset during
  // render, the moment the prop itself changes, rather than one render
  // late through an effect — the same "derived state" pattern React's own
  // docs give for a prop-keyed reset.
  if (designId !== cableGroupsDesignId) {
    setCableGroupsDesignId(designId);
    const known = peekCableView(cableOrg, designId);
    setCableGroupsStateRaw(known ?? EMPTY_CABLE_GROUPS_STATE);
    setCableGroupsNeedsDefault(known == null);
    setCableViewReady(cableOrg === null);
  }

  useEffect(() => {
    if (cableOrg === null) {
      setCableViewOnServer(false);
      setCableViewReady(true);
      return;
    }
    let live = true;
    void loadCableView(cableOrg, designId).then(({ state, server }) => {
      if (!live) return;
      setCableViewOnServer(server);
      if (state) setCableGroupsStateRaw(state);
      setCableGroupsNeedsDefault(state == null);
      setCableViewReady(true);
    });
    return () => {
      live = false;
    };
  }, [cableOrg, designId]);

  const persistCableGroups = useCallback(
    (next: StoredCableGroupsState) => {
      if (cableViewReady) storeCableView(cableOrg, designId, next, cableViewOnServer);
    },
    [cableViewReady, cableOrg, designId, cableViewOnServer],
  );

  useEffect(() => {
    if (!cableGroupsNeedsDefault || !cableViewReady || doc == null) return;
    const initial = migratedOrDefaultCableGroupsState(displayView);
    setCableGroupsStateRaw(initial);
    persistCableGroups(initial);
    setCableGroupsNeedsDefault(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `displayView` is read fresh at the one moment this runs (doc arriving, or nothing stored for this design); it is not meant to re-run on every later view change.
  }, [doc, designId, cableGroupsNeedsDefault, cableViewReady]);

  // Two tabs open on the same design, kept in this browser: another tab's
  // own save fires a `storage` event in this one: take its state rather
  // than keep drawing a filter this tab's own click never made. A list on
  // the server is read afresh when the design opens.
  useEffect(() => {
    if (cableViewOnServer) return;
    const key = cableGroupsStorageKey(designId);
    function onStorage(event: StorageEvent): void {
      if (event.key !== key) return;
      const next = loadCableGroupsState(designId);
      if (next) setCableGroupsStateRaw(next);
    }
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, [designId, cableViewOnServer]);

  const setCableGroupsState = useCallback(
    (next: StoredCableGroupsState) => {
      setCableGroupsStateRaw(next);
      persistCableGroups(next);
    },
    [persistCableGroups],
  );

  // A hidden id whose cable no longer exists anywhere in the design drops
  // here, once; a stored group that stops resolving drops in
  // `resolveStoredGroups` itself. Either dropping something is what makes
  // `effectiveCableGroupsState` differ from the raw stored value below —
  // the effect right after persists that drop, once, rather than on every
  // render.
  const existingCableIds = useMemo(() => new Set(displayView.cables.map((c) => c.id)), [displayView.cables]);
  const prunedCableGroupsState = useMemo(
    () => withHiddenCablesPruned(cableGroupsState, existingCableIds),
    [cableGroupsState, existingCableIds],
  );
  const { state: effectiveCableGroupsState, rows: resolvedCableGroupRows } = useMemo(
    () => (doc ? resolveStoredGroups(doc, displayView, prunedCableGroupsState) : { state: prunedCableGroupsState, rows: [], droppedRefKeys: [] }),
    [doc, displayView, prunedCableGroupsState],
  );
  useEffect(() => {
    if (effectiveCableGroupsState !== cableGroupsState) {
      setCableGroupsStateRaw(effectiveCableGroupsState);
      persistCableGroups(effectiveCableGroupsState);
    }
  }, [effectiveCableGroupsState, cableGroupsState, persistCableGroups]);

  const tickedCableGroups = useMemo(
    () => resolvedCableGroupRows.filter((r) => r.stored.on).map((r) => r.resolved),
    [resolvedCableGroupRows],
  );
  const closetCableIds = useMemo(() => closetCableIdSet(displayView), [displayView]);
  const hiddenCableIdSet = useMemo(() => new Set(effectiveCableGroupsState.hiddenCableIds), [effectiveCableGroupsState.hiddenCableIds]);
  const cableDraw = useMemo(
    () => computeCableDraw([...closetCableIds], hiddenCableIdSet, effectiveCableGroupsState.none, tickedCableGroups),
    [closetCableIds, hiddenCableIdSet, effectiveCableGroupsState.none, tickedCableGroups],
  );
  // The Rack look has no words on its lines; the lens dashes its switched cables there.
  const rackDashed = useMemo(() => (routing == null ? cableDraw.dashedIds : new Set([...cableDraw.dashedIds, ...routing.switched])), [routing, cableDraw.dashedIds]);
  const cablesGroupsSummary = isCableGroupsFiltered(effectiveCableGroupsState)
    ? `${cableDraw.drawnIds.size} of ${closetCableIds.size}`
    : null;
  const cablesFiltered = isCableGroupsFiltered(effectiveCableGroupsState);
  useEffect(() => {
    onShownCablesChange?.(cablesFiltered ? cableDraw.drawnIds : null);
  }, [onShownCablesChange, cablesFiltered, cableDraw]);
  const hiddenCablesInClosetCount = closetHiddenCableCount(displayView, effectiveCableGroupsState.hiddenCableIds);

  const handleToggleCableHidden = useCallback(
    (cableId: string) => {
      setCableGroupsState(
        effectiveCableGroupsState.hiddenCableIds.includes(cableId)
          ? withCableShown(effectiveCableGroupsState, cableId)
          : withCableHidden(effectiveCableGroupsState, cableId),
      );
    },
    [effectiveCableGroupsState, setCableGroupsState],
  );
  const handleIsCableHidden = useCallback(
    (cableId: string) => effectiveCableGroupsState.hiddenCableIds.includes(cableId),
    [effectiveCableGroupsState],
  );
  const handleShowAllHiddenCables = useCallback(
    () => setCableGroupsState(withAllCablesShown(effectiveCableGroupsState)),
    [effectiveCableGroupsState, setCableGroupsState],
  );

  const cablesGroupsPopover =
    doc != null ? (
      <CableGroupsPopover
        doc={doc}
        view={displayView}
        state={effectiveCableGroupsState}
        rows={resolvedCableGroupRows}
        onStateChange={setCableGroupsState}
        drawnCount={cableDraw.drawnIds.size}
        totalCount={closetCableIds.size}
        onShowAllHidden={handleShowAllHiddenCables}
      />
    ) : undefined;

  // Path trace (ADR-0061 item 9): the same module; opened from a device's right-click.
  const trace = useTraceController({ doc, view: realView, boot: ensureMirror, mirrorNow, table: tableChoice?.current ?? null });
  // The device panel's Routing tab, while the Routing lens is lit (sign-off r101).
  // MOD-7: the Power lens keeps a selected device's power chain lit (`powerFade.tsx`).
  const powerKeys = useMemo(() => {
    if (shellProps.lens !== 'power' || doc == null || selectedChassisId == null) return null;
    const deviceId = edgesIn(doc, selectedChassisId, 'HasChassis')[0]?.from;
    return deviceId == null ? null : powerLensKeys(doc, deviceId);
  }, [shellProps.lens, doc, selectedChassisId]);
  const routingApi = useMemo((): RoutingApi | null => (doc == null ? null : { lit: shellProps.lens === 'routing', doc, applyDocChange: canDraw ? applyDocChange : undefined }), [doc, shellProps.lens, canDraw, applyDocChange]);
  // A traced path that crosses a link between sites offers to continue there (ADR-0079 decision 5).
  const traceContinuation = useMemo(() => {
    if (doc == null || trace.result == null) return null;
    const link = siteLinkTouching(doc, trace.result.hops.flatMap((h) => h.nodes));
    return link ? { label: link.label, far: link.far } : null;
  }, [doc, trace.result]);
  // An address this design does not hold: which other sites do (r96 round 2, the estate index).
  const traceElsewhere = useTraceElsewhere(session.organisationId, session.designId, trace.result);
  const traceHandled = useRef<unknown>(null);
  const walkAsked = useRef(false);
  // The trace on screen is a lesson's walk: only then does reaching its last hop tell the lesson.
  const walkIsLessons = useRef(false);
  useEffect(() => {
    if (traceRequest == null || traceHandled.current === traceRequest) return;
    traceHandled.current = traceRequest;
    trace.openWith(traceRequest.from, traceRequest.to, traceRequest.flowText);
    walkAsked.current = traceRequest.walk === true;
    walkIsLessons.current = traceRequest.walk === true;
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once per ask: the object's identity is the signal
  }, [traceRequest]);
  // A walked lesson step: Step through starts once the answer is in, and the lesson hears when it reaches the last hop.
  useEffect(() => {
    if (!walkAsked.current || trace.pending || !canStep(trace.result)) return;
    walkAsked.current = false;
    trace.startSteps();
  }, [trace]);
  const walkedToEnd = trace.stepping != null && trace.stepping.at.position === trace.stepping.steps.length - 1;
  const stepHop = trace.stepping != null && walkIsLessons.current ? trace.stepping.at.position + 1 : 0;
  const stepCount = trace.stepping?.steps.length ?? 0;
  const { nextStep: walkNext, backStep: walkBack } = trace;
  // The words are the trace panel's own: its step heading and the hop's title and why.
  const walkStep = trace.stepping != null && trace.result != null && stepHop > 0 ? trace.stepping.step : null;
  const walkHeading = walkStep != null && trace.result != null ? stepHeading(trace.result, walkStep) : '';
  const walkTitle = walkStep?.hop.title ?? '';
  const walkWhy = walkStep?.hop.why ?? '';
  useEffect(() => {
    onTraceWalk?.(stepHop > 0 ? { hop: stepHop, of: stepCount, heading: walkHeading, title: walkTitle, why: walkWhy, back: walkBack, next: walkNext } : null);
  }, [stepHop, stepCount, walkHeading, walkTitle, walkWhy, walkBack, walkNext, onTraceWalk]);
  useEffect(() => {
    if (walkedToEnd && walkIsLessons.current) onTraceWalked?.();
  }, [walkedToEnd, onTraceWalked]);

  // Getting started (r15-start): Home's five first steps tick from what the person does here.
  const traced = trace.result != null && trace.result.hops.length > 0;
  useEffect(() => {
    recordFirstSteps(accountId, designId, doc, traced);
  }, [accountId, designId, doc, traced]);

  // A sample offers the questions it was made to answer (card nu-vlan A); a design of the person's own does not.
  // The practice lab instead says how many mistakes Checks will find (card nu-why A).
  const fromSample = useMemo(() => {
    const id = sampleOfDesign(accountId, designId);
    try {
      return id != null ? sampleSpec(id) : null;
    } catch {
      return null;
    }
  }, [accountId, designId]);
  const isSample = sampleOfDesign(accountId, designId) != null;
  const questions = useMemo(() => (fromSample != null && doc != null ? readyQuestions(doc, [fromSample]) : []), [fromSample, doc]);
  const planted = fromSample?.mistakes?.length ?? 0;
  // Start again (r30-small, moved to the design's menu by ui-r1-sample A): one new save that puts back what the first
  // save held; History keeps the rest.
  const docNowRef = useRef(doc);
  docNowRef.current = doc;
  const resetSample = async () => {
    if (loadFirstSave == null || accountId == null) return;
    const first = await loadFirstSave();
    const current = docNowRef.current;
    if (current == null) return;
    applyDocChange(restoreTo(current, first, 'Started the sample again', { actor: accountId, now: Date.now() }));
  };

  // Resolves the current selection to a rack id, however it was reached;
  // anything not rack-shaped reports `null`.
  useEffect(() => {
    if (!onActiveRackChange) return;
    if (selection == null) {
      onActiveRackChange(null);
      return;
    }
    if (selection.kind === 'rack') {
      onActiveRackChange(selection.id);
      return;
    }
    if (selection.kind === 'chassis') {
      for (const rack of realView.racks) {
        if (rackDevices(rack).some((c) => c.id === selection.id)) {
          onActiveRackChange(rack.id);
          return;
        }
      }
      onActiveRackChange(null);
      return;
    }
    if (selection.kind === 'shelf' || selection.kind === 'occupant') {
      for (const rack of realView.racks) {
        const hit = rack.shelves.some(
          (shelf) => shelf.id === selection.id || shelf.occupants.some((o) => o.id === selection.id),
        );
        if (hit) {
          onActiveRackChange(rack.id);
          return;
        }
      }
    }
    onActiveRackChange(null);
  }, [selection, realView, onActiveRackChange]);

  const handlePlace = useCallback(
    (rackId: string, catalogueRef: { vendor: string; model: string; role?: string; ports?: readonly TemplatePort[]; nameStem?: string }, positionU: number) => {
      if (doc == null) return;
      // ADR-0053 §3, same stamp `useDesignSession.ts`'s `handleEdit` gives
      // every field write — every command dispatched from here (creating a
      // premises/rack to drop the first device into, placing or moving a
      // chassis) is stamped with the signed-in account's ulid too, so its
      // provenance names who really made it rather than falling through to
      // `document/model.ts`'s `LOCAL_ACTOR` read-side sentinel (undoable by
      // nobody — ADR-0053's "you undo your own changes" has no "you" for
      // that stamp).
      const opts = actorOpts(accountId);

      // ADR-0051 §1/§2 — the palette's own two
      // extra rows (`racks/palette.ts`'s `SKETCH_DEVICE_PALETTE_ITEM`/
      // `BOARD_PALETTE_ITEM`) are told apart from a real catalogue drop by
      // vendor alone, before either ever reaches the `catalogue.find` below.
      if (isSketchDevicePaletteItem(catalogueRef)) {
        let working = doc;
        let targetRackId = rackId;
        if (rackId === PENDING_RACK_ID) {
          const ensured = ensureRackToPlaceInto(working, realView.premisesId === '' ? null : realView.premisesId, opts);
          working = ensured.doc;
          targetRackId = ensured.rackId;
        }
        try {
          // `createSketchDevice` returns a `Document` only, like every
          // command in `document/commands.ts` — the fresh `Chassis` id is
          // found the same way `document/emptyDesign.ts`'s own
          // `ensureRackToPlaceInto` finds a fresh `Rack`: diffing
          // `doc.nodes` against the ids that existed before the call.
          const beforeIds = new Set(working.nodes.map((n) => n.id));
          // A common device (ADR-0060 decision 4) arrives named, such as router-1, with its role set.
          const role = catalogueRef.role !== undefined && isDeviceRole(catalogueRef.role) ? catalogueRef.role : null;
          const stem = catalogueRef.nameStem ?? role;
          const withDevice = createSketchDevice(
            working,
            stem !== null ? { ...(opts ?? {}), hostname: nextHostname(hostnamesOf(working), stem) } : (opts ?? {}),
          );
          const chassisNode = withDevice.nodes.find((n) => !beforeIds.has(n.id) && parseNodeId(n.id).kind === 'Chassis');
          if (!chassisNode) return;
          let placed = movePlacement(withDevice, chassisNode.id, { kind: 'rack', rackId: targetRackId, positionU, face: 'front' }, opts);
          const deviceNode = role !== null ? withDevice.nodes.find((n) => !beforeIds.has(n.id) && parseNodeId(n.id).kind === 'Device') : undefined;
          if (role !== null && deviceNode) placed = setDeviceField(placed, deviceNode.id, 'role', role, opts);
          // A described device (`describe/`) brings its own ports instead of the role's usual ones.
          if (catalogueRef.ports !== undefined) {
            if (catalogueRef.ports.length > 0) placed = addTemplatePorts(placed, chassisNode.id, catalogueRef.ports, opts);
          } else {
            for (const run of role !== null ? (DEFAULT_FACEPLATES[role] ?? []) : []) {
              placed = addSketchPortRange(placed, chassisNode.id, { ...run, face: 'front' }, opts);
            }
          }
          applyDocChange(oneUndoStep(placed, working.batches.length));
        } catch {
          // As below: `Drawing` checked this drop against a view that
          // turned out to be stale. Leave the document as it was.
        }
        return;
      }

      if (isBoardPaletteItem(catalogueRef)) {
        // A board is `FixedTo` a SURFACE, never a rack — the one drop
        // target this drawing has today (`Drawing.tsx`'s `handleDrop`, off
        // limits this session) only ever resolves a rack under the
        // pointer, so there is no surface this drop can honestly name yet.
        // The row is offered (and `document/commands.ts`'s `createBoard` is
        // real and tested) so a surface drop zone is a small, later, wholly
        // additive change to `Drawing.tsx` rather than a new mechanism.
        return;
      }

      const model = catalogue.find((m) => m.vendor === catalogueRef.vendor && m.model === catalogueRef.model);
      if (!model) return; // the palette only ever offers models drawn from `catalogue` itself

      let working = doc;
      let targetRackId = rackId;
      if (rackId === PENDING_RACK_ID) {
        const ensured = ensureRackToPlaceInto(working, realView.premisesId === '' ? null : realView.premisesId, opts);
        working = ensured.doc;
        targetRackId = ensured.rackId;
      }

      try {
        applyDocChange(placeChassis(working, targetRackId, model, positionU, 'front', opts));
      } catch {
        // `Drawing` already checked this drop for range/overlap against the
        // view it was given before calling `onPlace`; a command-level
        // refusal here can only mean that view was stale. Leave the
        // document exactly as it was rather than apply a half-formed edit.
      }
    },
    [doc, catalogue, realView.premisesId, applyDocChange, accountId],
  );

  // ADR-0060 step 7: free boxes, lines and areas. Each is one undo step; a refusal leaves the document as it was.
  const freeWrite = useCallback(
    <T,>(make: (d: Document, opts: { actor: string } | undefined) => { doc: Document; out: T }): T | undefined => {
      if (doc == null) return undefined;
      try {
        const r = make(doc, actorOpts(accountId));
        applyDocChange(r.doc);
        return r.out;
      } catch (e) {
        const refusal = refusalFor(e);
        if (refusal != null) setCanvasNotice(refusal.refused);
        return undefined;
      }
    },
    [doc, accountId, applyDocChange],
  );
  const handleAddFreeBox = useCallback(
    (role: string | null, x: number, y: number, fromBoxId?: string, ref?: { vendor: string; model: string }) => {
      const model = ref ? catalogue.find((m) => m.vendor === ref.vendor && m.model === ref.model) : undefined;
      return freeWrite((d, o) => {
        const r = addFreeBoxDoc(d, role, x, y, fromBoxId, o, model);
        return { doc: r.doc, out: r.chassisId };
      });
    },
    [freeWrite, catalogue],
  );
  // A drop on a wall, floor or desk fixes the device there, so it draws on the surface.
  const handlePlaceOnSurface = useCallback(
    (surfaceId: string, ref: { vendor: string; model: string; role?: string }, xMm: number | null, yMm: number | null) => {
      const model = ref.role === undefined ? catalogue.find((m) => m.vendor === ref.vendor && m.model === ref.model) : undefined;
      const chassisId = freeWrite((d, o) => {
        const r = addSurfaceDeviceDoc(d, surfaceId, ref.role ?? null, xMm, yMm, o, model);
        return { doc: r.doc, out: r.chassisId };
      });
      if (chassisId != null) setSelection({ kind: 'chassis', id: chassisId });
    },
    [freeWrite, catalogue],
  );
  // ADR-0060 decision 10: Open goes into a device ("jot mode"). Drawing stays mounted beneath, so its camera is
  // where it was on the way back; the way out is Esc, the bar's path, or the Back button.
  const [jot, setJot] = useState<{ id: string; origin: { x: number; y: number } | null; inside: boolean; config: boolean } | null>(null);
  const realViewRef = useRef(realView);
  realViewRef.current = realView;
  const onDeviceOpenedRef = useRef(onDeviceOpened);
  onDeviceOpenedRef.current = onDeviceOpened;
  const handleOpenDevice = useCallback((id: string, inside: boolean, at: { x: number; y: number } | null, config = false) => {
    setSelection({ kind: 'chassis', id });
    setJot({ id, origin: at, inside, config });
    onDeviceOpenedRef.current?.(id, deviceChassis(realViewRef.current, id)?.hostname ?? '');
  }, []);
  const leaveJot = useCallback(() => setJot(null), []);
  // ADR-0102: the bench. Racks, shelves, walls and boxes pulled out together; what is on it is scratch, kept
  // only while it is open, and nothing on it moves a device.
  const [bench, setBench] = useState<BenchItem[] | null>(null);
  const leaveBench = useCallback(() => setBench(null), []);
  // Sign-off r63: stepping into a shelf. It sits over the canvas like an opened device; a device opened
  // from it sits over it in turn, and leaving that comes back to the shelf.
  const [shelfOpen, setShelfOpen] = useState<string | null>(null);
  const handleOpenShelf = useCallback((id: string) => {
    setSelection({ kind: 'shelf', id });
    setShelfOpen(id);
  }, []);
  const leaveShelf = useCallback(() => setShelfOpen(null), []);

  // Missing links (round 26 point 6, round 27): cables with one end connected, read off the drawing.
  // The bar counts the ones marked Needs finishing; Go selects the cable and brings it into view on the canvas.
  const missingLinks = useMemo(() => missingLinksOf(displayView), [displayView]);
  const [revealRequest, setRevealRequest] = useState<{ cableId: string } | null>(null);
  const handleGoToMissingLink = useCallback(
    (end: { id: string }) => {
      setJot(null);
      setShelfOpen(null);
      if (look !== 'rack') changeLook('rack');
      setSelection({ kind: 'cable', id: end.id });
      setRevealRequest({ cableId: end.id });
    },
    [look, changeLook],
  );
  // The empty canvas's "Add equipment" button asks the dock to open the Equipment tab.
  const [equipmentRequest, setEquipmentRequest] = useState(0);

  // Small aids over the canvas: the mini-map and cable colour key (both switched in the Show menu), the port
  // peek, and the trail of where you have been with Alt+Left and Alt+Right.
  const canvasAids = useCanvasAids(accountId);
  // The key works out every network in the design (`deriveNetworks`), about a quarter of a second at estate size, so
  // it follows an edit a moment later rather than holding up the frame that shows it (#72).
  const keyDoc = useDeferredValue(doc);
  const keyView = useDeferredValue(realView);
  // The key's rows are worked out only while it is open (`ColourKey`); the bar needs only how many there are.
  const keyCount = useMemo(() => (look === 'rack' ? colourKeyCount(keyView) : 0), [keyView, look]);
  const keyOn = colourKeyShown(canvasAids.prefs.colourKey, keyCount);
  const [keyCableIds, setKeyCableIds] = useState<ReadonlySet<string> | null>(null);
  const showAids = useMemo(
    () => showAidsFor(canvasAids.prefs, { rack: look === 'rack', colours: keyCount }, (id) => canvasAids.toggle(id, keyOn)),
    [canvasAids, look, keyCount, keyOn],
  );
  const jumpExists = useCallback(
    (spot: { selection: { id: string } | null; jotId: string | null }) => {
      if (doc == null) return false;
      const live = (id: string) => {
        const thing = findNode(doc, id) ?? findEdge(doc, id);
        return thing != null && thing.absentSince === undefined;
      };
      return (spot.selection == null || live(spot.selection.id)) && (spot.jotId == null || live(spot.jotId));
    },
    [doc],
  );
  const jumpGo = useCallback(
    (spot: { look: Look; selection: { kind: string; id: string } | null; jotId: string | null }, camera: { x: number; y: number; zoom: number } | null) => {
      if (spot.look !== look) {
        if (camera != null) {
          if (spot.look === 'rack') resumeView.setCamera(camera);
          else cameraHub.pending = camera;
        }
        changeLook(spot.look);
      } else if (camera != null) {
        cameraHub.control?.set(camera, true);
      }
      setSelection(spot.selection as Selection | null);
      setShelfOpen(null);
      setJot(spot.jotId != null ? { id: spot.jotId, origin: null, inside: false, config: false } : null);
    },
    [look, changeLook, resumeView, cameraHub],
  );
  const overviewName = shellProps.path[shellProps.path.length - 1]?.label ?? '';
  const jump = useJumpBack({
    enabled: doc != null,
    look,
    selection,
    jotId: jot?.id ?? null,
    zoomPct: shellProps.zoom,
    nameOf: (sel) => (sel == null ? overviewName : selectionName(realView, sel)),
    exists: jumpExists,
    hub: cameraHub,
    go: jumpGo,
  });
  jumpMarkView.current = jump.markView;
  // The tree under the Back button: where the selection or open device sits inside the design.
  const jumpLevels = useMemo(
    () => levelsFor(realView, { designName: overviewName, look, selection, jotId: jot?.id ?? null, stop: cameraStopAt(shellProps.zoom) }),
    [realView, overviewName, look, selection, jot?.id, shellProps.zoom],
  );

  // ADR-0061 §7: a config pasted anywhere on the canvas. The gate runs in the module (`previewPaste`)
  // before the card shows; the card's choice is the only thing that writes. The raw text is never kept.
  const [pasteState, setPasteState] = useState<PasteState | null>(null);
  // `n` free spots for new boxes, each clear of the ones before it.
  const openSpots = useCallback((n: number) => openCanvasSpots(realView, n), [realView]);
  const openSpot = useCallback(() => openSpots(1)[0]!, [openSpots]);
  // Held only while the card asks "which device is this from?"; cleared on every other outcome.
  const pendingPasteRef = useRef<string | null>(null);
  // Cable suggestions (r15-cables): the device the neighbour list was read on (null asks), and text already pasted.
  const [suggest, setSuggest] = useState<{ deviceId: string | null; text?: string } | null>(null);
  const suggestStore = useMemo(createSuggestStore, []);
  const selectedChassis = selection?.kind === 'chassis' ? selection.id : null;
  const startConfigPaste = useCallback(
    (text: string, platform?: PastePlatform) => {
      if (doc == null || !canDraw) return;
      pendingPasteRef.current = null;
      // A neighbour list, a MAC table or show version is not a config: it opens the suggestions, for the selected device
      // if there is one.
      if (looksLikeNeighbours(text) || looksLikeMacTable(text) || looksLikeFacts(text)) {
        setPasteState(null);
        setSuggest({ deviceId: selectedChassis, text });
        return;
      }
      setPasteState({ kind: 'reading' });
      readFresh((mirror) => {
        const at = openSpot();
        // Said from what the design read with before this paste; the pin it sets lands after.
        const engine = engineRef.current;
        const preview = previewPaste(mirror, doc, text, at, actorOpts(accountId), platform);
        // The module now holds the scratch design the preview was read from.
        mirrorLoadedDocRef.current = null;
        return { preview, reading: engine == null ? null : readingLine(engine.dictionaries, engine.designEngines, preview.platform) };
      })
        .then(({ preview, reading }) => setPasteState({ kind: 'card', preview, base: doc, reading }))
        .catch((error: unknown) => {
          mirrorLoadedDocRef.current = null;
          const candidates = platformChoices(error);
          if (candidates !== null) {
            pendingPasteRef.current = text;
            setPasteState({ kind: 'which', candidates });
            return;
          }
          setPasteState({ kind: 'refused', message: tidySentence(refusalFor(error)?.refused ?? refusalSentence(error)) });
        });
    },
    [doc, canDraw, readFresh, openSpot, accountId, selectedChassis, mirrorLoadedDocRef, engineRef],
  );
  const dockerActor = useMemo(() => actorOpts(accountId), [accountId]);
  // MOD-8: Docker output (`docker ps --format json` lines or a compose file) is read before any config platform is
  // tried. The Rust reader decides; text it refuses falls through to the ordinary paste.
  const startPaste = useCallback(
    (text: string, platform?: PastePlatform) => {
      if (doc == null || !canDraw) return;
      if (platform !== undefined || !looksLikeDocker(text)) return startConfigPaste(text, platform);
      pendingPasteRef.current = null;
      setPasteState({ kind: 'reading' });
      withMirror()
        .then((mirror) => setPasteState({ kind: 'docker', read: mirror.dockerRead(text) }))
        .catch(() => startConfigPaste(text));
    },
    [doc, canDraw, withMirror, startConfigPaste],
  );
  // A folder of configs dropped on the canvas (r29-pull A): each file read as a paste, matched by hostname. One file
  // dropped is a paste. The texts are held only while the card is open.
  const [folder, setFolder] = useState<{ files: FolderFile[]; rows: FolderRow[]; base: Document; refusal?: string } | null>(null);
  const startFolder = useCallback(
    (files: FolderFile[]) => {
      if (doc == null || !canDraw || files.length === 0) return;
      const only = files.length === 1 ? files[0]! : null;
      if (only !== null && only.tooLarge !== true && worthReading(only.text)) return startPaste(only.text);
      setPasteState(null);
      readFresh((mirror) => {
        const rows = planFolder(mirror, doc, files);
        mirrorLoadedDocRef.current = null;
        return rows;
      })
        .then((rows) => setFolder({ files, rows, base: doc }))
        .catch((error: unknown) => {
          mirrorLoadedDocRef.current = null;
          setPasteState({ kind: 'refused', message: tidySentence(refusalFor(error)?.refused ?? refusalSentence(error)) });
        });
    },
    [doc, canDraw, readFresh, startPaste, mirrorLoadedDocRef],
  );
  const handleFolderAdd = useCallback(
    (rows: FolderRow[]) => {
      if (folder == null || doc == null) return;
      if (folder.base !== doc) return setFolder({ ...folder, refusal: 'The design changed while this was open. Drop the folder again.' });
      readFresh((mirror) => {
        const next = applyFolder(mirror, doc, folder.files, rows, openSpots, actorOpts(accountId));
        mirrorLoadedDocRef.current = null;
        return next;
      })
        .then((next) => {
          if (next !== doc) applyDocChange(next);
          setFolder(null);
        })
        .catch((error: unknown) => {
          mirrorLoadedDocRef.current = null;
          setFolder({ ...folder, refusal: tidySentence(refusalFor(error)?.refused ?? refusalSentence(error)) });
        });
    },
    [folder, doc, readFresh, openSpots, accountId, applyDocChange, mirrorLoadedDocRef],
  );
  useEffect(() => {
    if (!canDraw || doc == null) return;
    const onOver = (event: DragEvent) => {
      if (!event.defaultPrevented && dragHasFiles(event.dataTransfer)) event.preventDefault();
    };
    const onDrop = (event: DragEvent) => {
      // A dialog with its own drop box (the importer) takes its files first.
      if (event.defaultPrevented || event.dataTransfer === null || !dragHasFiles(event.dataTransfer)) return;
      event.preventDefault();
      filesFromDrop(event.dataTransfer).then(startFolder, () => setPasteState({ kind: 'refused', message: 'Those files could not be read.' }));
    };
    document.addEventListener('dragover', onOver);
    document.addEventListener('drop', onDrop);
    return () => {
      document.removeEventListener('dragover', onOver);
      document.removeEventListener('drop', onDrop);
    };
  }, [canDraw, doc, startFolder]);
  const handlePasteConfig = useCallback(() => {
    // A right-click is a gesture, so the browser may let the page read the clipboard; if not, the card has a box.
    const read = navigator.clipboard?.readText?.bind(navigator.clipboard);
    if (read === undefined) return setPasteState({ kind: 'ask' });
    read().then(
      (text) => (worthReading(text) ? startPaste(text) : setPasteState({ kind: 'ask' })),
      () => setPasteState({ kind: 'ask' }),
    );
  }, [startPaste]);
  const handlePasteChoice = useCallback(
    (choice: PasteChoice) => {
      if (pasteState?.kind !== 'card') return;
      const { preview } = pasteState;
      if (pasteState.base !== doc) {
        // The design moved on while the card was open; applying the preview would undo that.
        setPasteState({ kind: 'refused', message: 'The design changed while this was open. Paste it again.' });
        return;
      }
      const joined = choice === 'join' ? (preview.pair?.joinDoc ?? null) : null;
      const next = joined ?? (choice === 'attach' && preview.attachDoc != null ? preview.attachDoc : preview.addDoc);
      const chassisId =
        joined !== null ? (preview.pair?.chassisId ?? null) : choice === 'attach' ? (preview.match?.chassisId ?? null) : preview.addChassisId;
      applyDocChange(next);
      if (chassisId !== null) setSelection({ kind: 'chassis', id: chassisId });
      setPasteState(null);
      setPastedNote(
        pastedNotice({
          hostname: preview.hostname,
          lines: preview.lineCount,
          interfaces: preview.interfaces.length,
          destroyed: preview.destroyed.reduce((n, d) => n + d.count, 0),
        }),
      );
      const attached = choice === 'attach' ? (preview.match?.deviceId ?? null) : null;
      if (attached !== null && (tiePlan(next, attached)?.rows.length ?? 0) > 0) setTieFor(attached);
    },
    [pasteState, doc, applyDocChange],
  );
  useEffect(() => {
    if (!canDraw || doc == null) return;
    const onPaste = (event: ClipboardEvent) => {
      const el = event.target instanceof HTMLElement ? event.target : null;
      if (el !== null && (el.isContentEditable || /^(input|textarea|select)$/i.test(el.tagName))) return;
      const text = event.clipboardData?.getData('text/plain') ?? '';
      if (!worthReading(text)) return;
      event.preventDefault();
      startPaste(text);
    };
    document.addEventListener('paste', onPaste);
    return () => document.removeEventListener('paste', onPaste);
  }, [canDraw, doc, startPaste]);
  // A configuration read over SSH, compared with the drawing through the same paste reader and card (ADR-0082 §4.7).
  useEffect(() => {
    if (!canDraw || doc == null) return;
    const onRead = (event: Event) => {
      const detail = (event as CustomEvent<{ text?: unknown; platform?: unknown }>).detail;
      if (typeof detail?.text !== 'string' || !worthReading(detail.text)) return;
      startPaste(detail.text, pastePlatform(typeof detail.platform === 'string' ? detail.platform : null) ?? undefined);
    };
    window.addEventListener(READ_AS_PASTE, onRead);
    return () => window.removeEventListener(READ_AS_PASTE, onRead);
  }, [canDraw, doc, startPaste]);

  const jotOrigin = useMemo(() => (jot ? originOf(realView, jot.id, jot.origin) : { x: 0, y: 0 }), [jot, realView]);
  const jotPlateList = useMemo(() => (jot ? jotPlates(realView, jot.id, jotOrigin) : null), [jot, realView, jotOrigin]);
  // The device went away (an undo, a remove from elsewhere): back out rather than leave an empty room.
  useEffect(() => {
    if (jot != null && doc != null && jotPlateList === null) setJot(null);
  }, [jot, doc, jotPlateList]);
  // The same for an open shelf that went away.
  useEffect(() => {
    if (shelfOpen != null && doc != null && findShelf(realView, shelfOpen) == null) setShelfOpen(null);
  }, [shelfOpen, doc, realView]);
  const handleJotConnect = useCallback(
    (fromPortId: string, toPortId: string): boolean => {
      if (doc == null) return false;
      if (checks.api.guardCable(fromPortId, toPortId, mediaCandidates(realView, fromPortId, toPortId))) return false;
      try {
        applyDocChange(connectPorts(doc, fromPortId, toPortId, { sheath: 'grey' }, actorOpts(accountId)));
        return true;
      } catch (e) {
        if (e instanceof IncompatibleConnectorError) setCanvasNotice(`Those two ports can't be cabled together: ${e.reason}`);
        else if (e instanceof PortAlreadyTerminatedError) setCanvasNotice('One of those ports already has a cable. A port takes one.');
        else setCanvasNotice(refusalFor(e)?.refused ?? 'That cable could not be made.');
        return false;
      }
    },
    [doc, applyDocChange, accountId, checks.api, realView],
  );
  const handleJotAddPort = useCallback(
    (chassisId: string, connector: string) => {
      const chassis = deviceChassis(realView, chassisId);
      if (!chassis) return;
      const taken = new Set(chassis.ports.map((p) => p.label));
      let n = chassis.ports.length + 1;
      while (taken.has(String(n))) n += 1;
      void freeWrite((d, o) => ({ doc: addSketchPort(d, chassisId, { label: String(n), connector, face: 'front' }, o), out: null }));
    },
    [realView, freeWrite],
  );

  // The owner's ticked ideas (schema 0.20): drag hand-typed ports on their plate, and faceplate
  // templates, one shared list per organisation on the server (sign-off r114). Every write to the
  // design is one undo step through `freeWrite`.
  const templateOwner = useMemo(() => ({ organisationId: session.organisationId ?? null, accountId }), [session.organisationId, accountId]);
  const faceplateTemplates = useFaceplateTemplates(templateOwner);
  // A pinned note's byline names whoever this client can name: you, and the people here live.
  const ownInitials = shellProps.account?.initials;
  const livePeople = session.live.people;
  const noteAuthors = useMemo(() => {
    const m = new Map<string, string>(livePeople.map((p) => [p.account, p.initials]));
    if (accountId != null && ownInitials) m.set(accountId, ownInitials);
    return m;
  }, [livePeople, accountId, ownInitials]);
  const handlePlacePorts = useCallback(
    (chassisId: string, places: PortPlace[]) => void freeWrite((d, o) => ({ doc: placePorts(d, chassisId, places, o), out: null })),
    [freeWrite],
  );
  // d62: the face editor and the newer-drawing banner, through the same one-undo-step writer.
  const faceDrawing = useFaceDrawing({ doc, write: freeWrite, organisationId: session.organisationId ?? null, accountId, canDraw, onUndo: shellProps.onUndo, onRedo: shellProps.onRedo });
  const handleResetPorts = useCallback((chassisId: string) => void freeWrite((d, o) => ({ doc: resetPortPlaces(d, chassisId, o), out: null })), [freeWrite]);
  const handleApplyTemplate = useCallback(
    (chassisId: string, ports: readonly TemplatePort[]) => void freeWrite((d, o) => ({ doc: addTemplatePorts(d, chassisId, ports, o), out: null })),
    [freeWrite],
  );
  const handleAddFreeBoxFromTemplate = useCallback(
    (templateId: string, x: number, y: number, fromBoxId?: string) => {
      const template = faceplateTemplates.templates.find((t) => t.id === templateId);
      if (!template) return undefined;
      return freeWrite((d, o) => {
        const r = addFreeBoxFromTemplateDoc(d, template, x, y, fromBoxId, o);
        return { doc: r.doc, out: r.chassisId };
      });
    },
    [faceplateTemplates.templates, freeWrite],
  );

  // ADR-0060 decision 4: a click in the equipment list adds the item where there
  // is room, the rack in use first, else on the canvas; a backboard goes on the first wall.
  const handlePick = useCallback(
    (item: PaletteItem) => {
      if (doc == null) return;
      if (isBoardPaletteItem(item)) {
        const surface = realView.surfaces[0];
        if (!surface) return;
        try {
          applyDocChange(createBoard(doc, surface.id, { ...(actorOpts(accountId) ?? {}), label: 'Backboard' }));
        } catch {
          // As `handlePlace`: a refusal leaves the document as it was.
        }
        return;
      }
      if (jot != null && jotPlateList != null) {
        const at = jotSpot(jotPlateList);
        handleAddFreeBox(item.role ?? null, jotOrigin.x + at.x, jotOrigin.y + at.y, undefined, item.role === undefined ? item : undefined);
        return;
      }
      const spot = rackSpotForPick(displayView.racks, selection, item.rackUnits);
      if (spot !== null) {
        handlePlace(spot.rackId, item, spot.positionU);
        return;
      }
      // No rack, or no rack with room: the pick lands on the next open spot of the canvas
      // rather than doing nothing.
      const at = openSpot();
      handleAddFreeBox(item.role ?? null, at.x, at.y, undefined, item.role === undefined ? item : undefined);
    },
    [doc, realView.surfaces, openSpot, displayView.racks, selection, handlePlace, handleAddFreeBox, applyDocChange, accountId, jot, jotPlateList, jotOrigin],
  );

  // "Not here? Describe it" (r15-f1) and the models kept from it: the device lands where a click
  // in the list would put an "Any device" (open device, free canvas, or the rack in use), with the
  // described ports, in one undo step. Kept models live in this browser, as faceplate templates do.
  const placeDescribed = useCallback(
    (described: { role: string | null; ports: readonly TemplatePort[]; nameStem?: string }) => {
      if (doc == null) return;
      if ((jot != null && jotPlateList != null) || displayView.racks.length === 0) {
        const at = jot != null && jotPlateList != null ? jotSpot(jotPlateList) : null;
        const x = at != null ? jotOrigin.x + at.x : openSpot().x;
        const y = at != null ? jotOrigin.y + at.y : openSpot().y;
        const chassisId = freeWrite((d, o) => {
          const r = addFreeBoxFromTemplateDoc(d, described, x, y, undefined, o);
          return { doc: r.doc, out: r.chassisId };
        });
        if (chassisId != null) setSelection({ kind: 'chassis', id: chassisId });
        return;
      }
      for (const rack of racksInPickOrder(displayView.racks, selection)) {
        const positionU = highestFreeU(rack, 1);
        if (positionU !== null) {
          handlePlace(rack.id, { ...SKETCH_DEVICE_PALETTE_ITEM, ...(described.role != null ? { role: described.role } : {}), ports: described.ports, ...(described.nameStem !== undefined ? { nameStem: described.nameStem } : {}) }, positionU);
          return;
        }
      }
      setCanvasNotice('No rack has a free unit for it. Make room, or add a rack.');
    },
    [doc, jot, jotPlateList, jotOrigin, displayView.racks, selection, openSpot, freeWrite, handlePlace],
  );
  const handleDescribe = useCallback(
    (model: DescribedModel) => {
      if (model.keep) faceplateTemplates.save({ id: newUlid(Date.now()), name: model.name, role: null, ports: model.ports });
      placeDescribed({ role: null, ports: model.ports, nameStem: nameStem(model.name) });
    },
    [faceplateTemplates, placeDescribed],
  );
  const handlePickYours = useCallback(
    (id: string) => {
      const t = faceplateTemplates.templates.find((x) => x.id === id);
      // A template saved from a box with a role is named like one (switch-2); a described one from its name.
      if (t) placeDescribed({ role: t.role, ports: t.ports, ...(t.role === null ? { nameStem: nameStem(t.name) } : {}) });
    },
    [faceplateTemplates.templates, placeDescribed],
  );
  const yourModels = useMemo(
    () => faceplateTemplates.templates.map((t) => ({ id: t.id, name: t.name, summary: portsSummary(t.ports) })),
    [faceplateTemplates.templates],
  );

  const handleMove = useCallback(
    (chassisId: string, rackId: string, positionU: number) => {
      if (doc == null) return;
      try {
        // ADR-0053 §3 — same stamp as `handlePlace` above.
        applyDocChange(moveChassis(doc, chassisId, rackId, positionU, 'front', actorOpts(accountId)));
      } catch {
        // As `handlePlace` above: the drawing validated the drop against a
        // view that turned out to be stale. Leave the document as it was.
      }
    },
    [doc, applyDocChange, accountId],
  );

  // UI-SPEC "Drag-to-connect" — `DrawingActions.onConnect` was left unwired
  // here; `document/cables.ts`'s `connectPorts` is the write side, wired
  // the same way `handlePlace`/`handleMove` are.
  const handleConnect = useCallback(
    (fromPortId: string, toPortId: string, sheath: Sheath) => {
      if (doc == null) return;
      try {
        applyDocChange(connectPorts(doc, fromPortId, toPortId, { sheath }, actorOpts(accountId)));
      } catch {
        // As `handlePlace`/`handleMove` above.
      }
    },
    [doc, applyDocChange, accountId],
  );

  // Missing links: a free port dropped on a one-ended cable's port plugs in its second end.
  const handleFinishCable = useCallback(
    (cableId: string, toPortId: string) => {
      if (doc == null) return;
      try {
        applyDocChange(completeCable(doc, cableId, toPortId, actorOpts(accountId)));
      } catch {
        // As `handleConnect` above.
      }
    },
    [doc, applyDocChange, accountId],
  );

  // UI-SPEC "Delete/Backspace on a selected cable" — the canvas's own
  // shortcut was left unwired like `onConnect`; same `document/cables.ts`
  // `disconnect` the editor panel's own "Disconnect" button already reaches
  // through `handleEdit`'s `'cable-disconnect'` kind, not a second command.
  const handleDisconnect = useCallback(
    (cableId: string) => {
      if (doc == null) return;
      try {
        applyDocChange(disconnect(doc, cableId, actorOpts(accountId)));
      } catch {
        // As `handleConnect` above.
      }
    },
    [doc, applyDocChange, accountId],
  );

  // UI-SPEC's cable-delete rule — Delete/Backspace on a selected device,
  // the same shape `handleDisconnect` above already gives a selected
  // cable: `document/commands.ts`'s `removeChassis`, the one command the
  // panel's "Remove device" button reaches too (through `handleEdit`'s
  // `'device-remove'` kind), not a second one.
  const handleRemoveDevice = useCallback(
    (chassisId: string) => {
      if (doc == null) return;
      try {
        applyDocChange(removeChassis(doc, chassisId, actorOpts(accountId)));
      } catch {
        // As `handleDisconnect` above.
      }
    },
    [doc, applyDocChange, accountId],
  );

  // A wall, floor or desk. A brand-new design has no premises yet, so one is
  // made alongside the surface, the way `handlePlace` makes one for a rack.
  const handleAddSurface = useCallback(
    (label: string, form: string): { refused: string } | void => {
      if (doc == null) return;
      if (realView.premisesId !== '') return handleEdit({ kind: 'create-surface', premisesId: realView.premisesId, label, form });
      try {
        // As `handleEdit`'s own 'create-surface' branch.
        if (!isSurfaceForm(form)) throw new FieldValueError('Surface.form', form, `is not one of: ${SURFACE_FORMS.join(', ')}`);
        const opts = actorOpts(accountId);
        const created = createPremises(doc, opts);
        applyDocChange(createSurface(created.doc, created.premisesId, { ...(opts ?? {}), label, form }));
      } catch (e) {
        return refusalFor(e);
      }
    },
    [doc, realView.premisesId, handleEdit, applyDocChange, accountId],
  );

  // The right-click menu's actions (ADR-0060 decision 4).
  const handleAddRack = useCallback(
    (heightU: number) => {
      if (doc == null) return;
      const label = nextName(realView.racks.map((r) => r.label), 'Rack');
      try {
        const premisesId = realView.premisesId === '' ? null : realView.premisesId;
        applyDocChange(addRack(doc, premisesId, { ...(actorOpts(accountId) ?? {}), label, heightU }).doc);
      } catch {
        // As `handlePlace`: a refusal leaves the document as it was.
      }
    },
    [doc, realView.premisesId, realView.racks, applyDocChange, accountId],
  );
  const handleAddWall = useCallback(() => {
    handleAddSurface(nextName(realView.surfaces.map((s) => s.label), 'Wall'), 'wall');
  }, [realView.surfaces, handleAddSurface]);
  const handleAddDevice = useCallback(
    (rackId: string) => {
      const rack = displayView.racks.find((r) => r.id === rackId);
      const positionU = rack ? highestFreeU(rack, SKETCH_DEVICE_PALETTE_ITEM.rackUnits) : null;
      if (positionU !== null) handlePlace(rackId, SKETCH_DEVICE_PALETTE_ITEM, positionU);
      else if (rack) setCanvasNotice(NO_ROOM_ADD);
    },
    [displayView.racks, handlePlace],
  );
  // r116: a rack's "Add a shelf", at the free unit clicked or the highest free one; a shelf is one unit tall to start.
  const handleAddShelf = useCallback(
    (rackId: string, at: number | null) => {
      const rack = displayView.racks.find((r) => r.id === rackId);
      if (!rack) return;
      const positionU = at ?? highestFreeU(rack, 1);
      if (positionU === null) return setCanvasNotice('No room in this rack for a shelf.');
      const result = handleEdit(createShelfChange(rackId, positionU, nextName(rack.shelves.map((sh) => sh.label), 'Shelf'), null));
      if (result != null && 'refused' in result) setCanvasNotice(result.refused);
    },
    [displayView.racks, handleEdit],
  );
  const handleDuplicateDevice = useCallback(
    (chassisId: string) => {
      const result = handleEdit({ kind: 'duplicate-device', chassisId });
      // The copy was made but could not be placed; the details panel shows the
      // same sentence, but a right-click may have no panel open.
      if (result != null && 'refused' in result) setCanvasNotice(result.refused);
    },
    [handleEdit],
  );

  // Round 15: both answer with a sentence (what moved, what was copied), shown on the canvas.
  const handleCloseRackGaps = useCallback(
    (rackId: string) => {
      const result = handleEdit({ kind: 'rack-close-gaps', rackId });
      if (result != null && 'refused' in result) setCanvasNotice(result.refused);
    },
    [handleEdit],
  );
  const handleCopyRack = useCallback(
    (rackId: string) => {
      const result = handleEdit({ kind: 'rack-copy', rackId });
      if (result != null && 'refused' in result) setCanvasNotice(result.refused);
    },
    [handleEdit],
  );

  const handlePasteDevice = useCallback(
    (chassisId: string, rackId: string) => {
      const result = handleEdit({ kind: 'duplicate-device', chassisId, intoRackId: rackId });
      if (result != null && 'refused' in result) setCanvasNotice(result.refused);
    },
    [handleEdit],
  );

  const handleAddDeviceAt = useCallback(
    (rackId: string, positionU: number, role: string | null) => handlePlace(rackId, role !== null ? { ...SKETCH_DEVICE_PALETTE_ITEM, role } : SKETCH_DEVICE_PALETTE_ITEM, positionU),
    [handlePlace],
  );
  const handleMoveFree = useCallback((moves: readonly { id: string; x: number; y: number }[]) => void freeWrite((d, o) => ({ doc: moveFree(d, moves, o), out: null })), [freeWrite]);
  const handleConnectBoxes = useCallback((a: string, b: string) => void freeWrite((d, o) => ({ doc: createLine(d, a, b, o).doc, out: null })), [freeWrite]);
  const handleAddLabel = useCallback(
    (form: 'text' | 'area' | 'note', text: string, x: number, y: number, w?: number, h?: number) =>
      freeWrite((d, o) => {
        const r = createLabel(d, { ...o, text, form, x, y, ...(w !== undefined ? { w } : {}), ...(h !== undefined ? { h } : {}) });
        return { doc: r.doc, out: r.id };
      }),
    [freeWrite],
  );
  const handleSetLabel = useCallback((id: string, patch: { text?: string; w?: number; h?: number }) => void freeWrite((d, o) => ({ doc: setLabel(d, id, patch, o), out: null })), [freeWrite]);
  const handleRemoveFree = useCallback((ids: readonly string[]) => void freeWrite((d, o) => ({ doc: removeFree(d, ids, o), out: null })), [freeWrite]);
  const handleDuplicateFree = useCallback(
    (ids: readonly string[], dx: number, dy: number) =>
      freeWrite((d, o) => {
        const r = duplicateFreeDoc(d, realView, ids, dx, dy, { ...o, catalogue });
        return { doc: r.doc, out: r.ids };
      }),
    [freeWrite, realView, catalogue],
  );
  const handleResizeShelf = useCallback(
    (shelfId: string, change: { heightU?: number; slots?: number }, preview: boolean) => {
      if (!preview) {
        const result = handleEdit({ kind: 'shelf-size', id: shelfId, ...change });
        if (result != null && 'refused' in result) return result;
        return;
      }
      // The same command the drop will run, run on a copy: the grips name what is in the way live.
      if (doc == null) return;
      try {
        resizeShelf(doc, shelfId, change, { catalogue, ...(actorOpts(accountId) ?? {}) });
      } catch (e) {
        return refusalFor(e) ?? undefined;
      }
    },
    [handleEdit, doc, catalogue, accountId],
  );

  // A name double-clicked on the canvas and typed over: the same field edits the details panel makes.
  const handleRename = useCallback(
    (target: { kind: 'chassis' | 'rack'; id: string }, value: string) => {
      if (doc == null) return;
      let result: { refused: string } | void;
      if (target.kind === 'rack') {
        if (value === '') return; // a rack always has a name
        result = handleEdit({ kind: 'rack', id: target.id, field: 'label', value });
      } else if (findNode(doc, target.id)?.fields['Chassis.hostname'] !== undefined) {
        // #444: a unit of an HA pair has its own name; its pair's device keeps its own.
        if (value === '') return; // a unit always has a name
        result = handleEdit({ kind: 'chassis', id: target.id, field: 'hostname', value });
      } else {
        const deviceId = edgesIn(doc, target.id, 'HasChassis')[0]?.from;
        if (deviceId === undefined) return;
        result = handleEdit({ kind: 'device', id: deviceId, field: 'hostname', value: value === '' ? null : value });
      }
      if (result != null && 'refused' in result) setCanvasNotice(result.refused);
    },
    [doc, handleEdit],
  );

  // "Fit a card" (palette and right-click): open the device's details on its Ports tab with the card form started.
  const fitCard = useCallback((chassisId: string) => {
    setSelection({ kind: 'chassis', id: chassisId });
    window.setTimeout(() => window.dispatchEvent(new CustomEvent(FIT_CARD_EVENT, { detail: { chassisId } })), 80);
  }, []);

  // Sign-off r58: what can be done to a device, one list for right-click, the panel's ⋯ menu and Ctrl K.
  // The canvas adds what only it knows (where a box sits on it); the rest is here.
  const termix = useTermix();
  const [deviceLabels, setDeviceLabels] = useState<LabelItem[] | null>(null);
  // ADR-0110: the write-off dialog, opened from a device's menu or its panel.
  const [writingOff, setWritingOff] = useState<WriteOffTarget | null>(null);
  const showInPanel = (id: string, event: string) => {
    setSelection({ kind: 'chassis', id });
    askPanel(event, id);
  };
  // Pull out a device that is one of several picked together brings the whole group.
  const handlePullOut = (target: BenchItem) => {
    const targets: BenchItem[] = target.kind === 'chassis' && groupIds.length > 1 && groupIds.includes(target.id) ? groupIds.map((id) => ({ kind: 'chassis', id })) : [target];
    const items = pullOut(realView, targets);
    if (items.length === 0) {
      setCanvasNotice('There is nothing on it to pull out.');
      return;
    }
    setJot(null);
    setShelfOpen(null);
    setBench(items);
  };
  const deviceMenu: Partial<MenuActions> = {
    onPullOut: handlePullOut,
    onShowInInventory: onOpenInventory,
    onTakeOut: canDraw ? (id) => void handleEdit(takeOutChange(id)) : undefined,
    onWriteOff: canDraw ? (chassisId, keep) => setWritingOff({ kind: 'device', chassisId, keep }) : undefined,
    // r116: the rack, port and cable menus' own actions.
    onAddShelf: canDraw ? handleAddShelf : undefined,
    onHideCable: handleToggleCableHidden,
    onTracePath: (cableId) => {
      const ends = (realView.cables ?? []).find((c) => c.id === cableId)?.ends.flatMap((e) => ('chassisId' in e ? [e.chassisId] : [])) ?? [];
      if (ends.length > 1) trace.openBetween(ends[0]!, ends[1]!);
      else if (ends.length === 1) trace.openFrom(ends[0]!);
    },
    onLinkSite:
      canDraw && session.organisationId != null && session.designId != null
        ? (portId) => {
            setSelection({ kind: 'port', id: portId });
            window.dispatchEvent(new CustomEvent(SHOW_DETAILS_EVENT));
            window.setTimeout(() => window.dispatchEvent(new CustomEvent(LINK_SITE_EVENT, { detail: { portId } })), 80);
          }
        : undefined,
    ...deviceMenuActions({
      doc,
      view: realView,
      designId: session.designId ?? null,
      canDraw,
      termixUrl: termix.url,
      showInPanel,
      done: setPastedNote,
      failed: setCanvasNotice,
      printLabels: setDeviceLabels,
    }),
  };
  const panelMenu: MenuActions = {
    onSelect: setSelection,
    onOpen: (id) => handleOpenDevice(id, false, null),
    onOpenInside: (id) => handleOpenDevice(id, true, null),
    onTraceFrom: trace.openFrom,
    onItsDown: canDraw ? trouble.start : undefined,
    onPlanChange: canDraw ? plans.planChange : undefined,
    onPlanFirmware: canDraw && firmware ? planFirmwareFor : undefined,
    firmwareNeedsVersion,
    onFitCard: canDraw ? fitCard : undefined,
    onSuggestCables: canDraw ? (id) => setSuggest({ deviceId: id }) : undefined,
    onDuplicateDevice: canDraw ? handleDuplicateDevice : undefined,
    onRemoveDevice: canDraw ? handleRemoveDevice : undefined,
    onDuplicateFree: canDraw ? (ids) => void handleDuplicateFree(ids, 24, 24) : undefined,
    onRemoveFree: canDraw ? handleRemoveFree : undefined,
    ...deviceMenu,
  };
  const deviceMenuFor = (id: string) => deviceMenuItems(id, panelMenu, { free: realView.free.some((f) => f.id === id), inPanel: true });
  // r116: every action by name, the ones that left the short menu too: Ctrl K and Inventory's hand-off.
  const deviceActionsFor = (id: string) => deviceMenuItems(id, panelMenu, { free: realView.free.some((f) => f.id === id), inPanel: true, all: true });
  // Sign-off r60: a name in Plans, Checks, History, It's down or Trace selects its thing here.
  // One identity, as it goes into a context above the drawing: a new one each render made React visit every node
  // on the canvas at each zoom the bar was told of (#72).
  const { selectThing } = useSteadyHandlers({
    selectThing: (id: string): boolean => {
      const sel = doc != null ? canvasSelectionOf(doc, id) : null;
      if (sel == null) return false;
      setJot(null);
      setSelection(sel);
      if (sel.kind === 'cable') setRevealRequest({ cableId: sel.id });
      return true;
    },
  });
  // A device's own ids (its device, chassis, ports and cards): what a plan, a check or an AI idea may name.
  const deviceIdsOf = (chassisId: string): ReadonlySet<string> => {
    const c = deviceChassis(realView, chassisId);
    const ids = new Set<string>([chassisId]);
    if (doc != null) edgesIn(doc, chassisId, 'HasChassis').forEach((e) => ids.add(e.from));
    c?.ports.forEach((p) => ids.add(p.id));
    c?.cards?.forEach((card) => ids.add(card.id));
    return ids;
  };
  const deviceMenuForRef = useRef(deviceActionsFor);
  deviceMenuForRef.current = deviceActionsFor;
  // Handed from Inventory's menu: once the design is here and the device chosen, run the item it named.
  const deviceActionDone = useRef<object | null>(null);
  useEffect(() => {
    if (initialDeviceAction == null || doc == null || deviceActionDone.current === initialDeviceAction) return;
    const request = initialDeviceAction;
    const { chassisId, label } = request;
    // Marked done when it runs, so a document arriving again before then only puts it off.
    const t = window.setTimeout(() => {
      deviceActionDone.current = request;
      const item = deviceMenuForRef.current(chassisId).find((i) => i.label === label);
      if (item != null && item.disabled == null) item.onSelect();
      else if (item?.disabled != null) setCanvasNotice(item.disabled);
    }, 300);
    return () => window.clearTimeout(t);
  }, [initialDeviceAction, doc]);

  // What the command palette (Ctrl+K) can do with the selection. Asked for each time it opens.
  usePaletteActions('racks', (): PaletteAction[] => {
    if (!canDraw && selection?.kind !== 'chassis') return [];
    const chassisId = selection?.kind === 'chassis' ? selection.id : null;
    const freeBox = chassisId !== null ? realView.free.find((f) => f.id === chassisId) : undefined;
    const racked = chassisId !== null ? deviceChassis(realView, chassisId) : undefined;
    const deviceName = racked?.hostname || racked?.model || freeBox?.hostname || '';
    const rackName = selection?.kind === 'rack' ? realView.racks.find((r) => r.id === selection.id)?.label ?? '' : '';
    const named = (verb: string, name: string) => (name === '' ? verb : `${verb} ${name}`);
    const renameTarget = chassisId !== null ? { kind: 'chassis' as const, id: chassisId } : selection?.kind === 'rack' ? { kind: 'rack' as const, id: selection.id } : null;
    const rename: PaletteAction = {
      id: 'rename',
      label: named('Rename', deviceName || rackName),
      keywords: ['name', 'hostname', 'label'],
      disabled: renameTarget === null ? 'Select a device or rack first' : look === 'diagram' ? 'Switch to the Canvas view to rename' : undefined,
      run: () => renameTarget !== null && requestRename(renameTarget),
    };
    if (chassisId !== null) {
      // Sign-off r58: a selected device offers its menu's own list, in its words, named for the device.
      const out: PaletteAction[] = devicePaletteActions(deviceActionsFor(chassisId), deviceName, PALETTE_KEYWORDS);
      return canDraw ? [...out, rename] : out;
    }
    const out: PaletteAction[] = [
      {
        id: 'trace',
        label: DEVICE_WORDS.trace,
        keywords: ['path', 'follow', 'cable'],
        disabled: 'Select a device first',
        run: () => undefined,
      },
    ];
    if (!canDraw) return out;
    out.unshift({
      id: 'suggest-cables',
      label: PASTE_NEIGHBOURS,
      keywords: [...(PALETTE_KEYWORDS[DEVICE_WORDS.suggestCables] ?? []), 'suggest', 'paste'],
      run: () => setSuggest({ deviceId: null }),
    });
    // Sign-off rua-ui-audit: a selected rack, shelf or wall is removed the way its own Remove
    // does, greyed with what is still on it.
    const holder = selection != null ? holderOf(realView, selection.id) : null;
    out.push(rename, {
      id: 'delete',
      // Sign-off ui-r1-rules: taking a thing out is Remove everywhere, as the right-click menu says.
      label: selection?.kind === 'cable' ? 'Remove cable' : holder != null ? named(`Remove ${holder.noun}`, rackName) : 'Remove',
      hint: shortcutText('delete'),
      keywords: ['remove'],
      disabled: selection?.kind === 'cable' ? undefined : holder != null ? (holder.onIt === '' ? undefined : `Empty it first: ${holder.onIt}`) : 'Select a device, cable or rack first',
      run: () => {
        if (selection?.kind === 'cable') handleDisconnect(selection.id);
        else if (holder != null && selection != null && handleEdit({ kind: 'holder-remove', id: selection.id }) == null) setSelection(null);
      },
    });
    return out;
  });

  // `handleEdit` (ADR-0046 §2's one editor) now lives in
  // `useDesignSession`, so the exact same
  // function `InventoryPlace`'s own `EditorFor` call raises through runs
  // here too: "an edit here is the same edit there."
  // ADR-0047: the editor is absent, not empty, when nothing is selected —
  // an empty fragment here would still mount the surface and take its width.
  // A device's panel has the same foot and ⋯ menu wherever the device sits: in a rack, on a shelf or on a wall.
  const panelDeviceId =
    selection != null && (selection.kind === 'chassis' || selection.kind === 'occupant' || selection.kind === 'fixture') && findDevice(displayView, selection.id) != null
      ? selection.id
      : null;
  const selectedPanel =
    doc != null
      ? EditorFor(
          selection,
          displayView,
          {
            onEdit: canDraw ? handleEdit : undefined,
            onWriteOff: canDraw ? (chassisId, keep) => setWritingOff({ kind: 'device', chassisId, keep }) : undefined,
            onSelect: setSelection,
            onOpenShelf: shelfOpen == null ? handleOpenShelf : undefined,
            estate:
              session.organisationId != null && session.designId != null
                ? { organisationId: session.organisationId, designId: session.designId }
                : undefined,
            // ADR-0053 §5/§6 — every reader may read a Notes section; only a
            // writer may add or remove one.
            notesOf: notesActions.notesOf,
            // MOD-8: a host's Docker containers, read-only.
            containersOf: (deviceId) => (doc == null ? [] : containerViews(doc, deviceId)),
            wifi,
            hostnames,
            dns,
            onAddNote: canDraw ? notesActions.onAddNote : undefined,
            onRemoveNote: canDraw ? notesActions.onRemoveNote : undefined,
            // ADR-0059 — every reader may read
            // a Tags section; only a writer may add or remove one.
            tagsOf: tagsActions.tagsOf,
            allTags: tagsActions.allTags,
            onAddTag: canDraw ? tagsActions.onAddTag : undefined,
            onRemoveTag: canDraw ? tagsActions.onRemoveTag : undefined,
            onRenameTag: canDraw ? tagsActions.onRenameTag : undefined,
            fieldsOf: fieldsActions.fieldsOf,
            onSetField: canDraw ? fieldsActions.onSetField : undefined,
            onAddFieldDef: canDraw ? fieldsActions.onAddFieldDef : undefined,
            onRemoveFieldDef: canDraw ? fieldsActions.onRemoveFieldDef : undefined,
            // A view choice, offered to every reader regardless of
            // `canDraw`.
            isCableHidden: handleIsCableHidden,
            onToggleCableHidden: handleToggleCableHidden,
            previewSwap: (chassisId, m) => previewSwapIn(doc, catalogue, chassisId, m),
            guessModel: (chassisId) => guessModel(doc, chassisId, catalogue),
          },
          paletteFromCatalogue(catalogue),
          // r31 pictures: the two ways on at the panel's foot; everything, those two included, in its ⋯ menu
          // (sign-off r58: the same list as right-click and Ctrl K).
          panelDeviceId != null ? (
            <>
              {/* r116: Inside, Config and Trace. Back is the tool row's, and the only one. Inside a device, Inside and
                  Config switch what is shown there; on the canvas they open the device onto it. */}
              {jot?.id === panelDeviceId ? (
                <button type="button" className="btn-main" aria-pressed={jot.inside} onClick={() => setJot((j) => (j == null ? j : { ...j, inside: !j.inside }))} data-testid="device-open-inside">
                  Inside
                </button>
              ) : (
                <button type="button" className="btn-main" onClick={() => handleOpenDevice(panelDeviceId, true, null)} data-testid="device-open-inside">
                  Inside
                </button>
              )}
              {jot?.id === panelDeviceId ? (
                <button type="button" aria-pressed={jot.config} onClick={() => setJot((j) => (j == null ? j : { ...j, config: !j.config }))} data-testid="device-config">
                  Config
                </button>
              ) : (
                <button type="button" onClick={() => handleOpenDevice(panelDeviceId, false, null, true)} data-testid="device-config">
                  Config
                </button>
              )}
              <button type="button" title={DEVICE_WORDS.trace} onClick={() => trace.openFrom(panelDeviceId)} data-testid="device-trace-from">
                Trace
              </button>
            </>
          ) : undefined,
          panelDeviceId != null ? deviceMenuFor(panelDeviceId) : undefined,
          panelDeviceId != null ? (
            <>
              <AlsoIn
                lists={alsoInOf(deviceIdsOf(panelDeviceId), plans.plans, checks.result?.findings ?? [], aiTargets ?? NO_TARGETS)}
                onOpenPlan={(p) => plans.openPlan(p.id)}
                onOpenFinding={(f) => {
                  checks.setOpen(true);
                  checks.openWhy(f);
                }}
                onOpenIdeas={onOpenAiIdeas}
              />
              {doc != null ? <DeviceIssues controller={trouble} chassisId={panelDeviceId} deviceId={edgesIn(doc, panelDeviceId, 'HasChassis')[0]?.from ?? ''} withButton={false} /> : null}
            </>
          ) : undefined,
        )
      : null;
  const editor = saveRefusal != null ? (
      <div className="racks-place__refusal">
        {saveRefusal}
        {/* ADR-0054 §1's refusal wash "offers reload". */}
        <button type="button" className="racks-place__refusal-reload" onClick={reloadDesign}>
          Reload
        </button>
      </div>
    ) : doc != null && selection == null && byNetwork && bandKey != null && netDerived != null && !bandKey.startsWith('vpn:') ? (
      <NetworkPage doc={doc} derived={netDerived} view={displayView} bandKey={bandKey} applyDocChange={applyDocChange} canDraw={canDraw} onClose={() => setBandKey(null)} organisationId={session.organisationId} />
    ) : doc != null && selection == null && groupIds.length >= 2 ? (
      <MultiDevicePanel
        ids={groupIds}
        view={displayView}
        doc={doc}
        apply={applyDocChange}
        actor={actorOpts(accountId)}
        canDraw={canDraw}
        onClear={() => setGroupClear((n) => n + 1)}
        allTags={tagsActions.allTags}
        onPullOut={() => handlePullOut({ kind: 'chassis', id: groupIds[0]! })}
      />
    ) : selectedPanel != null ? (
      <>
        {selectedPanel}
      </>
    ) : null;

  // ADR-0052 §5 — "the rail shows no palette
  // and no add controls" for a reader: the whole rail is empty rather than
  // showing a palette that could never place anything or a surface control
  // that could never write.
  const rail = canDraw ? (
    <>
      <AddSurfaceControl onAdd={handleAddSurface} />
      {/* ADR-0051 §1/§2 — `paletteRows` adds
          the sketch-device and board rows beside the catalogue's own
          models; `AddShelfControl`'s own model dropdown (inside `editor`
          above) keeps using plain `paletteFromCatalogue` so a shelf's
          optional model never offers either as if it were a real one. */}
      <Palette palette={paletteRows(catalogue)} onPick={handlePick} yours={yourModels} onPickYours={handlePickYours} onDescribe={handleDescribe} />
    </>
  ) : null;

  // r31-bar A: the four views. Diagram and Canvas are this place's two looks; Inventory and Sheet are the other place.
  const mainView: ShellProps['mainView'] = {
    value: look === 'diagram' ? 'diagram' : 'canvas',
    onChange: (next) => {
      if (next === 'diagram' || next === 'canvas') {
        changeLook(next === 'diagram' ? 'diagram' : 'rack');
        return;
      }
      saveSheet(next === 'sheet');
      shellProps.onPlaceChange('inventory');
    },
  };
  usePaletteActions('views', () => viewActions(mainView));
  // The Doing ▾ menu: what you can set about from here. A job that needs a device says so until one is chosen.
  const needsDevice = selectedChassis == null ? 'select a device first' : undefined;
  const doing: NonNullable<ShellProps['doing']> = [
    { id: 'plan', label: DEVICE_WORDS.planChange, onSelect: () => plans.setBandOpen(true) },
    { id: 'down', label: DEVICE_WORDS.itsDown, onSelect: canDraw && selectedChassis != null ? () => trouble.start(selectedChassis) : undefined, hint: canDraw ? needsDevice : 'needs Draw' },
    { id: 'trace', label: DEVICE_WORDS.trace, onSelect: selectedChassis != null ? () => trace.openFrom(selectedChassis) : undefined, hint: needsDevice },
  ];
  // The zoom stops the bottom pill opens upward with: the camera takes the stop's zoom and lands on what is
  // selected, or on the nearest thing when the middle of the view is empty. Going in from the Closet stop, the
  // Rack stop lands on a rack (`zoomAim.ts`).
  const zoomStops: ShellProps['zoomStops'] = {
    stops: [
      { id: 'closet', label: 'Closet' },
      { id: 'rack', label: 'Rack' },
      { id: 'faceplate', label: 'Faceplate' },
      { id: 'inside', label: 'Inside' },
    ],
    current: cameraStopAt(shellProps.zoom),
    onGo: (id) => {
      const control = cameraHub.control;
      if (control == null) return;
      const zoom = CAMERA_STOPS[id as keyof typeof CAMERA_STOPS] / 100;
      const from = control.get();
      const onRack = id === 'rack' && cameraStopAt(Math.round(from.zoom * 100)) === 'closet' ? { top: canvasToolRow(), foot: zoomButtons() } : null;
      const camera = cameraForStop(document.querySelector('.shell__drawing .react-flow'), from, zoom, id === 'faceplate' || id === 'inside', onRack);
      if (camera != null) control.set(camera, true);
    },
  };

  // r31-motion: a job under way takes the bar, in its colour: an open plan, an "It's down" session, a trace.
  const task: ShellProps['task'] =
    doc == null
      ? null
      : plans.plan != null && plans.bandOpen
        ? {
            label: plans.plan.title,
            stage: STAGE_WORD[plans.plan.stage],
            tone: plans.plan.stage === 'doing' ? 'do' : 'plan',
            onExit: () => {
              plans.openPlan(null);
              plans.setBandOpen(false);
            },
          }
        : trouble.draft != null || trouble.viewing != null
          ? { label: trouble.draft != null ? headerText(trouble.draft, trouble.focus) : (trouble.viewing?.title ?? "It's down"), stage: "IT'S DOWN", tone: 'down', onExit: () => trouble.close() }
          : trace.open && trace.from != null
            ? { label: `Trace from ${trace.from.label}`, stage: 'TRACE', tone: 'trace', onExit: trace.close }
            : null;

  // r30-panels: Checks, the open plan, "It's down" and a trace are tabs of the right-hand panel.
  const sideTabs: SideTab[] | undefined =
    doc == null
      ? undefined
      : [
          { id: 'checks', label: 'Checks', count: checks.result != null ? totalCount(checks.result) : 0, open: checks.open, onOpen: () => checks.setOpen(true), onClose: () => checks.setOpen(false) },
          ...(plans.plan != null && !plans.listMode
            ? [{ id: 'plan', label: 'Plan', open: plans.panelOpen, onOpen: () => plans.setPanelOpen(true), onClose: () => plans.setPanelOpen(false) }]
            : []),
          ...(trouble.draft != null || trouble.viewing != null
            ? [{ id: 'down', label: DEVICE_WORDS.itsDown, open: trouble.panelOpen, onOpen: () => trouble.setPanelOpen(true), onClose: () => trouble.setPanelOpen(false) }]
            : []),
          ...(trace.open && jot == null ? [{ id: 'trace', label: 'Trace', open: true, onOpen: () => {}, onClose: trace.close }] : []),
          ...(shellProps.sideTabs ?? []),
        ];

  // The bar's path gains the open shelf (with its rack) and the open device; each part before leads back out.
  const openShelf = shelfOpen != null ? findShelf(realView, shelfOpen) : undefined;
  const designPart = shellProps.path[shellProps.path.length - 1];
  const shelfPath: PathPart[] =
    openShelf != null && designPart != null
      ? [
          ...shellProps.path.slice(0, -1),
          { ...designPart, opensTree: false, hint: 'Back to the canvas', onSelect: () => { designPart.onSelect?.(); leaveJot(); leaveShelf(); } },
          { label: openShelf.rack.label || 'Rack', hint: 'Back to the rack', onSelect: () => { setJot(null); leaveShelf(); setSelection({ kind: 'rack', id: openShelf.rack.id }); } },
          { label: openShelf.shelf.label || 'Shelf', ...(jot != null ? { hint: 'Back to the shelf', onSelect: leaveJot } : {}) },
        ]
      : shellProps.path;
  const jotDevice = jot != null ? deviceChassis(realView, jot.id) : undefined;
  const jotPath: PathPart[] =
    jotDevice != null && openShelf != null
      ? [...shelfPath, { label: jotDevice.hostname || jotDevice.model || 'unnamed' }]
      : jotDevice != null && shellProps.path.length > 0
        ? [
            ...shellProps.path.slice(0, -1),
            { ...shellProps.path[shellProps.path.length - 1]!, opensTree: false, hint: 'Back to the canvas', onSelect: () => { shellProps.path[shellProps.path.length - 1]!.onSelect?.(); leaveJot(); } },
            { label: jotDevice.hostname || jotDevice.model || 'unnamed' },
          ]
        : shelfPath;

  const designTail = shellProps.path[shellProps.path.length - 1];
  const benchPath: PathPart[] =
    bench != null && designTail != null
      ? [
          ...shellProps.path.slice(0, -1),
          { ...designTail, opensTree: false, hint: 'Back to the canvas', onSelect: () => { designTail.onSelect?.(); leaveBench(); } },
          { label: 'Bench' },
        ]
      : jotPath;

  return (
    <PowerLensContext.Provider value={powerKeys ?? filterLit?.keys ?? null}>
    <SelectThing.Provider value={selectThing}>
    <Shell {...shellProps} path={withStartAgain(benchPath, doc != null && isSample && canDraw && loadFirstSave != null ? resetSample : undefined)} look={{ value: look, onChange: changeLook }} views={viewsMenu.group} viewsFolded={viewsMenu.folded} layers={{ value: layers, onToggle: toggleLayer, style: { value: diagramStyle, onChange: changeDiagramStyle }, cables: look === 'diagram' ? undefined : { value: cableStyle, onChange: changeCableStyle, colour: { value: cableColour, onChange: changeCableColour } }, aids: { ...showAids, items: showAids.items.filter((a) => a.id !== 'colourKey') } }} layersExtra={doc != null && look === 'rack' && keyCount > 0 ? <ColourKeyFor doc={keyDoc} view={keyView} onHighlight={setKeyCableIds} /> : undefined} mainView={mainView} designExtra={doc != null && isSample ? <SampleChip canStartAgain={canDraw && loadFirstSave != null} /> : undefined} doing={doc != null ? doing : undefined} zoomStops={look === 'rack' ? zoomStops : undefined} onZoomFit={() => setFitRequest((n) => n + 1)} editor={editor == null ? editor : <RoutingContext.Provider value={routingApi}>{editor}</RoutingContext.Provider>} history={historyView?.panel} rail={rail} autoEquipment={autoOpenEquipment(doc != null, canDraw, realView)} equipmentRequest={equipmentRequest} viewOnly={!canDraw} cablesGroupsPopover={cablesGroupsPopover} cablesGroupsSummary={cablesGroupsSummary} hiddenCablesCount={hiddenCablesInClosetCount} onShowAllHiddenCables={handleShowAllHiddenCables} sideTabs={sideTabs} task={task} barExtra={
        doc != null ? (
          <MissingLinksChip found={missingLinks} onGo={handleGoToMissingLink} />
        ) : undefined
      }
      band={doc != null && plans.bandOpen ? <PlanBand controller={plans} onOpenAiIdeas={onOpenAiIdeas} /> : undefined}
    >
      <ChecksContext.Provider value={checks.api}>
      <NoteAuthorsContext.Provider value={noteAuthors}>
      {historyView?.banner != null ? (
        <InSideSlot id="canvas-note">
          <SaveBanner {...historyView.banner} />
        </InSideSlot>
      ) : filterLit != null && onClearFilterLit != null ? (
        <InSideSlot id="canvas-note">
          <FilterChip lit={filterLit} onClear={onClearFilterLit} />
        </InSideSlot>
      ) : null}
      <CheckMarksContext.Provider value={layerOn(layers, 'checks')}>
      <PlannedMarksContext.Provider value={planChecks.planned}>
      <PlansContext.Provider value={plans.store}>
      <SuggestContext.Provider value={suggestStore}>
      <TroubleContext.Provider value={trouble.store}>
      <TraceContext.Provider value={trace.store}>
      {doc == null ? (
        <div className="racks-place__loading">{loadError ?? <SkeletonRacks label="Opening the design…" />}</div>
      ) : byNetwork && netDerived != null ? (
        <NetworkDrawing
          doc={doc}
          view={displayView}
          derived={netDerived}
          overlays={netOverlays}
          spots={netSpots}
          selected={selection}
          onSelect={setSelection}
          bandKey={bandKey}
          onBand={(key) => {
            setBandKey(key);
            if (key != null) setSelection(null);
          }}
          onPlace={canDraw ? placeByNetwork : undefined}
          hostnameOf={netHostname}
          zoom={shellProps.zoom}
          onZoomChange={onZoomChange}
          fitRequest={fitRequest}
          cameraHub={cameraHub}
          minimap={canvasAids.prefs.minimap}
          links={links}
          routing={routing}
        />
      ) : look === 'diagram' ? (
        <DiagramDrawing
          view={displayView}
          selected={selection}
          onSelect={setSelection}
          zoom={shellProps.zoom}
          onZoomChange={onZoomChange}
          fitRequest={fitRequest}
          drawnCableIds={cableDraw.drawnIds}
          dashedCableIds={cableDraw.dashedIds}
          words={words}
          notes={notes}
          style={diagramStyle}
          cameraHub={cameraHub}
          minimap={canvasAids.prefs.minimap}
          overlays={vpns}
          routing={routing}
          table={tableChoice}
          links={links}
          sheaths={shellProps.lens === 'cables'}
        />
      ) : (
        <Drawing
          view={displayView}
          peers={session.live.people}
          selected={jot || shelfOpen ? null : selection}
          zoom={shellProps.zoom}
          onZoomChange={onZoomChange}
          fitRequest={fitRequest}
          lookSwitched={lookSwitched}
          cameraHub={cameraHub}
          keyCableIds={keyCableIds}
          minimap={canvasAids.prefs.minimap}
          cableStyle={cableStyle}
          cableColour={cableColour}
          onEdit={canDraw ? handleEdit : undefined}
          initialViewport={resumeView.initialViewport}
          fitWholeOnOpen={isSample}
          covers={fitCovers}
          onViewportSettled={resumeView.onViewportSettled}
          onPlace={handlePlace}
          onMove={handleMove}
          onConnect={handleConnect}
          onFinishCable={canDraw ? handleFinishCable : undefined}
          revealRequest={revealRequest}
          onDisconnect={handleDisconnect}
          onRemoveDevice={handleRemoveDevice}
          onDuplicateDevice={canDraw ? handleDuplicateDevice : undefined}
          onPasteDevice={canDraw ? handlePasteDevice : undefined}
          onRename={canDraw ? handleRename : undefined}
          onAddDevice={canDraw ? handleAddDevice : undefined}
          onAddRack={canDraw ? handleAddRack : undefined}
          onCloseRackGaps={canDraw ? handleCloseRackGaps : undefined}
          onCopyRack={canDraw ? handleCopyRack : undefined}
          onAddWall={canDraw ? handleAddWall : undefined}
          onPasteConfig={canDraw ? handlePasteConfig : undefined}
          onOpenDevice={handleOpenDevice}
          onOpenShelf={handleOpenShelf}
          onAddFreeBox={canDraw ? handleAddFreeBox : undefined}
          onPlaceOnSurface={canDraw ? handlePlaceOnSurface : undefined}
          onAddDeviceAt={canDraw ? handleAddDeviceAt : undefined}
          onMoveFree={canDraw ? handleMoveFree : undefined}
          onConnectBoxes={canDraw ? handleConnectBoxes : undefined}
          onAddLabel={canDraw ? handleAddLabel : undefined}
          onSetLabel={canDraw ? handleSetLabel : undefined}
          onRemoveFree={canDraw ? handleRemoveFree : undefined}
          onDuplicateFree={canDraw ? handleDuplicateFree : undefined}
          onAddFreeBoxFromTemplate={canDraw ? handleAddFreeBoxFromTemplate : undefined}
          faceplateTemplates={faceplateTemplates.templates}
          onResizeShelf={canDraw ? handleResizeShelf : undefined}
          onSelect={setSelection}
          onPlanChange={canDraw ? plans.planChange : undefined}
          onPlanFirmware={canDraw && firmware ? planFirmwareFor : undefined}
          firmwareNeedsVersion={firmwareNeedsVersion}
          onItsDown={canDraw ? trouble.start : undefined}
          onSuggestCables={canDraw ? (chassisId) => setSuggest({ deviceId: chassisId ?? selectedChassis }) : undefined}
          onFitCard={canDraw ? fitCard : undefined}
          deviceMenu={deviceMenu}
          onGroupChange={setGroupIds}
          groupClearRequest={groupClear}
          canDraw={canDraw && jot === null && shelfOpen === null}
          openRequest={openRequest}
          showRequest={showRequest}
          renderConfigDrawer={renderConfigDrawer}
          renderInsideStop={renderInsideStop}
          onTraceFrom={trace.openFrom}
          litPortLabel={litPortLabel}
          onAddEquipment={() => setEquipmentRequest((n) => n + 1)}
          emptyHint={canDraw && realView.racks.length === 0 && (realView.surfaces?.length ?? 0) === 0 && realView.free.length === 0 && realView.labels.length === 0 ? EMPTY_HINT : null}
          drawnCableIds={cableDraw.drawnIds}
          dashedCableIds={rackDashed}
          // ADR-0053 §1/§3 — Ctrl Z / Ctrl
          // Shift Z, at `Drawing.tsx`'s own existing keydown site.
          onUndo={shellProps.onUndo}
          onRedo={shellProps.onRedo}
        />
      )}
      {doc != null && look === 'rack' && shellProps.lens === 'links' ? (
        <div className="drawing-lens-key" data-testid="links-lens-rack-note">
          <span>The Links lens draws in the Diagram view</span>
          <button type="button" className="drawing-lens-key__go" onClick={() => changeLook('diagram')}>
            Show Diagram
          </button>
        </div>
      ) : null}
      {shelfOpen != null && doc != null ? (
        <ShelfRoom
          key={shelfOpen}
          view={realView}
          shelfId={shelfOpen}
          selected={selection}
          paused={jot != null || pasteState != null}
          onSelect={setSelection}
          onOpenDevice={(id) => handleOpenDevice(id, false, null)}
          onBack={leaveShelf}
          onArrange={canDraw ? (id, positions) => handleEdit({ kind: 'shelf-arrange', id, positions }) ?? undefined : undefined}
          onConnect={canDraw ? handleJotConnect : undefined}
          proposed={proposedView}
        />
      ) : null}
      {jot != null && jotPlateList != null ? (
        <JotView
          key={jot.id}
          view={realView}
          deviceId={jot.id}
          origin={jotOrigin}
          canDraw={canDraw}
          selected={selection}
          litPortLabel={litPortLabel}
          inside={jot.inside}
          onInsideChange={(inside) => setJot((j) => (j == null ? j : { ...j, inside }))}
          showConfig={jot.config}
          onSelect={setSelection}
          onBack={leaveJot}
          onAddBox={handleAddFreeBox}
          onMoveBox={(id, x, y) => handleMoveFree([{ id, x, y }])}
          onConnect={handleJotConnect}
          onDisconnect={handleDisconnect}
          onRemoveBox={(id) => handleRemoveFree([id])}
          onAddPort={handleJotAddPort}
          onUndo={shellProps.onUndo}
          onRedo={shellProps.onRedo}
          fitRequest={fitRequest}
          paused={pasteState != null}
          renderConfigDrawer={renderConfigDrawer}
          renderInsideStop={renderInsideStop}
          onPlacePorts={canDraw ? handlePlacePorts : undefined}
          onResetPorts={canDraw ? handleResetPorts : undefined}
          templateOwner={templateOwner}
          onApplyTemplate={canDraw ? handleApplyTemplate : undefined}
          renderFaceEditor={canDraw ? faceDrawing.renderFaceEditor : undefined}
          renderModelBanner={faceDrawing.renderModelBanner}
        />
      ) : null}
      {bench != null && doc != null ? (
        <BenchView
          view={realView}
          items={bench}
          onItemsChange={setBench}
          canDraw={canDraw}
          selected={selection}
          onSelect={setSelection}
          onBack={leaveBench}
          onConnect={handleJotConnect}
          onDisconnect={handleDisconnect}
          fitRequest={fitRequest}
          paused={pasteState != null || jot != null}
        />
      ) : null}
      {doc != null && phone ? (
        // On a phone the tool row is folded away; Rack or Diagram, and the Diagram's arrangement, stay (Key Maker,
        // 12 Dec 2026: the diagram and By network are offered on a phone too).
        <InSideSlot id="canvas-tools">
          <Segmented label="Look" testId="phone-look" options={LOOKS} words={LOOK_LABEL} value={look} onChange={changeLook} />
        </InSideSlot>
      ) : null}
      {doc != null && look === 'diagram' ? (
        <InSideSlot id="canvas-tools">
          <ArrangementSwitch value={arrangement} onChange={changeArrangement} />
        </InSideSlot>
      ) : null}
      {doc != null ? (
        <InSideSlot id="jump-trail">
          <JumpTrail trail={jump.trail} backLabel={jump.backLabel} onBack={jump.goBack} levels={jumpLevels} onGo={(level) => level.target != null && jumpGo(level.target, null)} />
        </InSideSlot>
      ) : null}
      {doc != null ? <PortPeek doc={doc} view={displayView} /> : null}
      {/* The peek card sits above a paste card; the Docker card is wide enough to meet it, so it waits. */}
      {pasteState?.kind === 'docker' ? null : <QuickCard view={displayView} doc={doc} />}
      {deviceLabels != null ? <LabelsPreview items={deviceLabels} onClose={() => setDeviceLabels(null)} /> : null}
      {writingOff != null && doc != null ? (
        <WriteOffDialog doc={doc} target={writingOff} actor={actorOpts(accountId)} onApply={applyDocChange} onClose={() => setWritingOff(null)} />
      ) : null}
      {drawerAsk != null && pasteState == null ? (
        <PasteCard
          state={{ kind: 'which', candidates: drawerAsk.candidates }}
          onText={() => {}}
          onPlatform={(p) => handlePasteInto(drawerAsk.deviceId, drawerAsk.text, p)}
          onChoose={() => {}}
          onCancel={() => setDrawerAsk(null)}
        />
      ) : null}
      {pasteState?.kind === 'docker' && doc != null ? (
        <DockerCard
          read={pasteState.read}
          doc={doc}
          selectedChassisId={selectedChassis}
          actor={dockerActor}
          onApply={(applied, host) => {
            applyDocChange(applied.doc);
            if (host.chassisId !== null) setSelection({ kind: 'chassis', id: host.chassisId });
            setPasteState(null);
            setPastedNote(appliedNotice(applied));
          }}
          onCancel={() => setPasteState(null)}
        />
      ) : null}
      {pasteState != null && pasteState.kind !== 'docker' ? (
        <PasteCard
          state={pasteState}
          onText={(t) => startPaste(t)}
          onPlatform={(p) => {
            const text = pendingPasteRef.current;
            if (text != null) startPaste(text, p);
          }}
          onChoose={handlePasteChoice}
          onCancel={() => {
            pendingPasteRef.current = null;
            setPasteState(null);
          }}
        />
      ) : null}
      {folder != null && pasteState == null ? (
        <FolderCard key={folder.rows.map((r) => r.file).join('\n')} rows={folder.rows} refusal={folder.refusal} onAdd={handleFolderAdd} onClose={() => setFolder(null)} />
      ) : null}
      {suggest != null && doc != null && canDraw && pasteState == null ? (
        <SuggestCard key={suggest.text ?? suggest.deviceId ?? 'any'} doc={doc} deviceId={suggest.deviceId} text={suggest.text} actor={accountId ?? undefined} spot={openSpot} onApply={(next, deviceId) => {
            applyDocChange(next);
            // The switch's details say how many of its ports are now cabled: the added cables, in words.
            const chassisId = edgesOut(next, deviceId, 'HasChassis')[0]?.to;
            if (chassisId !== undefined) setSelection({ kind: 'chassis', id: chassisId });
          }} onClose={() => setSuggest(null)} />
      ) : null}
      {tieFor != null && doc != null && canDraw && pasteState == null ? (
        <TieCard doc={doc} deviceId={tieFor} actor={accountId ?? undefined} onApply={applyDocChange} onClose={() => setTieFor(null)} />
      ) : null}
      {canvasNotice != null ? (
        <div className="racks-place__notice" role="status" data-testid="canvas-notice">
          {canvasNotice}
        </div>
      ) : null}
      {pastedNote != null ? (
        <div className="racks-place__notice racks-place__notice--done" role="status" data-testid="pasted-note">
          {pastedNote}
        </div>
      ) : null}
      {doc != null ? <ChecksSurface controller={checks} canShow={jot == null} /> : null}
      {doc != null ? <PlansSurface controller={plans} besideChecks={checks.open} /> : null}
      {doc != null && (trouble.draft != null || trouble.viewing != null) ? (
        <InSideSlot id="down">
          <TroublePanel controller={trouble} besideChecks={checks.open} besidePlans={plans.plan != null && plans.panelOpen && !plans.listMode} onTie={canDraw ? setTieFor : undefined} />
        </InSideSlot>
      ) : null}
      {/* Both stay mounted while an open device or a trace has the canvas, so Hide and the fold last the visit. */}
      {doc != null ? <ReadyQuestions away={jot != null || trace.open} folded={look === 'diagram'} questions={questions} onAsk={(q) => trace.ask(q.chassisId, q.to, q.flow, look !== 'diagram')} /> : null}
      {doc != null && planted > 0 ? <PracticeNote away={jot != null || trace.open || checks.open} count={planted} onOpenChecks={() => checks.setOpen(true)} /> : null}
      {doc != null && jot == null ? (
        <InSideSlot id="trace">
          <TracePanel controller={trace} onTie={canDraw ? setTieFor : undefined} continueIn={traceContinuation} elsewhere={traceElsewhere} />
        </InSideSlot>
      ) : null}
      </TraceContext.Provider>
      </TroubleContext.Provider>
      </SuggestContext.Provider>
      </PlansContext.Provider>
      </PlannedMarksContext.Provider>
      </CheckMarksContext.Provider>
      </NoteAuthorsContext.Provider>
      </ChecksContext.Provider>
    </Shell>
    </SelectThing.Provider>
    </PowerLensContext.Provider>
  );
}
