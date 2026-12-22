import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { DragEvent, KeyboardEvent as ReactKeyboardEvent, MouseEvent as ReactMouseEvent, ReactNode } from 'react';
import {
  Background,
  ConnectionMode,
  getViewportForBounds,
  ReactFlow,
  ReactFlowProvider,
  ViewportPortal,
  useReactFlow,
  type ConnectionLineComponentProps,
  type Edge,
  type EdgeMouseHandler,
  type FinalConnectionState,
  type IsValidConnection,
  type NodeMouseHandler,
  type Node as RFNode,
  type OnConnectEnd,
  type OnConnectStart,
  type OnMove,
  type OnNodeDrag,
  type Viewport,
} from '@xyflow/react';
import '@xyflow/react/dist/base.css';
import '../../styles/drawing.css';
import './plans-canvas.css';

import { compatible } from '../../document/compat';
import { ChecksCanvasBridge, useChecksFade } from '../checks/fade';
import { usePowerFade } from './powerFade';
import { applyStatus } from './statusMarks';
import { StatusDotsContext } from '../found/useFound';
import { CollabLayer } from '../collab/CollabLayer';
import { TraceBadges, TraceCanvasBridge, useTraceFade } from '../trace/fade';
import type { PathRoom } from '../trace/pathFrame';
import { rackDeviceKey } from './rackKeys';
import { NameEditContext, type NameEditApi } from './NameEdit';
import { mediaCandidates } from '../checks/checksModel';
import { useChecksApi } from '../checks/checksStore';
import { PlanGhostEdge } from './PlanGhostEdge';
import { AiPreviewCanvasBridge, useAiPartMarks, useAiPreviewMarks } from './aiPreviewMarks';
import { PlansCanvasBridge, usePlansFade } from './plansFade';
import { useSuggestGhosts } from './suggestGhosts';
import { TroubleCanvasBridge, useTroubleFade } from './troubleFade';
import type { PortTarget } from './plansMarks';
import { useSettledView } from './settledView';
import { boxOffScreen, endOffScreen, mergePanelTags, packStubTags, stubOut, stubRunFor, stubTagText, tagZoom, TAGS_FROM_ZOOM, type StubEnd, type Stubbed, type TagSpot } from './stubs';
import { farApart, stubEnds } from './farStubs';
import { PanRackNote, usePanRackNote } from './PanRackNote';
import { splitStubs } from './stubEdges';
import { newReachHeld, onReach, reachNodesFor } from './rackReach';
import { ReachNode } from './ReachNode';
import { drawsOnScreen, useDrawOnScreen } from './virtualise';
import { SAID_AS, cableSays, cablesSay } from './thingSays';
import { viewShowsAny } from '../design/resume';
import type { Bundle } from './bundles';
import { leadsFor, placeLabels, type LabelItem, type PortPoint } from './cableEnds';
import { faceplateLayoutFor, plateItems } from './faceplate';
import { UNNAMED_HOSTNAME, type CableKind, type CableView, type ChassisView, type ClosetView, type DrawingActions, type RackView, type Selection, type Sheath } from './contract';
import { EmptyHint } from './EmptyHint';
import { PORT_CLICK_DRAG_THRESHOLD_PX } from './connectThreshold';
import { decodePaletteDrag, getDraggedUnits, PALETTE_DRAG_MIME } from './dnd';
import {
  CAMERA_STOPS,
  COVER_GAP_PX,
  FIT_PADDING,
  MAX_ZOOM,
  MIN_ZOOM,
  PORTS_SHOWN_FROM_BAND,
  RACK_HEADER_PX,
  RACK_INNER_PX,
  U_PX,
  cameraStopAt,
  openingFit,
  overlapsRack,
  paddingClearOf,
  rackAtPoint,
  rackHeightPx,
  restoredZoomAwaited,
  snapDropToU,
  wheelFloor,
  zoomAboutPaneCentre,
  zoomBandAt,
  type CameraStop,
  type FitCovers,
  type FitSides,
  type ZoomBand,
} from './geometry';
import { ChassisNode, INLET_ANCHOR_HANDLE_ID, type ChassisNodeData, type ChassisNodeType } from './ChassisNode';
import { BundleEdge, type BundleEdgeData, type BundleEdgeType } from './BundleEdge';
import { CableEdge, type CableEdgeData, type CableEdgeType } from './CableEdge';
import { CableCrossingKeys, CableFocus, CableOverlayEdge, CableTopLayer, CABLE_OVERLAY_EDGE_ID, type CableOverlayEdgeType } from './CableOverlayEdge';
import { CablesYield } from './CablesYield';
import { cableMeant } from './cableMeant';
import { passToWallThing } from './cableYield';
import { planTies, type TieInput, type Waypoint } from './cableRoute';
import { CableRunActionsContext, type CableRunActions } from './CableRunMarks';
import { pointOnRun, rackRunLine, runUnder, type RackBox, type RunSegment } from './runGeometry';
import type { CableRunView } from '../../document/cableRuns';
import type { EditorChange } from './contract';
import { DEFAULT_CABLE_COLOUR, DEFAULT_CABLE_STYLE, type CableColour, type CableStyle } from './cableStyle';
import { ColourPicker } from './ColourPicker';
import { ContextMenu } from './ContextMenu';
import { parseFreeNodeId } from './freeLayout';
import { CanvasTools, type CanvasTool } from './CanvasTools';
import { dockTravelLeft } from '../shell/Dock';
import { InSideSlot } from '../shell/sideSlot';
import { plainKeyIsElsewhere } from '../shell/keyOwner';
import { isTypingTarget } from '../shell/shortcuts';
import { enterOn, keepRing, KEYS_SAID } from './nodeKey';
import { useKeepWalkInView, useToDrawingKey } from './toDrawing';
import { useWheelMode } from './canvasPrefs';
import { FREE_EDGE_TYPES, FREE_NODE_TYPES, useFreeLayer } from './useFreeLayer';
import { openElsewhere } from '../../api/estate';
import { SHOW_DETAILS_EVENT } from '../shell/useRightTab';
import { CableRunAsk, RackSizeAsk } from './AskCard';
import { menuItemsFor, type MenuActions, type MenuTarget } from './contextMenuItems';
import { doubleClickAnswer, holderDoubleClick } from './doubleClick';
import { dragLost, pointerAt } from './dragLost';
import { useOwnDoubleClick } from './ownDoubleClick';
import { cableEndsOf, portFactsOf } from './menuFacts';
import { holderOf } from './editorChanges';
import { createLiveStore, EMPTY_STRING_SET, LiveStoreProvider, useLive, type LiveStore } from './liveStore';
import { portSheathEqual } from './nodeEquality';
import { RACK_NODE_WIDTH, RackNode, rackNodeHeight, type RackNodeData, type RackNodeType } from './RackNode';
import { PortalTrayNode, type PortalTrayNodeType } from './PortalTrayNode';
import { RowLabelNode, type RowLabelNodeType } from './RowLabelNode';
import { ShelfPlate, type ShelfPlateNodeType } from './ShelfPlate';
import { SURFACE_HEADER_PX, SurfaceNode, type SurfaceNodeData, type SurfaceNodeType } from './SurfaceNode';
import { chassisNodeId, parseNodeId, rackNodeId, shelfNodeId, surfaceNodeId, trayNodeId } from './nodeId';
import { findAnyPort, findFixture, findOccupant, locatePort, resolvePlaceNode } from './lookup';
import { liveTargetPortIds } from './liveTargets';
import { groupPortals, type PortalGroup } from './portals';
import { sheathsFor } from './sheath';
import { groupBundles } from './bundles';
import { litPathFor } from './paths';
import { powerLeadHandle, type Facing } from './elevation';
import {
  closetFootprint,
  layoutRow,
  layoutSurfaces,
  mirroredRackX,
  RACK_GAP_PX,
  ROW_GAP_PX,
  pxPerMm,
  rowBandY as rowBandYOf,
  rowKey,
  rowsOf,
  type RowLayout,
} from './rows';
import type { Person } from '../../api/live';
import { buildDrawingNodes, ownerNodeIdForPort } from './buildDrawingNodes';
import { PEER_DOT_PX, peerMarks } from './peerMarks';
import { useDrawingNodeCaches } from './useDrawingNodeCaches';
import { easeOut, glideOptions } from './motion';
import { useMovedNodes } from './movedNodes';
import { useCacheFor, useSteadyHandlers } from './useSteady';
import { useBandRemeasure } from './bandRemeasure';
import { CableScale } from './cableScale';
import { useStableEdges, useStableList } from './stableEdges';
import { sayZoom } from '../shell/liveZoom';
import { useSettle } from './useSettle';
import { liveSagPath, markFreshCable } from './cableMotion';
import { useCameraHub, type CameraHub } from './camera';
import { CanvasMiniMap } from './CanvasMiniMap';
import { LooseCableNode, looseCableNodeId, type LooseCableNodeData, type LooseCableNodeType } from './LooseCableNode';
import { looseRect, LOOSE_NODE_W, LOOSE_RUN_PX } from './looseEnd';
import { isLoosePort } from './missingLinks';
import { BackButton } from '../ui/NavButtons';
import { isPhoneNow, isTabletNow } from '../phone/usePhone';
import { rackDevices, type CableEndName } from '../../document/view';

/** No cables: one array, so a view without any reads the same each render. */
const NO_CABLES: readonly CableView[] = [];
/** No reaches: a drawing small enough to draw whole. */
const NO_REACH: RFNode[] = [];

const NODE_TYPES = {
  rack: RackNode,
  chassis: ChassisNode,
  tray: PortalTrayNode,
  rowLabel: RowLabelNode,
  surface: SurfaceNode,
  shelf: ShelfPlate,
  looseCable: LooseCableNode,
  reach: ReachNode,
};
const EDGE_TYPES = { cable: CableEdge, bundle: BundleEdge, planGhost: PlanGhostEdge, cableOverlay: CableOverlayEdge };
const ALL_NODE_TYPES = { ...NODE_TYPES, ...FREE_NODE_TYPES };
const ALL_EDGE_TYPES = { ...EDGE_TYPES, ...FREE_EDGE_TYPES };
const PAN_BUTTONS = [0, 1];
const MIDDLE_ONLY = [1];

// React Flow's corner credit link is hidden; the About page credits the library (ADR-0060).
const PRO_OPTIONS = { hideAttribution: true };

/** The flow-space top of the `rowIndex`-th row's band — `rows.ts`'s own
 * `rowBandY`, fixed to this drawing's own rack height and row gap. */
function rowBandY(rowLayouts: readonly RowLayout[], rowIndex: number): number {
  return rowBandYOf(rowLayouts, rowIndex, rackNodeHeight, ROW_GAP_PX);
}

/** The live drooping lead while a drag-to-connect is in progress — UI-SPEC
 * "Motion" #1: "Cable droops as you pull it," and "Cables": "you see the
 * slack before you commit." Undecided sheath yet (the picker has not
 * opened), so this draws in `--muted` ink rather than any real sheath —
 * `Patching.dc.html`'s own reference board draws the in-hand lead the same
 * plain grey. */
function ConnectionLine({ fromX, fromY, toX, toY }: ConnectionLineComponentProps) {
  // The slack follows the pointer: the farther the pointer, the lower the lead hangs (capped).
  const d = liveSagPath(fromX, fromY, toX, toY);
  return (
    <path d={d} fill="none" stroke="var(--muted)" strokeWidth={2.4} strokeLinecap="round" className="drawing-cable__live" />
  );
}

/** How long the shake plays before the rejected drop's mark clears —
 * UI-SPEC "Motion" #2: "target shakes once sideways, lead springs back."
 * Matches `drawing.css`'s `--drawing-shake-ms`. */
const SHAKE_MS = 220;

/** The "Show on rack" fix — whether the
 * mount-time "fit every rack" camera move (the `allRacksPositioned` effect,
 * below) should run. `RacksPlace.tsx`'s own `initialFocus` effect lands a
 * chosen chassis at the faceplate stop through a SEPARATE, edge-triggered
 * `rf.setCenter` (the `configDrawerOpen` effect, further down, the same one
 * Motion #10's shelf-occupant open already uses) — not wrapped in a
 * `requestAnimationFrame`, unlike the generic fit below. Before this fix the
 * two raced: the generic fit's own `requestAnimationFrame` callback,
 * scheduled during the SAME render that first saw the pending focus, could
 * still fire on the next paint — after the focus's own `setCenter` already
 * ran — and silently drag the camera back to "every rack fitted," undoing
 * the very selection "Show on rack" asked for.
 *
 * `isFirstRun` is true only for the very first render at which
 * `allRacksPositioned` holds (a `useRef` flag the caller flips once, never
 * back) — every later rack-set change still fits exactly as before,
 * regardless of what happens to be selected then; only the initial race is
 * guarded. A `selected` naming a chassis IS a pending focus (`RacksPlace.tsx`'s
 * `useState(initialFocus ?? null)` sets it synchronously, before this
 * component's own first render, whenever the design was already loaded) —
 * the one case this defers to. */
export function shouldFitOnMount(isFirstRun: boolean, selected: Selection | null, showPending = false): boolean {
  return !(isFirstRun && (selected?.kind === 'chassis' || showPending));
}

/** A dropped fixture's rough height, so it lands below the pointer, not above. */
const DROP_LIFT_PX = 90;

/** The surface under a drop and where on it, in millimetres from its left
 * edge and the floor; a floor keeps no height. `null` off every surface. */
function surfaceDropAt(clientX: number, clientY: number, zoom: number): { surfaceId: string; xMm: number; yMm: number | null } | null {
  for (const el of document.elementsFromPoint(clientX, clientY)) {
    const node = el.closest<HTMLElement>('.react-flow__node');
    const id = node?.dataset.id;
    if (!node || !id?.startsWith('surface:')) continue;
    const stage = node.querySelector<HTMLElement>('.drawing-surface__stage, .drawing-surface__floor-stage');
    if (!stage) return null;
    const r = stage.getBoundingClientRect();
    const mm = (px: number) => Math.max(0, Math.round(px / zoom / pxPerMm(U_PX)));
    const floor = stage.classList.contains('drawing-surface__floor-stage');
    // A fixture hangs from its bottom edge; lift it so the drop point is near its top.
    return { surfaceId: id.slice('surface:'.length), xMm: mm(clientX - r.left), yMm: floor ? null : mm(r.bottom - clientY - DROP_LIFT_PX * zoom) };
  }
  return null;
}

/** Fit every rack, and `also` what stands with them: used on mount, landing at the rack stop. */
function rackFitViewOptions(racks: readonly { id: string }[], also: readonly { id: string }[] = []) {
  return {
    nodes: [...racks.map((r) => ({ id: rackNodeId(r.id) })), ...also],
    padding: FIT_PADDING as number | FitSides,
    minZoom: MIN_ZOOM,
    maxZoom: CAMERA_STOPS.rack / 100,
  };
}

/** Fit every rack AND surface: the bar's own "Fit to view" — the whole
 * closet. `minZoom` goes below `MIN_ZOOM` to match the bar's own +/- floor. */
function closetFitViewOptions(racks: readonly { id: string }[], surfaces: readonly { id: string }[], also: readonly { id: string }[] = []) {
  return {
    nodes: [...racks.map((r) => ({ id: rackNodeId(r.id) })), ...surfaces.map((s) => ({ id: surfaceNodeId(s.id) })), ...also],
    padding: FIT_PADDING as number | FitSides,
    minZoom: 0.1,
    maxZoom: CAMERA_STOPS.rack / 100,
  };
}

/** Long enough for the second click of a double-click to land before the camera moves. */
const DOUBLE_CLICK_MS = 300;

/** The camera's glide: linear, so its zoom runs straight between the two ends
 * and never dips into another stop or band on the way, with an ease-out on the
 * timing so it lands softly. `duration` is read when the options are spread, so
 * the person's reduce-motion setting (duration 0) applies at once. */
const GLIDE = {
  get duration() {
    return glideOptions().duration;
  },
  ease: easeOut,
  interpolate: 'linear',
} as const;

/** Matches `.drawing-config-drawer`'s height in `drawing.css`. */
const DRAWER_HEIGHT_FRACTION = 0.46;

/** The flow point to centre on so `centre` sits mid-way down the strip above the drawer. */
function centreAboveDrawer(centre: { x: number; y: number }, zoomLevel: number, pane: HTMLElement | null): { x: number; y: number } | null {
  const paneHeight = pane?.clientHeight ?? 0;
  if (paneHeight === 0) return null;
  const stripMiddle = (1 - DRAWER_HEIGHT_FRACTION) / 2;
  return { x: centre.x, y: centre.y + (paneHeight * (0.5 - stripMiddle)) / zoomLevel };
}

export interface DrawingProps extends DrawingActions {
  view: ClosetView;
  /** Saved faceplates a new hand-typed box may start from (schema 0.20 ideas; kept in this browser). */
  faceplateTemplates?: readonly { id: string; name: string }[];
  /** Others in this view; each gets an initials dot on the thing they have selected. */
  peers?: readonly Person[];
  selected: Selection | null;
  /** The bar's zoom percentage, e.g. `100` — `Shell`'s own `zoom` prop
   * convention. Kept in agreement with React Flow's viewport: this
   * component is the one place that converts between the two. */
  zoom: number;
  onZoomChange: (zoom: number) => void;
  /** Right-click "Plan a change" on a device (ADR-0061 round 7). Absent, or a reader: no menu item. */
  onPlanChange?: (elementId: string) => void;
  /** Right-click "Plan a firmware upgrade" on a device; absent for a reader. */
  onPlanFirmware?: (chassisId: string) => void;
  firmwareNeedsVersion?: (chassisId: string) => boolean;
  /** Right-click "It's down" on a device (ADR-0061 troubleshooting). Absent, or a reader: no menu item. */
  onItsDown?: (elementId: string) => void;
  /** Right-click "Suggest cables from its neighbours (LLDP)"; null from the empty canvas. Absent for a reader. */
  onSuggestCables?: (chassisId: string | null) => void;
  /** Right-click "Fit a card" on a device (ADR-0073). Absent for a reader. */
  onFitCard?: (chassisId: string) => void;
  /** Sign-off r58: the rest of a device's menu, which the place knows and the canvas does not (Show in
   * Inventory, Swap model, Add a port, Termix, Copy link, Print its label). The place leaves out what a
   * reader cannot do; the rest is offered to everyone. */
  deviceMenu?: Partial<MenuActions>;
  /** Bump to fit every rack into view (a counter, so a repeat press fires). */
  fitRequest?: number;
  /** Remounted by a Rack/Diagram switch: no focus is pending, so fit even with a selection. */
  lookSwitched?: boolean;
  /** ADR-0052 §5's view-only rendering: `capability !== 'read'`
   * (`RacksPlace.tsx`'s own computation, the one place capability is read).
   * `false` disables React Flow's own `nodesDraggable`/`nodesConnectable`
   * (below) — a reader neither moves a chassis or rack nor starts a cable —
   * and this component refuses a palette drop itself rather than trust the
   * caller never to raise `onPlace` (`handleDrop`, below): a reader that
   * somehow still fires a native drag-and-drop event gets no placement. */
  canDraw: boolean;
  /** ADR-0052 §1/§4 — "the drawer opens
   * beneath the faceplate." This component knows the camera stop and the
   * selection; it does not know the `Document`, the Mirror or the save path
   * the drawer itself needs (`contract.ts`'s own file header: this drawing
   * never imports `document/` for anything but the view types) — so the
   * caller (`racks/RacksPlace.tsx`) supplies the drawer's content as a
   * function of the selected chassis, called only once that chassis is
   * selected AND the camera reads as the faceplate stop, and the caller
   * decides whether that content is the real `ConfigDrawer` or `null`
   * (ADR-0052 §5's "canDraw or a capture exists" gate lives with the
   * caller, which is the one place that knows whether a capture exists). */
  renderConfigDrawer?: (chassis: ChassisView) => ReactNode;
  /** ADR-0051 "Inside a box" — the stop
   * beyond faceplate. Same shape as `renderConfigDrawer` above, called once
   * the camera reads as the `'inside'` stop for the selected chassis. */
  renderInsideStop?: (chassis: ChassisView) => ReactNode;
  /** Starts a path trace from this device (ADR-0061 item 9); absent where there is nothing to trace. */
  onTraceFrom?: (chassisId: string) => void;
  /** ADR-0052 §1 — "click a line and the port
   * it built lights, tagged with which line built it." The caller
   * (`racks/RacksPlace.tsx`) tracks the drawer's own hover/select state and
   * resolves it to a port label on the selected chassis; this component
   * resolves that label to a port id on the currently-selected chassis
   * (`ChassisView.ports`) and lights it through `ChassisNode.tsx`'s
   * existing `data-port-id` attribute (already emitted for every port and
   * inlet glyph) — a CSS class toggled on the matching element, the same
   * "reuse what is already there" reading `litCableId` above gives the
   * rail hexagon's own hover. `null`/absent lights nothing. */
  litPortLabel?: string | null;
  /** Shown over an empty design, saying what to do next (ADR-0060 decision 4). */
  emptyHint?: string | null;
  /** The empty design's "Add equipment" button, which opens the Equipment tab (ADR-0068 §3). */
  onAddEquipment?: () => void;
  /** Opens a device's config drawer or inside view, as a double-click does;
   * a new object each time (the same edge-triggered shape `fitRequest` has). */
  openRequest?: { id: string; view: 'config' | 'inside' } | null;
  /** Search's pick of a device: one on a shelf or a wall is brought into view at the faceplate stop (one in a
   * rack unit has the config drawer's own move); a new object each time, like `openRequest`. */
  showRequest?: { deviceId: string } | null;
  /** Missing links' Go: brings this cable into view; a new object each time, like `openRequest`. */
  revealRequest?: { cableId: string } | null;
  /** The devices picked together (two or more, by chassis id), or empty. Racked and free devices both count. */
  onGroupChange?: (chassisIds: string[]) => void;
  /** Bump to drop the picked devices (a counter, so a repeat press fires). */
  groupClearRequest?: number;
  /** The Cables list's own draw rule, already computed once by the caller
   * (`racks/RacksPlace.tsx`, which holds the `Document` a VLAN or a tag
   * group needs — this drawing never imports it, and never runs the draw
   * rule itself). `undefined` means "All": every cable draws, nothing
   * dashed. */
  drawnCableIds?: ReadonlySet<string>;
  dashedCableIds?: ReadonlySet<string>;
  /** Where this person left the camera last time (kept in this browser). Replaces the first fit
   * rather than fighting it; ignored if it no longer shows any rack. */
  initialViewport?: Viewport | null;
  /** The first fit takes in every surface too, not only the racks: the sample, whose walls and desk would
   * otherwise open off screen. */
  fitWholeOnOpen?: boolean;
  /** What floats over the pane now: the tool row, the zoom buttons, and on a sample its question card. The opening
   * fit and Fit to view keep what they frame clear of all three. */
  covers?: () => { tools: Element | null; zoom: Element | null; card: Element | null; hint?: Element | null };
  /** Called with the camera when a pan or zoom ends. */
  onViewportSettled?: (vp: Viewport) => void;
  /** The place's handle on the camera, for the Views menu. */
  cameraHub?: CameraHub;
  /** The cables the colour key is lighting (the rest dim), or null/absent for none. */
  keyCableIds?: ReadonlySet<string> | null;
  /** The mini-map shows in the corner of the canvas. */
  minimap?: boolean;
  /** This person's cable style (`cableStyle.ts`); physics when absent. */
  cableStyle?: CableStyle;
  /** Every cable in its sheath colour, or only the one pointed at (`cableStyle.ts`). */
  cableColour?: CableColour;
  /** Edits the drawing makes itself: cable runs and ties (schema 0.23). Absent for a reader. */
  onEdit?: (change: EditorChange) => { refused: string } | void;
}

type AnyRackNode = RackNodeType;
type AnyChassisNode = ChassisNodeType;
type AnyTrayNode = PortalTrayNodeType;
type FlowNode = AnyRackNode | AnyChassisNode | AnyTrayNode | RowLabelNodeType | SurfaceNodeType | ShelfPlateNodeType;

type RackPositions = Record<string, { x: number; y: number }>;
type DropPreview = Record<string, { fromU: number; toU: number; valid: boolean }>;

/** A drop the picker has not yet confirmed — UI-SPEC "Drag-to-connect":
 * nothing is recorded until the picker's own accept. `screenX`/`screenY`
 * are screen pixels (`useReactFlow`'s `flowToScreenPosition`), not flow
 * space — the picker is a fixed-size overlay, never zoomed with the
 * canvas. */
interface PendingConnect {
  fromPortId: string;
  toPortId: string;
  kind: CableKind;
  screenX: number;
  screenY: number;
}

/** One sheath remembered per cable kind, for the session — UI-SPEC
 * "Drag-to-connect": "the last-used one for that kind preselected." Never
 * persisted past the session (not a document fact, the same rule
 * `RACK_GAP_PX`'s own session-only layout follows). */
type LastSheathByKind = Partial<Record<CableKind, Sheath>>;

interface LiveLitPathProps {
  view: ClosetView;
  portalGroups: readonly PortalGroup[];
  selected: Selection | null;
  liveStore: LiveStore;
  /** `undefined` means every cable draws — nothing to exclude. Present, a
   * selected or hovered cable outside it lights nothing and dims nothing
   * ("the lit path only reads drawn cables"): the raw id is dropped to
   * `null` before it ever reaches `litPathFor`, the same as no selection at
   * all, rather than asking that function for a path through a cable it was
   * never given. */
  drawnCableIds?: ReadonlySet<string>;
}

/** Subscribed to `liveStore.ts`'s own `hoveredCableId`, written there
 * directly by a hover — recomputes the lit path and writes it back, so only this re-renders on a hover, never the node-building loop below it. */
function LiveLitPath({ view, portalGroups, selected, liveStore, drawnCableIds }: LiveLitPathProps) {
  const hoveredCableId = useLive((s) => s.hoveredCableId);
  const rawLitCableId = selected?.kind === 'cable' ? selected.id : hoveredCableId;
  const litCableId = rawLitCableId != null && drawnCableIds != null && !drawnCableIds.has(rawLitCableId) ? null : rawLitCableId;
  const litPath = useMemo(() => (litCableId ? litPathFor(view, litCableId, portalGroups) : null), [view, litCableId, portalGroups]);
  const litCableIdSet = useMemo(() => new Set(litPath?.cableIds ?? []), [litPath]);
  const litTrayKeySet = useMemo(() => new Set(litPath?.trayKeys ?? []), [litPath]);
  useLayoutEffect(() => {
    liveStore.setState({ litCableId, litCableIdSet, litTrayKeySet });
  }, [liveStore, litCableId, litCableIdSet, litTrayKeySet]);
  return null;
}

function DrawingInner({
  view,
  peers,
  selected,
  zoom,
  onZoomChange,
  fitRequest,
  lookSwitched,
  initialViewport,
  fitWholeOnOpen = false,
  covers,
  onViewportSettled,
  cameraHub,
  onPlace,
  onMove,
  onSelect,
  onConnect,
  onDisconnect,
  onRemoveDevice,
  onDuplicateDevice,
  onPasteDevice,
  onRename,
  onAddDevice,
  onCloseRackGaps,
  onCopyRack,
  onAddRack,
  onAddWall,
  onPasteConfig,
  onPlanChange,
  onPlanFirmware,
  firmwareNeedsVersion,
  onItsDown,
  onSuggestCables,
  onFitCard,
  deviceMenu,
  onOpenDevice,
  onOpenShelf,
  onResizeShelf,
  onAddFreeBox,
  onPlaceOnSurface,
  onAddDeviceAt,
  onMoveFree,
  onConnectBoxes,
  onAddLabel,
  onSetLabel,
  onRemoveFree,
  onDuplicateFree,
  onAddFreeBoxFromTemplate,
  faceplateTemplates,
  onUndo,
  onRedo,
  canDraw,
  renderConfigDrawer,
  renderInsideStop,
  onTraceFrom,
  litPortLabel,
  emptyHint,
  onAddEquipment,
  openRequest,
  showRequest,
  revealRequest,
  onFinishCable,
  onGroupChange,
  groupClearRequest,
  drawnCableIds,
  dashedCableIds,
  keyCableIds,
  minimap,
  cableStyle = DEFAULT_CABLE_STYLE,
  cableColour = DEFAULT_CABLE_COLOUR,
  onEdit,
}: DrawingProps) {
  const rf = useReactFlow<FlowNode>();

  // Hover, selection, drag state and the camera stop, shared with every node
  // through `LiveStoreProvider` below rather than through node `data`.
  const [liveStore] = useState(() => createLiveStore());
  const caches = useDrawingNodeCaches();

  const [rackPositions, setRackPositions] = useState<RackPositions>({});
  // s6f #3: racks a person has dragged by hand — the row-flip layout effect
  // (below) never snaps one of these back to a freshly computed bay slot;
  // it mirrors whatever position it already has instead. Session-only, like
  // `rackPositions` itself (never cleared once set — a rack stays "one a
  // person placed" for the rest of the session, the same way `rackPositions`
  // itself is never reset to "derived" once a person has touched it).
  const [draggedRackIds, setDraggedRackIds] = useState<ReadonlySet<string>>(() => new Set());
  // The previous render's per-row elevation, keyed by `rows.ts`'s own
  // `rowKey` — read (never written outside the layout effect) so that
  // effect can tell which row, if any, is the one that JUST flipped, rather
  // than re-snapping every row's racks whenever `rowLayouts` changes for
  // any reason (a document update, a different row's own flip).
  const prevRowElevationRef = useRef<Record<string, Facing>>({});
  // React Flow never moves a dragged node itself here (no `onNodesChange`);
  // this override moves only the one chassis being dragged.
  const [dragOverride, setDragOverride] = useState<{ id: string; position: { x: number; y: number } } | null>(null);
  // A rack being dragged: where it is under the pointer, so it carries its devices and their cables
  // with it as it moves (sign-off r129), instead of jumping on drop.
  const [rackDrag, setRackDrag] = useState<{ id: string; position: { x: number; y: number } } | null>(null);
  // Something is being dragged. Nothing else slides to its place meanwhile (`drawing.css`): a rack's devices
  // are nodes of their own, and each slide left them a step behind the rack they are in.
  const [nodeDragging, setNodeDragging] = useState(false);
  const [dropPreview, setDropPreview] = useState<DropPreview>({});
  const [shakingId, setShakingId] = useState<string | null>(null);
  // React Flow owns the camera; this component keeps only the stop and the
  // zoom band, and updates them when the camera crosses into another.
  const [defaultViewport] = useState<Viewport>(() => initialViewport ?? { x: 0, y: 0, zoom: Math.max(zoom, 1) / 100 });
  // A restored camera speaks for the zoom the bar shows until the person moves it.
  const startPct = initialViewport != null ? Math.round(initialViewport.zoom * 100) : Math.max(zoom, 1);
  const [cameraStop, setCameraStop] = useState<CameraStop>(() => cameraStopAt(startPct));
  const [zoomBand, setZoomBand] = useState<ZoomBand>(() => zoomBandAt(startPct));
  // How far out the wheel and a pinch go: `MIN_ZOOM`, or as far out as the camera has been on this visit.
  const [zoomFloor, setZoomFloor] = useState(() => wheelFloor(MIN_ZOOM, initialViewport?.zoom ?? MIN_ZOOM));
  useCameraHub(cameraHub);
  // Whether the restored camera is still in use: true until the first fit decides it shows nothing.
  const restoredCameraRef = useRef(initialViewport != null);
  const shakeTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The rack device last copied with Ctrl+C, for Ctrl+V.
  const rackClipboardRef = useRef<string | null>(null);
  // `FinalConnectionState.to` (below) is already screen space, but relative
  // to the React Flow container rather than the page — this is what turns
  // it into the page coordinates the colour picker's `position: fixed`
  // overlay actually needs.
  const containerRef = useRef<HTMLDivElement>(null);
  // A double-click on a thing is the thing's own, and never the canvas's zoom (`ownDoubleClick.ts`).
  useOwnDoubleClick(containerRef);
  // r159: G takes the keyboard to the drawing.
  useToDrawingKey(containerRef, selected);
  // What a plain left-drag on empty canvas does. Pan by default; Shift+drag draws a selection box either way.
  const [tool, setTool] = useState<CanvasTool>('pan');
  const panNote = usePanRackNote(tool);
  // Space held: a drag moves the view wherever it starts, on a rack or a device too, and picks nothing up (#486).
  // React Flow's own Space already pans; a node it would drag takes the press first, so while Space is down every
  // node is one a drag is refused on (`noDragClassName`).
  const [spaceHeld, setSpaceHeldState] = useState(false);
  const held = useRef(false);
  const setSpaceHeld = (on: boolean) => {
    held.current = on;
    setSpaceHeldState(on);
  };
  useEffect(() => {
    const typing = (e: KeyboardEvent) => e.target instanceof HTMLElement && (e.target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName));
    const down = (e: KeyboardEvent) => e.code === 'Space' && !typing(e) && setSpaceHeld(true);
    const up = (e: KeyboardEvent) => e.code === 'Space' && setSpaceHeld(false);
    const off = () => setSpaceHeld(false);
    // A node that can be dragged carries `nopan`, which React Flow's pan refuses; with Space down the press takes it
    // off the thing it landed on, for the length of the drag, so the view moves instead.
    let freed: { el: Element; restore: () => void } | null = null;
    const freeNode = (e: MouseEvent) => {
      if (!held.current || !(e.target instanceof Element)) return;
      const node = e.target.closest('.react-flow__node.nopan');
      if (node == null) return;
      node.classList.remove('nopan');
      freed = { el: node, restore: () => node.classList.add('nopan') };
    };
    const restore = () => {
      freed?.restore();
      freed = null;
    };
    document.addEventListener('mousedown', freeNode, true);
    document.addEventListener('mouseup', restore, true);
    window.addEventListener('keydown', down);
    window.addEventListener('keyup', up);
    window.addEventListener('blur', off);
    return () => {
      document.removeEventListener('mousedown', freeNode, true);
      document.removeEventListener('mouseup', restore, true);
      restore();
      window.removeEventListener('keydown', down);
      window.removeEventListener('keyup', up);
      window.removeEventListener('blur', off);
    };
  }, []);
  const [wheel, setWheel] = useWheelMode('scroll');
  // The same object while the handlers are the same, so the free layer's nodes are not rebuilt on every render.
  const freeActions = useMemo(
    () => ({ onAddFreeBox, onAddDeviceAt, onMoveFree, onConnectBoxes, onAddLabel, onSetLabel, onRemoveFree, onDuplicateFree, onAddFreeBoxFromTemplate }),
    [onAddFreeBox, onAddDeviceAt, onMoveFree, onConnectBoxes, onAddLabel, onSetLabel, onRemoveFree, onDuplicateFree, onAddFreeBoxFromTemplate],
  );
  const free = useFreeLayer({
    view,
    canDraw,
    rf,
    containerRef,
    selected,
    onSelect,
    tool,
    templates: faceplateTemplates,
    actions: freeActions,
  });

  // ADR-0060 decision 4: a right-click opens Fathom's own menu, not the
  // browser's. The items are built at render from the current actions, so a
  // choice never acts through a handler the menu opened over. A reader gets
  // only Details, the same `canDraw` gate the delete key has.
  const [menu, setMenu] = useState<{ x: number; y: number; target: MenuTarget } | null>(null);
  // r116: "Add a rack…" and "Add a cable run…" ask their one question where the menu was, after the click.
  const [ask, setAsk] = useState<{ x: number; y: number; kind: 'rack' } | { x: number; y: number; kind: 'run'; hostId: string } | null>(null);
  const menuAtRef = useRef({ x: 0, y: 0 });
  // Zoom never opens a device; only Open, a double-click or "Show on rack" does.
  const [opened, setOpened] = useState<{ id: string; view: 'config' | 'inside' } | null>(null);
  // Sign-off r59: a click anywhere on a device selects it and opens its panel; the callout a click on its
  // name used to draw is gone, and a pause over it shows the peek (`PortPeek.tsx`) instead. Since 31 October
  // any click also puts the quick card beside it (`QuickCard.tsx`), which the place draws, not the canvas.
  const openedRef = useRef(opened);
  openedRef.current = opened;
  // Tell the caller which devices are picked together, so its panel can edit them all; empty again on leaving.
  const groupKey = free.deviceIds.join('|');
  useEffect(() => {
    onGroupChange?.(groupKey === '' ? [] : groupKey.split('|'));
  }, [groupKey, onGroupChange]);
  useEffect(() => () => onGroupChange?.([]), [onGroupChange]);
  const clearGroup = free.clearGroup;
  useEffect(() => {
    if (groupClearRequest) clearGroup();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- fires on the counter alone.
  }, [groupClearRequest]);
  const openChassis = useCallback(
    (id: string, view: 'config' | 'inside' = 'config') => {
      onSelect({ kind: 'chassis', id });
      if (onOpenDevice) {
        // ADR-0060 decision 10: Open goes into the device. Its place on this canvas is where equipment dropped there lands.
        const at = rf.getInternalNode(chassisNodeId(id))?.internals.positionAbsolute ?? rf.getInternalNode(`free:${id}`)?.internals.positionAbsolute;
        onOpenDevice(id, view === 'inside', at ?? null);
        return;
      }
      setOpened({ id, view });
    },
    [onSelect, onOpenDevice, rf],
  );
  const onOpenInside = renderInsideStop ? (id: string) => openChassis(id, 'inside') : undefined;
  // Cable runs (schema 0.23) from a rack's own right-click.
  const cableRunMenuActions: Partial<MenuActions> =
    onEdit != null
      ? {
          onAddCableRun: (hostId, form, side) => void onEdit({ kind: 'cable-run-add', hostId, form, side }),
          onRemoveCableRun: (id) => void onEdit({ kind: 'cable-run-remove', id }),
          cableRunsOn: (hostId) => (view.racks.find((r) => r.id === hostId) ?? view.surfaces.find((s) => s.id === hostId))?.cableRuns ?? [],
        }
      : {};
  // Missing links: the right-click on a cable with one end connected offers the Needs finishing toggle.
  const looseMenuActions: Partial<MenuActions> =
    onEdit != null
      ? {
          looseState: (cableId) => {
            const c = (view.cables ?? []).find((x) => x.id === cableId);
            return c?.looseEnd === true ? (c.needsFinishing === true ? 'needs-finishing' : 'unknown') : null;
          },
          onSetNeedsFinishing: (id, on) => void onEdit({ kind: 'cable-needs-finishing', id, on }),
        }
      : {};
  // Sign-off rua-ui-audit: Remove on a rack or wall, greyed with what is on it until it is empty.
  const holderMenuActions: Partial<MenuActions> =
    onEdit != null
      ? {
          holderOf: (id) => holderOf(view, id),
          onRemoveHolder: (id) => {
            if (onEdit({ kind: 'holder-remove', id }) == null) onSelect(null);
          },
        }
      : {};
  const freeMenuActions: Partial<MenuActions> = {
    onAddInRack: onAddDeviceAt ? (rackId, u, at) => free.openAdd(at.screen, at.flow, { rackId, positionU: u }) : undefined,
    onAddBoxHere: onAddFreeBox ? (at) => free.openAdd(at.screen, at.flow) : undefined,
    onAddLabelHere: onAddLabel ? (form, flow) => free.addLabelAt(form, flow) : undefined,
    onDuplicateFree: onDuplicateFree ? (ids) => void onDuplicateFree(ids, 24, 24) : undefined,
    onRemoveFree,
  };
  // r116: a port's and a cable's menus read where the cable goes off this view, and the two questions open where
  // the menu was.
  const readMenuActions: Partial<MenuActions> = {
    portFacts: (portId) => portFactsOf(view, portId),
    cableEndFacts: (cableId) => cableEndsOf(view, cableId),
    onOpenFarSite: (far) => openElsewhere(far.design, far.element),
  };
  const askMenuActions: Partial<MenuActions> = {
    onAskRackSize: () => setAsk({ ...menuAtRef.current, kind: 'rack' }),
    onAskCableRun: (hostId) => setAsk({ ...menuAtRef.current, kind: 'run', hostId }),
  };
  const menuActions: MenuActions = canDraw
    ? { onSelect, onOpen: openChassis, onOpenInside, onOpenShelf, onTraceFrom, onDuplicateDevice, onRemoveDevice, onDisconnect, onAddDevice, onCloseRackGaps, onCopyRack, onAddRack, onAddWall, onPasteConfig, onPlanChange, onPlanFirmware, firmwareNeedsVersion, onItsDown, onSuggestCables, onFitCard, ...freeMenuActions, ...cableRunMenuActions, ...looseMenuActions, ...holderMenuActions, ...readMenuActions, ...askMenuActions, ...deviceMenu }
    : { onSelect, onOpen: openChassis, onOpenInside, onOpenShelf, onTraceFrom, ...readMenuActions, ...deviceMenu };
  const menuActionsRef = useRef(menuActions);
  useLayoutEffect(() => {
    menuActionsRef.current = menuActions;
  });
  const closeMenu = useCallback(() => setMenu(null), []);
  const openMenu = useCallback((event: { clientX: number; clientY: number; preventDefault(): void }, target: MenuTarget) => {
    const rect = containerRef.current?.getBoundingClientRect();
    // Nothing to offer (a reader on the empty canvas): the browser's own menu.
    if (!rect || menuItemsFor(target, menuActionsRef.current).length === 0) return;
    event.preventDefault();
    menuAtRef.current = { x: event.clientX - rect.left, y: event.clientY - rect.top };
    setAsk(null);
    setMenu({ x: event.clientX - rect.left, y: event.clientY - rect.top, target });
  }, []);
  // A row label has no menu of its own yet; it offers what the empty canvas does.
  const paneTarget = useCallback(
    (event: { clientX: number; clientY: number }): MenuTarget => {
      const rect = containerRef.current?.getBoundingClientRect();
      return {
        kind: 'pane',
        at: { screen: { x: event.clientX - (rect?.left ?? 0), y: event.clientY - (rect?.top ?? 0) }, flow: rf.screenToFlowPosition({ x: event.clientX, y: event.clientY }) },
      };
    },
    [rf],
  );
  const handleNodeContextMenu: NodeMouseHandler = useCallback(
    (event, node) => {
      if (node.type === 'looseCable') {
        if (passToWallThing(event.nativeEvent)) return;
        return openMenu(event, { kind: 'cable', id: (node.data as LooseCableNodeData).cable.id });
      }
      // r116: a portal tray has a menu of its own, and so has a port, not its device's.
      if (node.type === 'tray') return openMenu(event, { kind: 'tray', far: (node.data as PortalTrayNodeType['data']).far });
      const onPort = (event.target as Element | null)?.closest?.('[data-port-id]')?.getAttribute('data-port-id');
      if (onPort) return openMenu(event, { kind: 'port', id: onPort });
      // A device on a shelf, wall, desk or ceiling has the same menu as one in a rack unit.
      const onDevice = (event.target as Element | null)?.closest?.('[data-device-chassis]')?.getAttribute('data-device-chassis');
      if (onDevice) return openMenu(event, { kind: 'chassis', id: onDevice, on: node.id.startsWith('surface:') ? 'fixture' : 'occupant' });
      if (node.type === 'shelf') return openMenu(event, { kind: 'shelf', id: (node.data as ShelfPlateNodeType['data']).shelf.id });
      const parsedFree = parseFreeNodeId(node.id);
      const rackNode = parseNodeId(node.id);
      if (rackNode?.kind === 'rack') {
        const target = paneTarget(event);
        const rack = view.racks.find((r) => r.id === rackNode.id);
        const pos = rack ? rackPositions[rack.id] : undefined;
        if (rack && pos && target.kind === 'pane' && target.at) {
          const u = rack.heightU - Math.floor((target.at.flow.y - pos.y - RACK_HEADER_PX) / U_PX);
          const taken = [...rack.chassis, ...rack.shelves].some((c) => u >= c.positionU && u < c.positionU + c.heightU);
          if (u >= 1 && u <= rack.heightU && !taken) return openMenu(event, { kind: 'rack', id: rack.id, freeU: { u, ...target.at } });
        }
        return openMenu(event, { kind: 'rack', id: rackNode.id });
      }
      if (parsedFree) return openMenu(event, { kind: parsedFree.kind === 'box' ? 'free' : 'label', id: parsedFree.id });
      // A wall: its own menu offers cable runs (schema 0.23).
      if (node.id.startsWith('surface:')) return openMenu(event, { kind: 'surface', id: node.id.slice('surface:'.length) });
      openMenu(event, parseNodeId(node.id) ?? paneTarget(event));
    },
    [openMenu, paneTarget, view.racks, rackPositions],
  );
  const handleEdgeContextMenu: EdgeMouseHandler = useCallback(
    (event, edge) => {
      // Over a port or a device on a wall the menu is that thing's (`cableYield.ts`).
      if (passToWallThing(event.nativeEvent)) return;
      openMenu(event, edge.type === 'cable' ? { kind: 'cable', id: edge.id } : edge.type === 'line' ? { kind: 'line', id: edge.id.replace(/^line:/, '') } : paneTarget(event));
    },
    [openMenu, paneTarget],
  );
  const handlePaneContextMenu = useCallback(
    (event: { clientX: number; clientY: number; preventDefault(): void }) => openMenu(event, paneTarget(event)),
    [openMenu, paneTarget],
  );

  // Drag-to-connect (UI-SPEC "Cables", "Drag-to-connect") and cable
  // selection/hover (UI-SPEC "Selection").
  const [dragFromPortId, setDragFromPortId] = useState<string | null>(null);
  const [pendingConnect, setPendingConnect] = useState<PendingConnect | null>(null);
  const checks = useChecksApi();
  const [lastSheathByKind, setLastSheathByKind] = useState<LastSheathByKind>({});
  // Writes straight to `liveStore.ts` rather than to component state, so
  // hovering a cable or a rail hexagon never re-renders this component.
  const handleHoverCable = useCallback((cableId: string | null) => liveStore.setState({ hoveredCableId: cableId, hoverStack: [] }), [liveStore]);
  // The selected cable's two ports (a
  // hairline ring) and the port a refused cable drop landed on (a shake),
  // both toggled as a DOM class on the SAME `data-port-id` element
  // `litPortId`'s own effect below already targets, rather than threading a
  // new prop through `ChassisNode`/`ShelfPlate`/`SurfaceNode`'s three
  // separate data shapes for one hairline or one 220ms animation.
  const [shakingPortId, setShakingPortId] = useState<string | null>(null);
  const portShakeTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const triggerPortShake = useCallback((portId: string) => {
    if (portShakeTimer.current != null) clearTimeout(portShakeTimer.current);
    setShakingPortId(portId);
    portShakeTimer.current = setTimeout(() => setShakingPortId(null), SHAKE_MS);
  }, []);
  useEffect(
    () => () => {
      if (portShakeTimer.current != null) clearTimeout(portShakeTimer.current);
    },
    [],
  );
  // ADR-0050 §1: "a flip at rack scale" — session-only, per rack, like
  // `rackPositions` above; not a document fact (`RACK_GAP_PX`'s own rule).
  // The rack stop's own control (`RackNode.tsx`'s header). Takes precedence
  // over the row's own flip (below) for whichever rack it names — an
  // explicit rack-stop choice, not something a row flip should fight to
  // override.
  const [rackFacing, setRackFacing] = useState<Record<string, Facing>>({});
  // ADR-0050 §2: "per row at the closet stop" — keyed by `rows.ts`'s own
  // `rowKey`, since an unlabelled row has no other stable identity.
  const [rowFacing, setRowFacing] = useState<Record<string, Facing>>({});
  // UI-SPEC "Keeping it readable at forty cables" #2: "the band opens into
  // its members... then folds back on leave" — the one bundle currently
  // fanned open, or `null` when none is.
  const [fannedBundleKey, setFannedBundleKey] = useState<string | null>(null);

  // ADR-0050 §2: the closet stop's own layout unit. `rowViews` is `view.rows`
  // (or `rowsOf`'s fallback grouping when the document builder has not
  // populated it yet); `rowLayouts` resolves each row's own bay order
  // against its current flip — front keeps `view.rows`' own "bay ascending
  // as seen from the front" order, rear reverses it ("you have walked
  // round").
  const rowViews = useMemo(() => rowsOf(view), [view]);
  const rowLayouts = useMemo(
    () => rowViews.map((row, i) => layoutRow(row, rowFacing[rowKey(row, i)] ?? 'front')),
    [rowViews, rowFacing],
  );

  const livePortIds = useMemo(
    () => (dragFromPortId ? liveTargetPortIds(view, dragFromPortId, { finishLoose: onFinishCable != null }) : null),
    [view, dragFromPortId, onFinishCable],
  );

  // The draw rule itself runs once, in the caller (`racks/RacksPlace.tsx`,
  // which holds the `Document` a VLAN or a tag group needs); this only
  // filters the real `view.cables` down to the ids it was handed.
  // `drawnCableIds` absent means "All": every cable draws. The boxes
  // themselves (chassis, shelf, surface, portal tray) are built from the
  // real `view`, never this filtered list, so a hidden cable never removes
  // anything but itself, its bundle and nothing at all off a port's own
  // fill.
  // Each cable keeps its object across a new view while it reads the same, so the edges built from it compare by
  // identity, not member by member: an edit builds a new view of every cable (#72).
  const viewCables = useStableList(view.cables ?? NO_CABLES);
  const drawnCables = useMemo(
    () => (drawnCableIds ? viewCables.filter((c) => drawnCableIds.has(c.id)) : viewCables),
    [viewCables, drawnCableIds],
  );

  // Decision 7 — "Port fill comes from every cable, not only the drawn
  // ones": unlike `drawnCables` above, this reads the full `view.cables`,
  // so a hidden or filtered-out cable's two ports keep their fill.
  const freshPortSheath = useMemo(() => {
    const map = new Map<string, Sheath>();
    for (const cable of view.cables ?? []) {
      if (cable.sheath == null) continue;
      for (const end of cable.ends) {
        if ('portId' in end) map.set(end.portId, cable.sheath);
      }
    }
    return map;
  }, [view.cables]);
  // The previous map when no entry changed, so an edit that touches no cable
  // colour leaves every chassis, shelf and surface node as it was.
  const portSheath = caches.portSheath.get('portSheath', freshPortSheath, portSheathEqual);
  caches.portSheath.sweep();

  // ADR-0050 §2: "the closet stop arranges racks by row, bays left to right
  // as seen from the front." Every rack's position is derived from
  // `rowLayouts` — its row's band (top to bottom, `rowBandY`) and its bay
  // index within that row's *current* order (left to right, already
  // reversed for a row flipped to rear by `layoutRow` above). Recomputed
  // whenever `rowLayouts` itself changes — on mount, when the document's own
  // rows/racks change, and whenever any row's flip toggles — which is what
  // turns a row flip into "racks move to their mirrored places... nothing
  // remounts" (ADR-0050 §2): the same rack ids keep their React Flow node
  // identity, only the position each one is given changes, and
  // `drawing.css`'s own node transition is what makes that read as a slide
  // rather than a jump. A rack a person has freely dragged keeps that
  // position across renders where `rowLayouts` itself does not change (nothing
  // here runs merely because `rackPositions` changed); it is
  // only re-derived, like every other rack's, the next time a row's own flip
  // (or the document's row/bay data) actually changes.
  //
  // s6f #3: "only racks in the flipped row move, and a rack the person
  // dragged in that row moves by the mirror of its dragged offset, not to a
  // fresh slot." Two refinements on top of the paragraph above, which was
  // previously only true for a rack nobody had dragged: a row whose own
  // elevation did not just change (`prevRowElevationRef`, above) leaves
  // every rack in it untouched even though this effect is re-running (some
  // OTHER row's flip is what changed `rowLayouts`); and within a row whose
  // elevation did just change, a dragged rack is reflected across that
  // row's own width (`rows.ts`'s own `mirroredRackX`, its own doc — the
  // same position the ordinary `want` formula below would land a rack
  // sitting exactly on a bay slot on, generalised to whatever off-slot x a
  // drag left it at) rather than snapped to the bay index's fresh slot.
  useEffect(() => {
    const prevElevation = prevRowElevationRef.current;
    const nextElevation: Record<string, Facing> = {};
    setRackPositions((prev) => {
      const next = { ...prev };
      let changed = false;
      rowLayouts.forEach((layout, rowIndex) => {
        const key = rowKey(rowViews[rowIndex]!, rowIndex);
        nextElevation[key] = layout.elevation;
        const y = rowBandY(rowLayouts, rowIndex);
        const rowJustFlipped = (prevElevation[key] ?? 'front') !== layout.elevation;
        layout.racks.forEach((rack, bayIndex) => {
          // A rack a person placed by hand and saved (its `LayoutPin`, kept as
          // seen from the front): the saved place wins over the bay slot, and
          // is mirrored across the row while the row shows its rear. Re-read
          // on every document change, so a colleague's move lands here too.
          if (rack.pin) {
            const x = layout.elevation === 'rear'
              ? mirroredRackX(rack.pin.x, layout.racks.length, RACK_NODE_WIDTH, RACK_GAP_PX)
              : rack.pin.x;
            const have = prev[rack.id];
            if (have == null || have.x !== x || have.y !== rack.pin.y) {
              next[rack.id] = { x, y: rack.pin.y };
              changed = true;
            }
            return;
          }
          if (draggedRackIds.has(rack.id)) {
            if (!rowJustFlipped) return; // a dragged rack outside the row that just flipped: untouched
            const have = prev[rack.id];
            if (have == null) return; // nothing placed yet to mirror
            const mirroredX = mirroredRackX(have.x, layout.racks.length, RACK_NODE_WIDTH, RACK_GAP_PX);
            if (have.x !== mirroredX) {
              next[rack.id] = { x: mirroredX, y: have.y };
              changed = true;
            }
            return;
          }
          const want = { x: bayIndex * (RACK_NODE_WIDTH + RACK_GAP_PX), y };
          const have = prev[rack.id];
          if (have == null || have.x !== want.x || have.y !== want.y) {
            next[rack.id] = want;
            changed = true;
          }
        });
      });
      return changed ? next : prev;
    });
    prevRowElevationRef.current = nextElevation;
    // Not `draggedRackIds`: a drag must not re-run this; the next flip or
    // document change reads it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rowLayouts]);

  // What a fit frames besides racks and surfaces: the free things, and the trays over and under the racks.
  const alsoFramed = () => [...free.fitIds, ...rf.getNodes().filter((n) => n.type === 'tray').map((n) => ({ id: n.id }))];

  // How far the tool row, the zoom buttons and a sample's card reach over the pane now; null with no pane to
  // measure or nothing said to float over it.
  const coversNow = (): { pane: { width: number; height: number }; reach: FitCovers } | null => {
    const pane = containerRef.current;
    const over = covers?.();
    if (pane == null || over == null || pane.clientWidth === 0 || pane.clientHeight === 0) return null;
    const paneBox = pane.getBoundingClientRect();
    // One that is not on the page has no box, and so no reach.
    const boxOf = (el: Element | null) => {
      const box = el?.getBoundingClientRect();
      return box != null && box.width > 0 && box.height > 0 ? box : null;
    };
    const tools = boxOf(over.tools);
    const zoomButtons = boxOf(over.zoom);
    const card = boxOf(over.card);
    // An empty design's note sits above the zoom buttons: a fit keeps the rack's foot clear of it too (UI review polish).
    const hintBox = boxOf(over.hint ?? null);
    const footTop = Math.min(zoomButtons?.top ?? Infinity, hintBox?.top ?? Infinity);
    const cardAtFoot = card != null && card.top > paneBox.top + paneBox.height / 2;
    return {
      pane: { width: pane.clientWidth, height: pane.clientHeight },
      reach: {
        top: tools != null ? tools.bottom - paneBox.top : 0,
        // A card docked in the lower half of the pane (a phone's) is foot reach; one at the top left is a corner.
        bottom: Math.max(Number.isFinite(footTop) ? paneBox.bottom - footTop : 0, cardAtFoot && card != null ? paneBox.bottom - card.top : 0),
        corner: card != null && !cardAtFoot && card.right > paneBox.left && card.bottom > paneBox.top ? { width: card.right - paneBox.left, height: card.bottom - paneBox.top } : null,
      },
    };
  };

  // r159: Tab onto a thing on a wall or a shelf, or a port, brings it into view as React Flow does for a node, clear
  // of the tool row and the zoom buttons.
  useKeepWalkInView(containerRef, rf, () => coversNow()?.reach ?? null);

  // A fit with room left for what floats over the pane; unchanged where nothing does.
  // `bottomReach`: something else over the pane's foot to keep clear of too, such as an empty design's note.
  const clearOfCovers = <T extends { nodes: { id: string }[]; maxZoom: number; padding: number | FitSides }>(options: T, bottomReach = 0): T => {
    const now = coversNow();
    if (now == null) return options;
    const reach = bottomReach > now.reach.bottom ? { ...now.reach, bottom: bottomReach } : now.reach;
    const sides = paddingClearOf(reach, rf.getNodesBounds(options.nodes.map((n) => n.id)), now.pane, options.maxZoom);
    return sides == null ? options : { ...options, padding: sides };
  };

  // What a trace's path has room for: the pane as wide as it will be once the trace's panel has slid open beside
  // it, less the tool row at the top, and at the foot the zoom buttons or the small map, whichever reaches higher
  // (a path often ends in the corner the map sits in).
  const pathRoom = (): PathRoom | null => {
    const pane = containerRef.current;
    if (pane == null || pane.clientWidth === 0 || pane.clientHeight === 0) return null;
    const reach = coversNow()?.reach;
    const map = pane.querySelector('.canvas-minimap')?.getBoundingClientRect();
    const mapReach = map != null && map.height > 0 ? pane.getBoundingClientRect().bottom - map.top : 0;
    return { width: Math.max(1, pane.clientWidth - dockTravelLeft()), height: pane.clientHeight, top: reach?.top ?? 0, bottom: Math.max(reach?.bottom ?? 0, mapReach) };
  };

  // Fits every rack, no closer than the rack stop, on mount and when the set of
  // racks changes, once every rack has its position (a new one lands a render later).
  const rackIdsKey = view.racks.map((r) => r.id).join('|');
  const allRacksPositioned = view.racks.every((r) => rackPositions[r.id] != null);

  // Guards the race `shouldFitOnMount` above
  // documents — flips true on the first qualifying run and stays there, so
  // only that first run can ever be skipped.
  const hasFitOnceRef = useRef(false);
  // The request to show a device that the camera answered last (its effect is further down, after the bar's zoom).
  const handledShowRef = useRef<object | null>(null);
  useEffect(() => {
    if (!allRacksPositioned || view.racks.length === 0) return;
    const isFirstRun = !hasFitOnceRef.current;
    hasFitOnceRef.current = true;
    if (!lookSwitched && !shouldFitOnMount(isFirstRun, selected, showRequest != null && showRequest !== handledShowRef.current)) return; // a pending focus wins outright, once
    // Sign-off ui-r1-narrow: opened on a phone or at a tablet's width, the drawing fits whole. A camera kept from a
    // wide screen showed a phone nothing, and the racks at their stop left the walls and desks off screen.
    const narrowOpen = isFirstRun && isTabletNow();
    if (narrowOpen) restoredCameraRef.current = false;
    if (isFirstRun && restoredCameraRef.current && initialViewport != null) {
      // The camera was restored: that replaces the fit, unless it no longer shows anything that is drawn. A wall,
      // a desk and a box on the open canvas count as a rack does: a design left zoomed in on its desk reopens there.
      const pane = containerRef.current;
      const rects = [
        ...view.racks.flatMap((r) => {
          const at = rackPositions[r.id];
          return at == null ? [] : [{ x: at.x, y: at.y, width: RACK_NODE_WIDTH, height: rackNodeHeight(r) }];
        }),
        ...[...surfacesLayout.panels, ...(surfacesLayout.floor != null ? [surfacesLayout.floor] : [])].map((p) => ({ x: p.x, y: p.y, width: p.widthPx, height: p.heightPx })),
        ...free.rects(),
      ];
      if (pane == null || viewShowsAny(initialViewport, { width: pane.clientWidth, height: pane.clientHeight }, rects)) {
        return;
      }
      restoredCameraRef.current = false;
    }
    // Sign-off batch 5 (A): a phone opens at a readable zoom on the first rack, not the whole drawing at 20%. A
    // tablet's width still fits the whole.
    const phoneOpen = narrowOpen && isPhoneNow();
    const whole = isFirstRun && (fitWholeOnOpen || narrowOpen) && !phoneOpen;
    const raf = requestAnimationFrame(() => {
      const wholeOptions = clearOfCovers(closetFitViewOptions(view.racks, view.surfaces ?? [], alsoFramed()));
      const pane = containerRef.current;
      // The whole closet only when its names can still be read; otherwise the racks, at their own stop.
      let useWhole = whole;
      if (whole && !narrowOpen && pane != null && pane.clientWidth > 0 && pane.clientHeight > 0) {
        const bounds = rf.getNodesBounds(wholeOptions.nodes.map((n) => n.id));
        const fit = getViewportForBounds(bounds, pane.clientWidth, pane.clientHeight, wholeOptions.minZoom, wholeOptions.maxZoom, wholeOptions.padding);
        useWhole = openingFit(fit.zoom) === 'whole';
      }
      // An empty design's note sits low on the pane: fit the stand-in rack into the room above it, as well as
      // clear of the tool row and the zoom buttons (whichever reaches higher wins).
      const note = pane?.querySelector<HTMLElement>('.drawing-empty-hint')?.getBoundingClientRect();
      const paneBox = pane?.getBoundingClientRect();
      const noteReach = note != null && paneBox != null && note.height > 0 && note.top > paneBox.top ? Math.max(0, paneBox.bottom - note.top) : 0;
      const opening = useWhole ? wholeOptions : clearOfCovers(rackFitViewOptions(phoneOpen ? view.racks.slice(0, 1) : view.racks, phoneOpen ? [] : alsoFramed()), noteReach);
      void Promise.resolve(rf.fitView(opening)).then(() => {
        // A pane too short for the rack at its lowest fitting zoom crops the rack's top and foot equally, so the
        // header and the top units sit under the tool row (a laptop's 700px pane). Hang it from the top instead:
        // the first thing seen is the rack's name, and the foot is a scroll away.
        const now = coversNow();
        if (now == null) return;
        const bounds = rf.getNodesBounds(opening.nodes.map((n) => n.id));
        const vp = rf.getViewport();
        const clearTop = now.reach.top + COVER_GAP_PX;
        if (bounds.y * vp.zoom + vp.y < clearTop) void rf.setViewport({ x: vp.x, y: clearTop - bounds.y * vp.zoom, zoom: vp.zoom });
      });
    });
    return () => cancelAnimationFrame(raf);
    // `view.racks` itself is deliberately not a dependency: `rackIdsKey` is
    // its content identity (which racks exist), and that is the only
    // change this effect should react to. The array's own object identity
    // is not guaranteed stable across a caller's re-renders (nothing
    // requires the caller to memoise it), and re-fitting on every render
    // would fight a person's own scroll-zoom. `selected` is deliberately not
    // a dependency either — reading it fresh from the closure is exactly
    // right for `isFirstRun`'s one-time check (this effect's dependencies
    // are unrelated to selection changes, and adding `selected` here would
    // re-run the generic fit every time someone merely clicks something).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rackIdsKey, allRacksPositioned, rf]);

  // The percentage button's fit; never fires on the first render. Frames
  // every rack and every surface — the whole closet, not just its racks.
  const prevFitRequestRef = useRef(fitRequest);
  useEffect(() => {
    if (fitRequest == null || fitRequest === prevFitRequestRef.current) return;
    prevFitRequestRef.current = fitRequest;
    void rf.fitView(clearOfCovers(closetFitViewOptions(view.racks, view.surfaces ?? [], alsoFramed())));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only a press of the button refits
  }, [fitRequest, rf, view.racks, view.surfaces]);

  // Missing links' Go: glide to the loose end and keep the zoom at the rack stop or closer.
  // The request is kept until the node is there (the drawing may have only just mounted).
  const handledRevealRef = useRef<object | null>(null);
  useEffect(() => {
    if (revealRequest == null || revealRequest === handledRevealRef.current) return undefined;
    let frame = 0;
    let tries = 0;
    const attempt = () => {
      const n = rf.getInternalNode(looseCableNodeId(revealRequest.cableId));
      if (n == null) {
        tries += 1;
        if (tries < 30) frame = requestAnimationFrame(attempt);
        return;
      }
      handledRevealRef.current = revealRequest;
      void rf.setCenter(
        n.internals.positionAbsolute.x + (n.measured.width ?? LOOSE_NODE_W) / 2,
        n.internals.positionAbsolute.y + (n.measured.height ?? LOOSE_RUN_PX) / 2,
        { zoom: Math.max(rf.getZoom(), CAMERA_STOPS.rack / 100), ...GLIDE },
      );
    };
    attempt();
    return () => cancelAnimationFrame(frame);
  }, [revealRequest, rf]);

  // Called every frame of any camera move; sets state only when the camera
  // crosses into another stop or zoom band, so a wheel tick renders nothing.
  const cameraStopRef = useRef(cameraStop);
  const zoomBandRef = useRef(zoomBand);
  const [cableScale] = useState(() => new CableScale());
  const followCamera = useCallback((vp: Viewport) => {
    // Cables keep their on-screen width when zoomed out; a CSS property, so no cable re-renders.
    cableScale.follow(containerRef.current, vp.zoom);
    const pct = Math.round(vp.zoom * 100);
    sayZoom(pct);
    const stop = cameraStopAt(pct);
    if (stop !== cameraStopRef.current) {
      cameraStopRef.current = stop;
      setCameraStop(stop);
    }
    const band = zoomBandAt(Math.round(vp.zoom * 1000) / 10);
    if (band !== zoomBandRef.current) {
      zoomBandRef.current = band;
      setZoomBand(band);
    }
  }, [cableScale]);
  // A spot drawn since the last camera move gets the exact cable width too (`cableScale.ts`).
  useLayoutEffect(() => cableScale.refresh());
  const restoredPctRef = useRef<number | null>(initialViewport != null ? Math.round(initialViewport.zoom * 100) : null);
  const zoomRef = useRef(zoom);
  const onZoomChangeRef = useRef(onZoomChange);
  const onViewportSettledRef = useRef(onViewportSettled);
  useLayoutEffect(() => {
    zoomRef.current = zoom;
    onZoomChangeRef.current = onZoomChange;
    onViewportSettledRef.current = onViewportSettled;
  });
  useEffect(() => {
    if (initialViewport != null) onZoomChangeRef.current(Math.round(initialViewport.zoom * 100));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once, on mount
  }, []);
  // A move with a source event is a person's wheel, pinch or drag; a
  // programmatic `setCenter`, `fitView` or auto-pan has none.
  const personMovingRef = useRef(false);
  // The zoom (percent) a bar-driven glide is heading for, while it runs.
  const barGlideRef = useRef<number | null>(null);
  const handleMoveStart: OnMove = useCallback((event) => {
    if (event != null) {
      personMovingRef.current = true;
      setMenu(null);
    }
  }, []);
  const settled = useSettledView();
  const stubbedRef = useRef(new Set<string>());
  const handleMove: OnMove = useCallback((_event, vp) => followCamera(vp), [followCamera]);
  // The first frame, before any camera move: a fitted floor opens zoomed out.
  useLayoutEffect(() => followCamera(rf.getViewport()), [followCamera, rf]);
  // Gone, the bar goes back to the zoom its place holds.
  useEffect(() => () => sayZoom(null), []);
  const handleMoveEnd: OnMove = useCallback(
    (event, vp) => {
      personMovingRef.current = false;
      followCamera(vp);
      setZoomFloor((floor) => wheelFloor(floor, vp.zoom));
      settled.settle(vp);
      onViewportSettledRef.current?.(vp);
      const pct = Math.round(vp.zoom * 100);
      // A glide the bar asked for, cut short by the next press: its halfway zoom is not news.
      // Reporting it would send the bar back there and start a glide that the newer one cuts
      // short in turn, for ever.
      if (barGlideRef.current != null && pct !== barGlideRef.current && event == null) return;
      barGlideRef.current = null;
      if (pct !== zoomRef.current) onZoomChangeRef.current(pct);
    },
    [followCamera, settled.settle],
  );

  const { settleMoved, settlePlaced } = useSettle(containerRef, view);

  const triggerShake = useCallback((id: string) => {
    if (shakeTimer.current != null) clearTimeout(shakeTimer.current);
    setShakingId(id);
    shakeTimer.current = setTimeout(() => setShakingId(null), SHAKE_MS);
  }, []);

  useEffect(() => () => {
    if (shakeTimer.current != null) clearTimeout(shakeTimer.current);
  }, []);

  // Every rack's currently-drawn elevation: this rack's own flip
  // (`rackFacing`, the rack stop's control) when it has one, otherwise its
  // row's flip (`rowFacing`, the closet stop's control, defaulting to
  // front) — ADR-0050 §2: "per row at the closet stop and per rack at the
  // rack stop."
  const rowIndexByRackId = new Map<string, number>();
  rowViews.forEach((row, i) => row.racks.forEach((r) => rowIndexByRackId.set(r.id, i)));
  function elevationFor(rackId: string): Facing {
    const own = rackFacing[rackId];
    if (own) return own;
    const rowIndex = rowIndexByRackId.get(rackId);
    if (rowIndex == null) return 'front';
    return rowFacing[rowKey(rowViews[rowIndex]!, rowIndex)] ?? 'front';
  }

  // ADR-0052 §1/§4/§5 — the config drawer
  // (item 2, `renderConfigDrawer`) and the inside stop (item 3,
  // `renderInsideStop`) both key off "a chassis is selected" and "the
  // camera reads at a particular stop," which this component already
  // tracks; only the chassis lookup is new. A rack-mounted `Chassis` only —
  // ADR-0052 §5's scope is "the inside stop for a Junos SRX," a rack device,
  // and the faceplate/inside stops themselves are rack-elevation concepts
  // (`CAMERA_STOPS`) that a shelf occupant or surface fixture does not
  // share a camera reading with.
  const selectedChassis: ChassisView | null =
    selected?.kind === 'chassis' ? (view.racks.flatMap(rackDevices).find((c) => c.id === selected.id) ?? null) : null;
  // Motion #9: "A surface slides in from the right and out again; the
  // drawing beneath does not move" — content only, never whether to draw at
  // all: the caller decides that (`renderConfigDrawer`'s own doc, above) by
  // returning `null` when ADR-0052 §5's "canDraw or a capture exists" does
  // not hold, so this reads the same `!= null` check either way.
  const openedChassis = selectedChassis != null && opened?.id === selectedChassis.id ? selectedChassis : null;
  const configDrawerContent: ReactNode =
    openedChassis != null && opened?.view === 'config' ? (renderConfigDrawer?.(openedChassis) ?? null) : null;
  const insideStopContent: ReactNode =
    openedChassis != null && opened?.view === 'inside' ? (renderInsideStop?.(openedChassis) ?? null) : null;
  useEffect(() => {
    if (opened != null && selectedChassis?.id !== opened.id) setOpened(null);
  }, [opened, selectedChassis?.id]);
  useEffect(() => {
    if (openRequest != null) setOpened({ id: openRequest.id, view: openRequest.view });
  }, [openRequest]);
  // UI-SPEC "Config": "Plate stays above, dimmed" — pushed to
  // `liveStore.ts` below so `ChassisNode.tsx` applies its own dim class.
  const dimmedChassisId = configDrawerContent != null ? (selectedChassis?.id ?? null) : null;
  // Glyphs draw once a port is big enough to read; close in, a bundle is its separate cables.
  const showPortGlyphs = zoomBand >= PORTS_SHOWN_FROM_BAND;
  const splitBundles = zoomBand >= 200;

  // ADR-0052 §1, item 2 — resolves `litPortLabel` to a port id on the
  // selected chassis only: a line in one device's drawer has no business
  // lighting a same-labelled port on a different one.
  const litPortId =
    litPortLabel != null && selectedChassis != null ? (selectedChassis.ports.find((p) => p.label === litPortLabel)?.id ?? null) : null;

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const lit = container.querySelectorAll('.drawing-port--lit');
    lit.forEach((el) => el.classList.remove('drawing-port--lit'));
    if (litPortId == null) return;
    const matches = container.querySelectorAll(`[data-port-id="${CSS.escape(litPortId)}"]`);
    matches.forEach((el) => el.classList.add('drawing-port--lit'));
  }, [litPortId]);

  // "while a cable is selected its two ports
  // carry a hairline ring on the plate." Both real ends of the SELECTED
  // cable, wherever each sits (a rack chassis, a shelf occupant, a surface
  // fixture) — `null`/empty whenever the selection is not a cable, or that
  // cable has no real port end at all (an outside-only or unterminated one).
  const ringedPortIds = useMemo(() => {
    if (selected?.kind !== 'cable') return null;
    const cable = (view.cables ?? []).find((c) => c.id === selected.id);
    if (cable == null) return null;
    const ids = cable.ends
      .filter((e): e is { portId: string; chassisId: string; rackId: string | null } => 'portId' in e)
      .map((e) => e.portId);
    return ids.length > 0 ? new Set(ids) : null;
  }, [selected, view.cables]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const ringed = container.querySelectorAll('.drawing-port--ringed');
    ringed.forEach((el) => el.classList.remove('drawing-port--ringed'));
    if (ringedPortIds == null) return;
    ringedPortIds.forEach((portId) => {
      const matches = container.querySelectorAll(`[data-port-id="${CSS.escape(portId)}"]`);
      matches.forEach((el) => el.classList.add('drawing-port--ringed'));
    });
  }, [ringedPortIds]);

  // UI-SPEC "Motion" #2 — "Wrong drop: target
  // shakes once sideways, lead springs back to your hand." The chassis-drop
  // shake above (`triggerShake`/`shakingId`, `RackNode.tsx`) already covers
  // a device dropped nowhere or overlapping; a cable dropped on an
  // incompatible or already-cabled port had no shake at all before this
  // session (`handleConnectEnd`'s own file header, further down, on why) —
  // this is that gap closed, triggered from there, drawn here.
  useEffect(() => {
    const container = containerRef.current;
    if (!container || shakingPortId == null) return undefined;
    const matches = container.querySelectorAll(`[data-port-id="${CSS.escape(shakingPortId)}"]`);
    matches.forEach((el) => el.classList.add('drawing-port--shake'));
    return () => matches.forEach((el) => el.classList.remove('drawing-port--shake'));
  }, [shakingPortId]);

  // One stable function every node shares, rather than a closure per node.
  const handleSelectPort = useCallback((portId: string) => onSelect({ kind: 'port', id: portId }), [onSelect]);
  const handleSelectFixture = useCallback((fixtureId: string) => onSelect({ kind: 'fixture', id: fixtureId }), [onSelect]);

  // One stable function per node kind, shared instead of built fresh per
  // node per render.
  const onFlipRow = useCallback((key: string) => setRowFacing((prev) => ({ ...prev, [key]: prev[key] === 'rear' ? 'front' : 'rear' })), []);
  const onFlipRack = useCallback(
    (rackId: string) => setRackFacing((prev) => ({ ...prev, [rackId]: prev[rackId] === 'rear' ? 'front' : 'rear' })),
    [],
  );
  const onSelectShelf = useCallback((shelfId: string) => onSelect({ kind: 'shelf', id: shelfId }), [onSelect]);
  // A press on a thing on a shelf selects it, as a press on a device in a rack does, and leaves the camera where
  // it is. It used to glide to the faceplate stop: the thing left the pointer, so the second press of a
  // double-click missed it, and a press far out answered with a jump. At the faceplate stop the selected thing
  // still opens beside its shelf (`ShelfPlate.tsx`).
  const onSelectOccupant = useCallback((occupantId: string) => onSelect({ kind: 'occupant', id: occupantId }), [onSelect]);

  // One tray node per (rack, side, far label) group — `portals.ts` does the grouping; `buildDrawingNodes.ts` lays the boxes out.
  const portalGroups = useMemo(() => groupPortals(view), [view]);

  // ADR-0051 §1/§2, `design/places/renders/Surfaces.png`: the closet layout
  // places surfaces after the rows, walls to the right of their premises'
  // rows and the floor beneath. `rows.ts`'s own `layoutSurfaces` is pure pixel
  // arithmetic over the row block's own total footprint — never over which
  // order the racks within a row currently draw in — so a row's own flip
  // (`rowLayouts`, above) never moves a surface: "positions stable across
  // flips," `rows.ts`'s own file header on why.
  //
  // The row block's own footprint, and the least a panel is drawn (the height of the tallest rack here), are
  // `closetFootprint`'s: the same numbers `closetRightPx` lays the panels out from.
  const { rowsWidthPx, rowsHeightPx, panelHeightPx } = closetFootprint(view, RACK_NODE_WIDTH, rackHeightPx);
  const surfacesLayout = useMemo(
    () => layoutSurfaces(view.surfaces ?? [], rowsWidthPx, rowsHeightPx, panelHeightPx, U_PX, undefined, SURFACE_HEADER_PX),
    [view.surfaces, rowsWidthPx, rowsHeightPx, panelHeightPx],
  );

  // Every rack, chassis, shelf, surface and tray node this closet draws —
  // `buildDrawingNodes.ts`'s own pure function, so a vitest can exercise the same code and caches this component calls, with no DOM at all.
  const { nodes, selectedChassisFlowCentre, selectedPortOwnerCentre } = buildDrawingNodes(
    {
      view,
      rowViews,
      rowLayouts,
      rackPositions: rackDrag != null && rackPositions[rackDrag.id] != null ? { ...rackPositions, [rackDrag.id]: rackDrag.position } : rackPositions,
      cameraStop,
      elevationFor,
      canDraw,
      racksStay: tool === 'pan',
      portSheath,
      dragOverride,
      selectedChassisId: selectedChassis?.id ?? null,
      selected,
      handleSelectPort,
      handleSelectFixture,
      onFlipRow,
      onFlipRack,
      onSelectShelf,
      onOpenShelf,
      onResizeShelf,
      onSelectOccupant,
      onHoverInlet: handleHoverCable,
      surfacesLayout,
      portalGroups,
    },
    caches.nodes,
  );
  // A large drawing draws only what is on screen (`virtualise.ts`); each rack's reach takes in the cables drawn
  // whole near it (`rackReach.ts`).
  const large = drawsOnScreen(nodes.length);
  const reachHeld = useRef(newReachHeld()).current;
  const reachNodes = large ? reachNodesFor(nodes, reachHeld) : NO_REACH;
  // Walls and shelves measure their ports again at each band, those on screen first (`bandRemeasure.ts`).
  const remeasureKey = nodes.flatMap((n) => (n.type === 'surface' || n.type === 'shelf' ? [n.id] : [])).join('|');
  useBandRemeasure(remeasureKey, zoomBand, settled.rect);

  // Centres the selected chassis in the strip above the drawer at the faceplate
  // stop, once when the drawer opens or the chassis changes.
  const configDrawerOpen = configDrawerContent != null;
  useEffect(() => {
    if (!configDrawerOpen || selectedChassisFlowCentre == null) return;
    const zoomLevel = CAMERA_STOPS.faceplate / 100;
    const target = centreAboveDrawer(selectedChassisFlowCentre, zoomLevel, containerRef.current);
    if (target != null) void rf.setCenter(target.x, target.y, { zoom: zoomLevel, ...GLIDE });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `selectedChassisFlowCentre` is rebuilt fresh every render; listing it would fire this on every pixel of a pan or scroll.
  }, [configDrawerOpen, selectedChassis?.id, rf]);

  const insideOpen = insideStopContent != null;
  useEffect(() => {
    if (!insideOpen || selectedChassisFlowCentre == null) return;
    void rf.setCenter(selectedChassisFlowCentre.x, selectedChassisFlowCentre.y, { zoom: CAMERA_STOPS.inside / 100, ...GLIDE });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- as the drawer effect above: the centre is rebuilt every render.
  }, [insideOpen, selectedChassis?.id, rf]);

  // The camera follows the bar's zoom: about the chassis above an open drawer,
  // else about the pane centre. A person's own move reports its zoom at its end.
  useEffect(() => {
    if (personMovingRef.current) return;
    // A restored camera tells the bar its zoom (on mount) rather than being reset to the bar's. Once the bar
    // shows it the bar leads again; left waiting, + and - changed the number and never the drawing.
    const awaited = restoredPctRef.current;
    restoredPctRef.current = restoredZoomAwaited(awaited, zoom);
    if (restoredPctRef.current != null) return;
    const live = rf.getViewport();
    if (Math.round(live.zoom * 100) === zoom) return;
    if (awaited != null && initialViewport != null) {
      // The canvas opens no further out than the wheel goes, so a camera left further out than that (a fit of
      // a big closet) opened short of it. Put it where it was left, at once.
      void rf.setViewport(initialViewport);
      return;
    }
    const nextZoom = zoom / 100;
    if (GLIDE.duration > 0) barGlideRef.current = zoom;
    const pane = containerRef.current;
    const target = configDrawerOpen && selectedChassisFlowCentre != null ? centreAboveDrawer(selectedChassisFlowCentre, nextZoom, pane) : null;
    if (target != null) void rf.setCenter(target.x, target.y, { zoom: nextZoom, ...GLIDE });
    else void rf.setViewport(pane == null ? { ...live, zoom: nextZoom } : zoomAboutPaneCentre(live, nextZoom, pane.clientWidth, pane.clientHeight), { ...GLIDE });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reacts to the bar alone; the drawer and chassis are read as they are now.
  }, [zoom, rf]);

  // Search's pick of a device on a shelf or a wall: glide to it at the faceplate stop. It is drawn inside its
  // shelf's or its wall's node, so where it stands is read off the page. A device in a rack unit is left to the
  // config drawer's move above. The request is kept until the device is drawn (the drawing may have only just
  // mounted). After the bar's zoom effect, so that in a render with both this is the move that stands.
  useEffect(() => {
    if (showRequest == null || showRequest === handledShowRef.current) return undefined;
    const { deviceId } = showRequest;
    if (view.racks.some((r) => rackDevices(r).some((c) => c.id === deviceId))) {
      handledShowRef.current = showRequest;
      return undefined;
    }
    let frame = 0;
    let tries = 0;
    const attempt = () => {
      const el = containerRef.current?.querySelector(`[data-device-chassis="${CSS.escape(deviceId)}"]`);
      if (el == null) {
        tries += 1;
        if (tries < 30) frame = requestAnimationFrame(attempt);
        return;
      }
      handledShowRef.current = showRequest;
      const box = el.getBoundingClientRect();
      const centre = rf.screenToFlowPosition({ x: box.left + box.width / 2, y: box.top + box.height / 2 }, { snapToGrid: false });
      void rf.setCenter(centre.x, centre.y, { zoom: CAMERA_STOPS.faceplate / 100, ...GLIDE });
    };
    attempt();
    return () => cancelAnimationFrame(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- answers the request alone; the racks are read as they are now.
  }, [showRequest, rf]);

  // Pans the camera to the selected port's own owning box at the faceplate
  // stop (`buildDrawingNodes.ts` resolves which box that is). Already that close
  // with the box in view, it stays put: a glide would zoom back out and carry the
  // device from under the pointer, so the second click of a double-click missed
  // it (Key Maker, 31 October). Otherwise it waits out a double-click first, and
  // a double-click, which opens the device, cancels it.
  const selectedPortId = selected?.kind === 'port' ? selected.id : null;
  useEffect(() => {
    if (selectedPortId == null || selectedPortOwnerCentre == null) return;
    const centre = selectedPortOwnerCentre;
    const pane = containerRef.current?.getBoundingClientRect();
    const at = rf.flowToScreenPosition(centre);
    const inView = pane != null && at.x >= pane.left && at.x <= pane.right && at.y >= pane.top && at.y <= pane.bottom;
    if (inView && rf.getZoom() >= CAMERA_STOPS.faceplate / 100) return;
    const glide = window.setTimeout(() => {
      document.removeEventListener('dblclick', cancel, true);
      void rf.setCenter(centre.x, centre.y, { zoom: CAMERA_STOPS.faceplate / 100, ...GLIDE });
    }, DOUBLE_CLICK_MS);
    const cancel = () => window.clearTimeout(glide);
    document.addEventListener('dblclick', cancel, true);
    return () => {
      cancel();
      document.removeEventListener('dblclick', cancel, true);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `selectedPortOwnerCentre` is rebuilt fresh every render, the same reasoning as above.
  }, [selectedPortId, rf]);

  // ADR-0050 §1: "in the rear elevation a power lead ends on the inlet on
  // the face; in the front elevation it ends on the rail hexagon as today."
  // `findAnyPort` tells a PSU inlet apart from an ordinary faceplate port;
  // `elevationFor` (above) is which elevation the inlet's own rack is
  // currently drawn in — the front elevation still routes to the rack's own
  // rail handle (`RackNode.tsx`'s `psu.id`-keyed `Handle`).
  //
  // s6f #1: the rear elevation does NOT always route to the inlet's own
  // handle (`ChassisNode.tsx`'s `InletGlyph`) — that handle only exists once
  // the inlet strip itself has mounted and been measured, which the
  // faceplate stop's own zoomed-in read is the only stop that reliably
  // shows in time. At the closet and rack stops it routes to the chassis's
  // stable `INLET_ANCHOR_HANDLE_ID` instead — "the plate's inlet-end edge
  // (the same side the strip sits on)" — always present whenever the
  // chassis itself draws in the rear elevation, never gated on the strip's
  // own conditional mount.
  function resolveEnd(end: { portId: string; chassisId: string; rackId: string | null }): { nodeId: string; handleId: string } | null {
    const found = findAnyPort(view, end.portId);
    if (found) {
      if (found.isPsuInlet) {
        const via = powerLeadHandle(elevationFor(found.rack.id), cameraStop);
        if (via === 'rail') return { nodeId: rackNodeId(found.rack.id), handleId: end.portId };
        if (via === 'inlet') return { nodeId: chassisNodeId(found.chassis.id), handleId: end.portId };
        return { nodeId: chassisNodeId(found.chassis.id), handleId: INLET_ANCHOR_HANDLE_ID };
      }
      return { nodeId: chassisNodeId(end.chassisId), handleId: end.portId };
    }
    // ADR-0051 §1/§2: a `CableEnd` this drawing does not carry a rack
    // chassis for — a shelf occupant's own port or a surface fixture's —
    // resolved by `lookup.ts`'s own `resolvePlaceNode`, pure and shared with
    // its own tests: a shelf occupant's port routes to its shelf's one node
    // (`shelfNodeId`, now mounted above), a fixture's to its surface's one
    // node (`surfaceNodeId`), however deep it nests under a board — under
    // the SAME port id `ShelfPlate.tsx`/`SurfaceNode.tsx` render a `Handle`
    // for, `SurfaceNode.tsx` always, `ShelfPlate.tsx`'s own compact row
    // (`shelf.css`'s `.drawing-shelf__compact-port-handle`) with an
    // invisible one where there is no room to show the glyph.
    return resolvePlaceNode(view, end.portId) ?? null;
  }

  function portLabel(portId: string): string {
    return locatePort(view, portId)?.port.label || portId;
  }

  // Each plate's own port layout (`faceplate.ts`), so a cable can start at
  // its port's edge. A power inlet that routes to a rail or anchor has no box.
  const plates = new Map<string, { x: number; y: number; node: RFNode }>();
  for (const n of nodes) if (n.type === 'chassis') plates.set((n.data as ChassisNodeData).chassis.id, { x: n.position.x, y: n.position.y, node: n });
  // Asked for each cable end several times a render; the same while the view, the nodes and the stop are.
  const portBoxes = useCacheFor<PortPoint | null>([view, nodes, cameraStop]);
  function portBox(end: { portId: string; chassisId: string }): PortPoint | null {
    // A port's id is its own across the design, so it alone is the key: no string built per call.
    let box = portBoxes.get(end.portId);
    if (box === undefined) portBoxes.set(end.portId, (box = measurePortBox(end)));
    return box;
  }
  function measurePortBox(end: { portId: string; chassisId: string }): PortPoint | null {
    const plate = plates.get(end.chassisId);
    if (plate == null) return null;
    const data = plate.node.data as ChassisNodeData;
    const found = findAnyPort(view, end.portId);
    if (found?.isPsuInlet && powerLeadHandle(elevationFor(found.rack.id), cameraStop) !== 'inlet') return null;
    const items = plateItems(data.ports, data.inlets, data.elevation);
    const box = faceplateLayoutFor(items, data.chassis.heightU, data.chassis.hostname || UNNAMED_HOSTNAME).byId.get(end.portId);
    return box == null ? null : { x: plate.x + box.x, y: plate.y + box.y, w: box.w, h: box.h, row: box.row };
  }
  type RealEnd = { portId: string; chassisId: string; rackId: string | null; named?: CableEndName };
  /** An end a cable cannot reach: its device is not drawn ('gone', a floor not shown), or the port has no handle on
   * the face drawn ('rear'). It ends in a stub with a far-end tag instead (#462). */
  type CantEnds = readonly [('gone' | 'rear') | null, ('gone' | 'rear') | null];
  const NO_CANT: CantEnds = [null, null];
  // Where a planned cable's end lands: the node and handle a real cable to that port would use.
  const resolvePlanPort = (portId: string): PortTarget | null => {
    const at = locatePort(view, portId);
    if (at == null) return null;
    const end: RealEnd = at.place === 'chassis' ? { portId, chassisId: at.chassis.id, rackId: at.rack.id } : { portId, chassisId: '', rackId: null };
    const target = resolveEnd(end);
    return target == null ? null : { ...target, box: portBox(end) };
  };
  const realEndsOf = (cable: CableView): RealEnd[] => cable.ends.filter((e): e is RealEnd => 'portId' in e);

  // Far-apart cables draw as stubs with a tag naming the far end (ADR-0061 round 7).
  const chassisInfo = new Map<string, { hostname: string; rackLabel: string | null }>();
  for (const rack of view.racks) for (const c of rackDevices(rack)) chassisInfo.set(c.id, { hostname: c.hostname, rackLabel: rack.label });
  const centreOf = (b: PortPoint): { x: number; y: number } => ({ x: b.x + b.w / 2, y: b.y + b.h / 2 });
  const stubbed = stubbedRef.current;
  // A port with no box on the face shown (a rear port, seen from the front) stubs from its device's own box.
  const deviceBox = (chassisId: string): PortPoint | null => {
    const plate = plates.get(chassisId);
    return plate == null ? null : { x: plate.x, y: plate.y, w: RACK_INNER_PX, h: (plate.node.data as ChassisNodeData).chassis.heightU * U_PX };
  };
  // Where each rack is drawn, for "far away" (`farStubs.ts`).
  const rackAt = new Map<string, { x: number; y: number }>();
  for (const n of nodes) if (n.type === 'rack') rackAt.set((n.data as RackNodeData).rack.id, n.position);
  /** The stubs a cable or band draws instead of its whole line, and the boxes they start from; none: whole.
   * Each tag drawn is noted in `tagSpots`, to be spaced from the others once every edge is built. */
  const tagSpots: TagSpot[] = [];
  const shownZoom = tagZoom(settled.zoom);
  function stubFor(key: string, a: RealEnd, b: RealEnd, pa: PortPoint | null, pb: PortPoint | null, count = 1, note = true, cant: CantEnds = NO_CANT): Stubbed | undefined {
    let boxA = pa ?? deviceBox(a.chassisId);
    let boxB = pb ?? deviceBox(b.chassisId);
    // An end whose device is not drawn at all has no box: the stub at the other end carries the cable (#462).
    if (cant[0] === 'gone') boxA = boxB;
    if (cant[1] === 'gone') boxB = boxA;
    if (boxA == null || boxB == null) return undefined;
    const was = stubbed.has(key);
    // Drawing only what is on screen, an end is on screen as React Flow sees its device (`boxOffScreen`).
    const offOf = (box: PortPoint) => (large ? boxOffScreen(box, settled.rect, settled.zoom, was) : endOffScreen(centreOf(box), settled.rect, settled.zoom, was));
    const off = [offOf(boxA), offOf(boxB)] as const;
    const far = a.rackId != null && b.rackId != null && farApart(rackAt.get(a.rackId), rackAt.get(b.rackId), RACK_NODE_WIDTH + RACK_GAP_PX);
    // An end that cannot take the line (a floor not drawn, a rear port seen from the front) never draws it whole:
    // the end that can ends in a stub naming it, while on screen (#462).
    const forced = cant[0] != null || cant[1] != null;
    const which = forced ? ([cant[0] !== 'gone' && !off[0], cant[1] !== 'gone' && !off[1]] as const) : stubEnds(far, off, a.rackId != null && a.rackId === b.rackId);
    if (off[0] || off[1]) stubbed.add(key);
    else stubbed.delete(key);
    if (which == null) return undefined;
    const leads = leadsFor(boxA, boxB, { x: 0, y: 0 }, { x: 0, y: 0 });
    // The stub at `own` names the far end `far`, and clears `own`'s rack frame.
    const tag = (i: 0 | 1, farEnd: RealEnd, own: RealEnd): StubEnd | null => {
      if (!which[i]) return null;
      const info = chassisInfo.get(farEnd.chassisId);
      const named = farEnd.named;
      const farCant = cant[1 - i];
      const rack = own.rackId != null ? rf.getInternalNode(rackNodeId(own.rackId)) : undefined;
      const y = rack?.internals.positionAbsolute.y;
      const frame = y != null && rack?.measured.height != null ? { top: y, bottom: y + rack.measured.height } : undefined;
      // It leaves toward the nearer end of its rack (`stubOut`); zoomed far out it draws no tag (`TAGS_FROM_ZOOM`).
      const out = stubOut(i === 0 ? boxA : boxB, frame, i === 0 ? leads.a : leads.b);
      const port = farCant != null && named != null && named.port !== '' ? `${farCant === 'rear' ? 'rear ' : ''}${named.port}` : '';
      const far = { name: info?.hostname ?? named?.hostname ?? '', rack: info?.rackLabel ?? named?.rack ?? null, count, on: named?.on ?? null, port };
      const end: StubEnd = { text: stubTagText(far.name, far.rack, count, far.on, far.port), panTo: farEnd.chassisId, frame, out, far, noTag: settled.zoom < TAGS_FROM_ZOOM };
      if (note && end.noTag !== true) tagSpots.push({ key: `${key}:${i}`, own: own.chassisId, tip: stubRunFor(out, { dx: 0, dy: out.dir }, frame, shownZoom).end, dir: out.dir, end });
      return end;
    };
    return { stub: [tag(0, b, a), tag(1, a, b)], ends: [boxA, boxB] };
  }
  const handlePanTo = (chassisId: string) => {
    const n = rf.getInternalNode(chassisNodeId(chassisId));
    if (n == null) return;
    void rf.setCenter(n.internals.positionAbsolute.x + (n.measured.width ?? RACK_INNER_PX) / 2, n.internals.positionAbsolute.y + (n.measured.height ?? U_PX) / 2, { zoom: rf.getZoom(), ...GLIDE });
  };

  // Close in, every cable is its own line with each end's port named; the
  // labels are packed so none overlaps another.
  const endLabels = new Map<string, { text: string; dx: number; dy: number }>();
  if (splitBundles) {
    const items: LabelItem[] = [];
    for (const cable of drawnCables) {
      const real = realEndsOf(cable);
      if (real.length !== 2) continue;
      const boxes = [portBox(real[0]!), portBox(real[1]!)] as const;
      if (boxes[0] == null || boxes[1] == null) continue;
      const leads = leadsFor(boxes[0], boxes[1], { x: 0, y: 0 }, { x: 0, y: 0 });
      [leads.a, leads.b].forEach((lead, i) =>
        items.push({ key: `${cable.id}:${i}`, x: lead.x, y: lead.y, dir: lead.dir, text: portLabel(real[i]!.portId) }),
      );
    }
    const placed = placeLabels(items, 10 / (zoomBand / 100));
    for (const item of items) {
      const at = placed.get(item.key);
      if (at != null) endLabels.set(item.key, { text: item.text, ...at });
    }
  }

  // UI-SPEC "Keeping it readable at forty cables" #1: cables sharing both
  // ends (and the same lane/kind, `bundles.ts`'s own doc) draw as one band.
  // Decision 7 — "Bundles and the lit path count only drawn cables": built
  // off `drawnCables`, never the full `view.cables`, so a bundle with every
  // member hidden or filtered out is a bundle nobody should see either.
  const bundles = useMemo(() => groupBundles(drawnCables), [drawnCables]);

  // Cable runs (schema 0.23): each tray or lacing bar beside its rack, in flow space, and every
  // real tie on them as a point the cables it holds pass through.
  const runSegments: RunSegment[] = [];
  const waypointsByCable = new Map<string, Waypoint[]>();
  for (const n of nodes) {
    let host: { id: string; runs: readonly CableRunView[]; box: RackBox } | null = null;
    if (n.type === 'rack') {
      const rack = (n.data as RackNodeData).rack;
      host = { id: rack.id, runs: rack.cableRuns ?? [], box: { x: n.position.x, y: n.position.y, width: RACK_NODE_WIDTH, headerPx: RACK_HEADER_PX, frameHeight: rack.heightU * U_PX } };
    } else if (n.type === 'surface') {
      const placement = (n.data as SurfaceNodeData).placement;
      host = {
        id: placement.surface.id,
        runs: placement.surface.cableRuns ?? [],
        box: { x: n.position.x, y: n.position.y, width: placement.widthPx, headerPx: SURFACE_HEADER_PX, frameHeight: Math.max(0, placement.heightPx - SURFACE_HEADER_PX) },
      };
    }
    if (host == null) continue;
    for (const run of host.runs) {
      const line = rackRunLine(host.box, run.side);
      runSegments.push({ runId: run.id, hostId: host.id, ...line });
      for (const tie of run.ties) {
        const p = pointOnRun(line, tie.at);
        for (const id of tie.cableIds) {
          const list = waypointsByCable.get(id) ?? [];
          list.push({ ...p, vertical: line.vertical });
          waypointsByCable.set(id, list);
        }
      }
    }
  }
  const handleClipTie =
    canDraw && onEdit != null
      ? (p: { x: number; y: number }, cableIds: readonly string[]): boolean => {
          const hit = runUnder(runSegments, p);
          if (hit == null) return false;
          onEdit({ kind: 'cable-tie-add', runId: hit.run.runId, at: hit.at, cableIds });
          return true;
        }
      : undefined;

  // Cable-tied: cables leaving one device toward the same side gather into bundles with ties
  // (`cableRoute.ts`). Only cables drawn whole between two port boxes take part.
  const tiePlan = (() => {
    if (cableStyle !== 'tied') return null;
    const inputs: TieInput[] = [];
    for (const cable of drawnCables) {
      const real = realEndsOf(cable);
      if (real.length !== 2) continue;
      const a = portBox(real[0]!);
      const b = portBox(real[1]!);
      if (a == null || b == null || waypointsByCable.has(cable.id) || stubFor(cable.id, real[0]!, real[1]!, a, b, 1, false) != null) continue;
      inputs.push({ id: cable.id, chassis: [real[0]!.chassisId, real[1]!.chassisId], leads: leadsFor(a, b, { x: 0, y: 0 }, { x: 0, y: 0 }) });
    }
    return planTies(inputs);
  })();

  // One identity each, so an edge that draws the same keeps its object (`stableEdges.ts`).
  const edgeHandlers = useSteadyHandlers({
    selectCable: (cableId: string) => onSelect({ kind: 'cable', id: cableId }),
    panTo: handlePanTo,
    clipTie: (p: { x: number; y: number }, cableIds: readonly string[]): boolean => handleClipTie?.(p, cableIds) ?? false,
  });

  function cantOf(end: RealEnd): 'gone' | 'rear' | null {
    if (resolveEnd(end) == null) return 'gone';
    const found = findAnyPort(view, end.portId);
    return found != null && !found.isPsuInlet && plates.has(end.chassisId) && portBox(end) == null ? 'rear' : null;
  }

  function buildCableEdge(cable: CableView, portPairLabel?: string): CableEdgeType | null {
    const real = cable.ends.filter((e): e is RealEnd => 'portId' in e);
    const cant: CantEnds = real.length === 2 ? [cantOf(real[0]!), cantOf(real[1]!)] : NO_CANT;
    if (cant[0] === 'gone' && cant[1] === 'gone') return null; // neither end is drawn: nothing to anchor a stub on
    const outside = cable.ends.find((e): e is { outside: true; label: string } => 'outside' in e && e.outside);

    let target: { nodeId: string; handleId: string } | null = null;
    if (real.length === 2) {
      target = resolveEnd(cant[1] === 'gone' ? real[0]! : real[1]);
    } else if (outside) {
      const group = portalGroups.find((g) => g.cables.some((c) => c.cableId === cable.id));
      if (group) target = { nodeId: trayNodeId(group.key), handleId: 'tray' };
    }
    if (real.length === 0 || target == null) return null; // no real near end to draw from

    const source = resolveEnd(cant[0] === 'gone' ? real[1]! : real[0]);
    if (source == null) return null;

    const boxes: [PortPoint | null, PortPoint | null] = [portBox(real[0]!), real.length === 2 ? portBox(real[1]!) : null];
    const l0 = endLabels.get(`${cable.id}:0`);
    const l1 = endLabels.get(`${cable.id}:1`);
    const stubbedHere = real.length === 2 ? stubFor(cable.id, real[0]!, real[1]!, boxes[0], boxes[1], 1, true, cant) : undefined;
    const edgeData: CableEdgeData = {
      cable,
      onSelect: edgeHandlers.selectCable,
      onHoverChange: handleHoverCable,
      portPairLabel,
      ends: stubbedHere?.ends ?? (boxes[0] != null || boxes[1] != null ? boxes : undefined),
      endLabels: l0 != null && l1 != null ? [l0, l1] : undefined,
      stub: stubbedHere?.stub,
      onPanTo: edgeHandlers.panTo,
      dashed: dashedCableIds?.has(cable.id) ?? false,
      tied: tiePlan?.routes.get(cable.id),
      ties: tiePlan?.ties.get(cable.id),
      waypoints: orderedWaypoints(waypointsByCable.get(cable.id), boxes[0]),
      onClipTie: handleClipTie != null ? edgeHandlers.clipTie : undefined,
    };
    const edge: CableEdgeType = {
      id: cable.id,
      type: 'cable',
      source: source.nodeId,
      sourceHandle: source.handleId,
      target: target.nodeId,
      targetHandle: target.handleId,
      // Its name for a screen reader: its two ends, in place of React Flow's "Edge from <id> to <id>".
      ariaLabel: cableSays(view, cable),
      domAttributes: SAID_AS.cable,
      selectable: false, // selection is handled by CableEdge's own onClick, not React Flow's
      // Below a chassis's own `zIndex: 10`: names and ports draw above
      // cables, so pressing a port always starts a new cable.
      zIndex: 5,
      data: edgeData,
    };
    // Drawn whole between two racks' devices, it hangs on their reaches (`rackReach.ts`).
    return large && real.length === 2 ? onReach(edge, [real[0]!.rackId, real[1]!.rackId]) : edge;
  }

  function stubForBundle(bundle: Bundle, pa: PortPoint | null, pb: PortPoint | null): Stubbed | undefined {
    const m = realEndsOf(bundle.members[0]!);
    const a = m.find((e) => e.chassisId === bundle.chassisA);
    const b = m.find((e) => e.chassisId === bundle.chassisB);
    return a != null && b != null ? stubFor(bundle.key, a, b, pa, pb, bundle.members.length) : undefined;
  }

  const edges: Edge[] = [];
  // A stubbed cable is an edge per stub, each at its own device (`stubEdges.ts`).
  const splitStubsOf = (edge: CableEdgeType): CableEdgeType[] => {
    const real = realEndsOf(edge.data!.cable);
    return real.length === 2 ? splitStubs(edge, [real[0]!.chassisId, real[1]!.chassisId]) : [edge];
  };
  const bundledCableIds = new Set(splitBundles ? [] : bundles.filter((b) => b.members.length > 1).flatMap((b) => b.members.map((m) => m.id)));

  for (const bundle of splitBundles ? [] : bundles) {
    if (bundle.members.length === 1) continue; // a bundle of one is a plain cable, handled below
    const fanned = fannedBundleKey === bundle.key;
    // The band runs between the average of each side's own ports, not the device edge.
    const side = (chassisId: string): PortPoint | null => {
      const boxes = bundle.members
        .flatMap((m) => realEndsOf(m).filter((e) => e.chassisId === chassisId))
        .map(portBox)
        .filter((b): b is PortPoint => b != null);
      if (boxes.length === 0) return null;
      const mean = (f: (b: PortPoint) => number) => boxes.reduce((n, b) => n + f(b), 0) / boxes.length;
      return { x: mean((b) => b.x), y: mean((b) => b.y), w: mean((b) => b.w), h: mean((b) => b.h) };
    };
    const sides: [PortPoint | null, PortPoint | null] = [side(bundle.chassisA), side(bundle.chassisB)];
    const rackOf = (chassisId: string) => realEndsOf(bundle.members[0]!).find((e) => e.chassisId === chassisId)?.rackId;
    const stubbedHere = stubForBundle(bundle, sides[0], sides[1]);
    // Neither end boxed (rear ports): each line starts at its device's bundle handle, the left centre of the plate.
    // Worked out here, once, so the band can hang on its racks' reaches and its dip count towards what is on screen.
    const anchorOf = (chassisId: string) => {
      const plate = plates.get(chassisId);
      return plate == null ? null : { x: plate.x, y: plate.y + (plate.node.height ?? 0) / 2 };
    };
    const [anchorA, anchorB] = large && sides[0] == null && sides[1] == null && stubbedHere == null ? [anchorOf(bundle.chassisA), anchorOf(bundle.chassisB)] : [null, null];
    const bundleData: BundleEdgeData = {
      ...(anchorA != null && anchorB != null ? { anchors: [anchorA, anchorB] as [{ x: number; y: number }, { x: number; y: number }] } : {}),
      bundle,
      fanned,
      onFan: setFannedBundleKey,
      ends: stubbedHere?.ends ?? sides,
      stub: stubbedHere?.stub,
      onPanTo: edgeHandlers.panTo,
      onHoverChange: handleHoverCable,
      oneRack: rackOf(bundle.chassisA) != null && rackOf(bundle.chassisA) === rackOf(bundle.chassisB),
    };
    const band: BundleEdgeType = {
      id: `bundle:${bundle.key}`,
      type: 'bundle',
      source: chassisNodeId(bundle.chassisA),
      sourceHandle: '__bundle__',
      target: chassisNodeId(bundle.chassisB),
      targetHandle: '__bundle__',
      ariaLabel: cablesSay(view, bundle.members.length, bundle.chassisA, bundle.chassisB),
      domAttributes: SAID_AS.cables,
      selectable: false,
      zIndex: 5,
      data: bundleData,
    };
    // Stubs hang on their own devices (`stubEdges.ts`); a band drawn whole, on its racks' reaches (`rackReach.ts`).
    edges.push(...splitStubs(large ? onReach(band, [rackOf(bundle.chassisA), rackOf(bundle.chassisB)]) : band, [bundle.chassisA, bundle.chassisB]));

    if (fanned) {
      for (const member of bundle.members) {
        const real = member.ends.filter((e): e is { portId: string; chassisId: string; rackId: string | null } => 'portId' in e);
        const label = real.length === 2 ? `${portLabel(real[0].portId)} ↔ ${portLabel(real[1].portId)}` : undefined;
        const built = buildCableEdge(member, label);
        if (built) edges.push(...splitStubsOf(built));
      }
    }
  }

  for (const cable of drawnCables) {
    if (bundledCableIds.has(cable.id)) continue; // drawn above, as the bundle's band and (when fanned) its members
    const built = buildCableEdge(cable);
    if (built) edges.push(...splitStubsOf(built));
  }
  // Missing links: a cable with one end connected is no edge (it has no far node). It draws as a
  // column leaving its port, in one of two looks (`LooseCableNode.tsx`). Only for a port with a box
  // on a plate; a shelf's or surface's port has none, and such a cable is listed but not drawn.
  const looseKey: string[] = [];
  const looseBuilt: LooseCableNodeType[] = [];
  for (const cable of drawnCables) {
    if (cable.looseEnd !== true) continue;
    const end = realEndsOf(cable)[0];
    if (end == null || cable.ends.length !== 1) continue;
    const box = portBox(end);
    if (box == null) continue;
    const lead = leadsFor(box, null, { x: 0, y: 0 }, { x: 0, y: box.y + box.h / 2 }).a;
    const rect = looseRect(lead);
    const state = cable.needsFinishing === true ? 'needs-finishing' : 'unknown';
    const isSelected = selected?.kind === 'cable' && selected.id === cable.id;
    looseKey.push([cable.id, rect.x, rect.y, lead.dir, state, isSelected, cable.sheath, cable.kind].join('|'));
    looseBuilt.push({
      id: looseCableNodeId(cable.id),
      type: 'looseCable',
      position: { x: rect.x, y: rect.y },
      width: rect.width,
      height: rect.height,
      draggable: false,
      selectable: false,
      connectable: false,
      focusable: false,
      zIndex: 5,
      data: { cable, state, dir: lead.dir, selected: isSelected, onSelect: (id: string) => onSelect({ kind: 'cable', id }) } satisfies LooseCableNodeData,
    });
  }
  // The same nodes while nothing about them changed, so React Flow and the fades downstream see no news.
  const looseHeld = useRef<{ key: string; nodes: LooseCableNodeType[] }>({ key: '', nodes: [] });
  if (looseHeld.current.key !== looseKey.join(';')) looseHeld.current = { key: looseKey.join(';'), nodes: looseBuilt };
  const looseNodes = looseHeld.current.nodes;

  // The top cable layer: one edge, after every cable, that draws the pointed-at cable again on
  // top (`CableOverlayEdge.tsx`). It needs a node to hang on; any device's bundle handle will do.
  // A device on screen where there is one: drawing only what is on screen draws no edge on a device off it.
  let overlayAnchor: string | undefined;
  for (const [id, plate] of plates) {
    overlayAnchor ??= id;
    const box = deviceBox(id);
    if (large ? box != null && !boxOffScreen(box, settled.rect, settled.zoom, false) : !endOffScreen({ x: plate.x, y: plate.y }, settled.rect, settled.zoom, false)) {
      overlayAnchor = id;
      break;
    }
  }
  if (edges.length > 0 && overlayAnchor != null) {
    edges.push({
      id: CABLE_OVERLAY_EDGE_ID,
      type: 'cableOverlay',
      source: chassisNodeId(overlayAnchor),
      sourceHandle: '__bundle__',
      target: chassisNodeId(overlayAnchor),
      targetHandle: '__bundle__',
      selectable: false,
      focusable: false,
      // A second picture of a cable that has its own name: nothing for a screen reader.
      domAttributes: { 'aria-hidden': true },
      zIndex: 6,
      data: {},
    } satisfies CableOverlayEdgeType);
  }
  // One tag per device and side, then spaced apart (`stubs.ts`).
  packStubTags(mergePanelTags(tagSpots), shownZoom);
  const steadyEdges = useStableEdges(edges);

  // What a press on a node selects. With Shift held it adds to, or takes from, what is already picked.
  const pressNode = useCallback(
    (press: { shiftKey: boolean }, node: RFNode) => {
      if (free.onNodeClick(press, node)) return;
      // A wall, desk or ceiling: a click on its face or header, not on a fixture (which stops
      // the click itself), selects it.
      if (node.id.startsWith('surface:')) return onSelect({ kind: 'surface', id: node.id.slice('surface:'.length) });
      const parsed = parseNodeId(node.id);
      if (parsed == null) return;
      onSelect(parsed.kind === 'rack' ? { kind: 'rack', id: parsed.id } : { kind: 'chassis', id: parsed.id });
    },
    [onSelect, free.onNodeClick],
  );
  const handleNodeClick: NodeMouseHandler = pressNode;

  // Enter on the device, rack, shelf, wall or cable the keyboard is on selects it, as a press on it does
  // (`nodeKey.ts`). A band of several cables has no press of its own, and no Enter. Escape clears the selection
  // and leaves the keyboard where it was.
  const handleCanvasKey = useCallback(
    (event: ReactKeyboardEvent) => {
      keepRing(event.nativeEvent);
      const on = enterOn(event.nativeEvent);
      if (on == null) return;
      if (on.kind === 'edge') {
        if (rf.getEdge(on.id)?.type === 'cable') onSelect({ kind: 'cable', id: on.id });
        return;
      }
      const node = rf.getNode(on.id);
      if (node == null) return;
      // A shelf's press is its own (`ShelfPlate.tsx`), and never reaches the canvas's.
      if (node.type === 'shelf') (node.data as ShelfPlateNodeType['data']).onSelectShelf();
      else pressNode(event, node);
    },
    [rf, onSelect, pressNode],
  );

  // r116: a port or a cable has no inside, so a double-click on one opens its panel (ADR-0091 decision 3).
  const openPanelFor = useCallback(
    (selection: Selection) => {
      onSelect(selection);
      window.dispatchEvent(new CustomEvent(SHOW_DETAILS_EVENT));
    },
    [onSelect],
  );
  const handleCableDoubleClick = useCallback(
    (event: ReactMouseEvent) => {
      // Over a port or a device on a wall the double-click is that thing's (`cableYield.ts`).
      if (passToWallThing(event.nativeEvent)) return;
      const landed = (event.target as Element | null)?.closest?.('[data-cable-id]')?.getAttribute('data-cable-id');
      // Where cables cross, Details opens on the one the pointer picked, as a press shows that one's card.
      if (landed && doubleClickAnswer('cable') === 'panel') openPanelFor({ kind: 'cable', id: cableMeant(liveStore, landed) });
    },
    [openPanelFor, liveStore],
  );

  const handleNodeDoubleClick: NodeMouseHandler = useCallback(
    (event, node) => {
      const onPort = (event.target as Element | null)?.closest?.('[data-port-id]')?.getAttribute('data-port-id');
      if (onPort && doubleClickAnswer('port') === 'panel') return openPanelFor({ kind: 'port', id: onPort });
      const freeBox = parseFreeNodeId(node.id);
      if (freeBox?.kind === 'box' && onOpenDevice) return openChassis(freeBox.id);
      if (free.onNodeDoubleClick(node)) return;
      // A shelf or a wall: a double-click on a device on it opens that device; anywhere else on a shelf's tray steps
      // into the shelf (`doubleClick.ts`).
      if (node.type === 'shelf' || node.type === 'surface') {
        const onDevice = (event.target as Element | null)?.closest?.('[data-device-chassis]')?.getAttribute('data-device-chassis') ?? null;
        const into = holderDoubleClick(node.type, onDevice);
        if (into?.open === 'device') openChassis(into.id);
        else if (into?.open === 'shelf') onOpenShelf?.((node.data as ShelfPlateNodeType['data']).shelf.id);
        return;
      }
      const parsed = parseNodeId(node.id);
      if (parsed?.kind === 'chassis') openChassis(parsed.id);
      // r116: a double-click on a rack fits that rack to the view.
      if (parsed?.kind === 'rack' && doubleClickAnswer('rack') === 'fit') void rf.fitView({ nodes: [{ id: node.id }], padding: 0.1, minZoom: MIN_ZOOM, maxZoom: CAMERA_STOPS.faceplate / 100, ...GLIDE });
    },
    [openChassis, onOpenDevice, onOpenShelf, openPanelFor, free.onNodeDoubleClick, rf],
  );

  const chassisHeightUFor = (node: FlowNode): number =>
    node.type === 'chassis' ? (node.data as ChassisNodeData).chassis.heightU : 1;

  // Where the pointer last went down, and how far it had gone when React Flow began the drag (`dragLost.ts`).
  const pressAtRef = useRef<{ x: number; y: number } | null>(null);
  const dragLostRef = useRef({ x: 0, y: 0 });
  const handleNodeDragStart: OnNodeDrag = useCallback(
    (event, node, dragged) => {
      dragLostRef.current = dragLost(pressAtRef.current, pointerAt(event), rf.getZoom());
      setNodeDragging(true);
      free.onNodeDragStart(node, dragged);
    },
    [free.onNodeDragStart, rf],
  );

  const settleView = settled.settle;
  const handleNodeDrag: OnNodeDrag = useCallback(
    (_event, node, dragged) => {
      // Held at the pane's edge the view pans by itself, and a pan's end is not announced until it stops. The
      // view the stubs go by is told here, or a rack carried along with the view reads as off screen and its
      // own cables are cut to stubs.
      settleView(rf.getViewport());
      if (free.onNodeDrag(node, dragged)) return;
      const parsed = parseNodeId(node.id);
      // Under the pointer as it was picked up, not a first step behind it (`dragLost.ts`).
      const position = { x: node.position.x + dragLostRef.current.x, y: node.position.y + dragLostRef.current.y };
      if (parsed?.kind === 'rack') {
        setRackDrag({ id: parsed.id, position });
        return;
      }
      if (parsed?.kind !== 'chassis') return;

      setDragOverride({ id: node.id, position });

      const heightU = chassisHeightUFor(node as FlowNode);
      const centre = { x: position.x + RACK_INNER_PX / 2, y: position.y + (heightU * U_PX) / 2 };
      const rack = rackAtPoint<RackView>(view.racks, rackPositions, centre, RACK_NODE_WIDTH);
      if (rack == null) {
        setDropPreview({});
        return;
      }
      const rackPos = rackPositions[rack.id];
      const offsetFromTop = position.y - rackPos.y - RACK_HEADER_PX;
      const positionU = snapDropToU(rack.heightU, offsetFromTop, heightU);
      const valid = !overlapsRack(rack, { id: parsed.id, positionU, heightU });
      setDropPreview({ [rack.id]: { fromU: positionU, toU: positionU + heightU - 1, valid } });
    },
    [view.racks, rackPositions, free.onNodeDrag, settleView, rf],
  );

  const handleNodeDragStop: OnNodeDrag = useCallback(
    (_event, node) => {
      setNodeDragging(false);
      if (free.onNodeDragStop(node)) return;
      const parsed = parseNodeId(node.id);
      if (parsed == null) return;
      // Where it was drawn as it was let go (`dragLost.ts`).
      const position = { x: node.position.x + dragLostRef.current.x, y: node.position.y + dragLostRef.current.y };

      if (parsed.kind === 'rack') {
        setRackPositions((prev) => ({ ...prev, [parsed.id]: position }));
        setRackDrag(null);
        // Saved as seen from the front, so a row shown from the rear stores
        // the mirror of where the rack was dropped. Read-only viewers have no
        // `onMoveFree`, and their drag lasts only this session.
        const layout = rowLayouts.find((l) => l.racks.some((r) => r.id === parsed.id));
        const frontX = layout?.elevation === 'rear'
          ? mirroredRackX(position.x, layout.racks.length, RACK_NODE_WIDTH, RACK_GAP_PX)
          : position.x;
        if (onMoveFree) {
          // Saved: the pin now speaks for this rack, and undoing the move
          // returns it to its bay slot.
          onMoveFree([{ id: parsed.id, x: frontX, y: position.y }]);
          return;
        }
        // s6f #3: once a person has placed this rack by hand, the row-flip
        // layout effect (above) stops snapping it to a freshly computed bay
        // slot and mirrors its own position instead.
        setDraggedRackIds((prev) => (prev.has(parsed.id) ? prev : new Set(prev).add(parsed.id)));
        return;
      }

      const heightU = chassisHeightUFor(node as FlowNode);
      const centre = { x: position.x + RACK_INNER_PX / 2, y: position.y + (heightU * U_PX) / 2 };
      const rack = rackAtPoint<RackView>(view.racks, rackPositions, centre, RACK_NODE_WIDTH);

      setDropPreview({});
      setDragOverride(null);

      if (rack == null) {
        triggerShake(node.id);
        return;
      }
      const rackPos = rackPositions[rack.id];
      const offsetFromTop = position.y - rackPos.y - RACK_HEADER_PX;
      const positionU = snapDropToU(rack.heightU, offsetFromTop, heightU);
      if (overlapsRack(rack, { id: parsed.id, positionU, heightU })) {
        triggerShake(rackNodeId(rack.id));
        return;
      }
      onMove(parsed.id, rack.id, positionU);
      settleMoved(parsed.id);
    },
    [view.racks, rackPositions, rowLayouts, onMove, onMoveFree, triggerShake, free.onNodeDragStop, settleMoved],
  );

  const handleDragOver = useCallback(
    (event: DragEvent<HTMLDivElement>) => {
      if (!canDraw) return; // ADR-0052 §5: a reader's palette drop is refused, not merely ignored on drop
      if (!event.dataTransfer.types.includes(PALETTE_DRAG_MIME)) return;
      event.preventDefault();
      event.dataTransfer.dropEffect = 'copy';
      // Light the unit the item would land in (the size is only known from the drag start).
      const heightU = getDraggedUnits();
      const rack =
        heightU == null
          ? null
          : rackAtPoint<RackView>(view.racks, rackPositions, rf.screenToFlowPosition({ x: event.clientX, y: event.clientY }), RACK_NODE_WIDTH);
      if (heightU == null || rack == null) {
        setDropPreview((prev) => (Object.keys(prev).length === 0 ? prev : {}));
        return;
      }
      const y = rf.screenToFlowPosition({ x: event.clientX, y: event.clientY }).y;
      const positionU = snapDropToU(rack.heightU, y - rackPositions[rack.id].y - RACK_HEADER_PX, heightU);
      const next = { fromU: positionU, toU: positionU + heightU - 1, valid: !overlapsRack(rack, { positionU, heightU }) };
      setDropPreview((prev) => {
        const cur = prev[rack.id];
        return cur && cur.fromU === next.fromU && cur.toU === next.toU && cur.valid === next.valid ? prev : { [rack.id]: next };
      });
    },
    [canDraw, rf, view.racks, rackPositions],
  );

  const handleDragLeave = useCallback((event: DragEvent<HTMLDivElement>) => {
    if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
    setDropPreview((prev) => (Object.keys(prev).length === 0 ? prev : {}));
  }, []);

  const handleDrop = useCallback(
    (event: DragEvent<HTMLDivElement>) => {
      if (!canDraw) return; // ADR-0052 §5: no placement for a reader, even if a drop event somehow reaches here
      setDropPreview({});
      const raw = event.dataTransfer.getData(PALETTE_DRAG_MIME);
      if (!raw) return;
      event.preventDefault();
      const payload = decodePaletteDrag(raw);
      if (payload == null) return;

      const flowPoint = rf.screenToFlowPosition({ x: event.clientX, y: event.clientY });
      const rack = rackAtPoint<RackView>(view.racks, rackPositions, flowPoint, RACK_NODE_WIDTH);
      const onSurface = rack == null && onPlaceOnSurface ? surfaceDropAt(event.clientX, event.clientY, rf.getZoom()) : null;
      if (onSurface != null) {
        onPlaceOnSurface!(onSurface.surfaceId, { vendor: payload.vendor, model: payload.model, role: payload.role }, onSurface.xMm, onSurface.yMm);
        return;
      }
      if (rack == null) {
        free.dropBox(payload.role ?? null, flowPoint, payload.role === undefined ? { vendor: payload.vendor, model: payload.model } : undefined);
        return;
      }
      const rackPos = rackPositions[rack.id];
      const offsetFromTop = flowPoint.y - rackPos.y - RACK_HEADER_PX;
      const positionU = snapDropToU(rack.heightU, offsetFromTop, payload.rackUnits);
      if (overlapsRack(rack, { positionU, heightU: payload.rackUnits })) {
        triggerShake(rackNodeId(rack.id));
        return;
      }
      settlePlaced(rack.id, positionU);
      onPlace(rack.id, { vendor: payload.vendor, model: payload.model, role: payload.role }, positionU);
    },
    [rf, view.racks, rackPositions, onPlace, onPlaceOnSurface, triggerShake, canDraw, free.dropBox, settlePlaced],
  );

  // UI-SPEC "Drag-to-connect": "the lead droops live between the fixed
  // port and the pointer; only ports compatible with the origin stay
  // live... a port that already has a cable is never a target."
  const isValidConnection: IsValidConnection = useCallback(
    (edgeOrConnection) => {
      if (!canDraw) return false; // ADR-0052 §5: belt-and-braces alongside `nodesConnectable={canDraw}` above
      const fromId = edgeOrConnection.sourceHandle;
      const toId = edgeOrConnection.targetHandle;
      if (!fromId || !toId || fromId === toId) return false;
      // ADR-0051 §1: `locatePort`, not `findPort` — a live drag may start or
      // end on a shelf occupant's port or a surface fixture's own (both draw
      // real `Handle`s now, `SurfaceNode.tsx`), not only a rack chassis's.
      const from = locatePort(view, fromId);
      const to = locatePort(view, toId);
      if (!from || !to) return false;
      if ((from.port.cable ?? null) != null) return false;
      // A one-ended cable's port is a target: dropping a free port on it plugs the second end in.
      if ((to.port.cable ?? null) != null && !(isLoosePort(to.port) && onFinishCable != null)) return false;
      return compatible(from.port.connector, to.port.connector).ok;
    },
    [view, canDraw, onFinishCable],
  );

  const handleConnectStart: OnConnectStart = useCallback((_event, params) => {
    setDragFromPortId(params.handleId ?? null);
  }, []);

  // UI-SPEC "Drag-to-connect": "drop on a live port opens the colour
  // picker... drop anywhere else, or Escape, cancels with nothing
  // recorded." A drop that lands on an incompatible or already-cabled port
  // is simply not `isValid` — `connectionState.isValid` reflects
  // `isValidConnection` above — so it falls through to the same "nothing
  // recorded" path as a drop on empty canvas.
  //
  // UI-SPEC "Motion" #2 — "Wrong drop: target
  // shakes once sideways, lead springs back to your hand." Previously true
  // only for a chassis dropped nowhere or overlapping (`overlapsRack`'s own
  // shake below); a wrong CABLE drop had no shake at all. The lead itself
  // already "springs back" for free — `setDragFromPortId(null)` just below
  // is what stops the live droop drawing at all, and React Flow's own
  // connection-in-progress state unmounts the SAME instant, so nothing ever
  // lingers mid-air to animate back. The shake is the other half: only when
  // the drop actually landed on some OTHER real port (`toHandleId`) rather
  // than empty canvas, which refuses nothing in particular to shake.
  const handleConnectEnd: OnConnectEnd = useCallback(
    (_event, connectionState: FinalConnectionState) => {
      setDragFromPortId(null);
      const toHandleId = connectionState.toHandle?.id ?? null;
      const fromHandleId = connectionState.fromHandle?.id;
      if (!connectionState.isValid) {
        if (toHandleId != null) triggerPortShake(toHandleId);
        // Checks: say why the drop could not work (the card, at the pointer).
        if (toHandleId != null && fromHandleId && fromHandleId !== toHandleId) checks?.guardCable(fromHandleId, toHandleId, mediaCandidates(view, fromHandleId, toHandleId));
        return;
      }
      if (!fromHandleId || !toHandleId) return;
      const from = locatePort(view, fromHandleId);
      const to = locatePort(view, toHandleId);
      if (!from || !to) return;
      // The far port holds a one-ended cable: this plugs its second end in, with no new cable and no
      // picker. The same Checks guard runs as for a new cable, on the cable's own media when it has one,
      // except that the cable's own near port is not "already cabled" by it. A free port that is already
      // cabled is still refused.
      if (to.port.cable != null && isLoosePort(to.port)) {
        if (!compatible(from.port.connector, to.port.connector).ok) {
          triggerPortShake(toHandleId);
          return;
        }
        const own = view.cables.find((c) => c.id === to.port.cable?.cableId);
        const medias = own?.media ? [own.media] : mediaCandidates(view, fromHandleId, toHandleId);
        if (checks?.guardCable(fromHandleId, toHandleId, medias, toHandleId)) return;
        onFinishCable?.(to.port.cable.cableId, fromHandleId);
        return;
      }
      // Checks: a refused cable is never drawn; a failure of the checks themselves is a pass.
      if (checks?.guardCable(fromHandleId, toHandleId, mediaCandidates(view, fromHandleId, toHandleId))) return;
      const result = compatible(from.port.connector, to.port.connector);
      if (!result.ok) return;

      // `connectionState.to` is screen space already (`@xyflow/system`'s own
      // `onPointerUp`: a valid drop's `to` is `rendererPointToPoint`, the
      // same conversion `flowToScreenPosition` does), but relative to the
      // React Flow container's own top-left, not the page's — add the
      // container's own offset to get real page coordinates for the
      // picker's `position: fixed` overlay.
      const rect = containerRef.current?.getBoundingClientRect();
      setPendingConnect({
        fromPortId: fromHandleId,
        toPortId: toHandleId,
        kind: result.kind,
        screenX: (rect?.left ?? 0) + connectionState.to.x,
        screenY: (rect?.top ?? 0) + connectionState.to.y,
      });
    },
    [view, triggerPortShake, checks, onFinishCable],
  );

  const handlePickerConfirm = useCallback(
    (sheath: Sheath) => {
      if (!pendingConnect) return;
      setLastSheathByKind((prev) => ({ ...prev, [pendingConnect.kind]: sheath }));
      markFreshCable(pendingConnect.fromPortId, pendingConnect.toPortId);
      onConnect?.(pendingConnect.fromPortId, pendingConnect.toPortId, sheath);
      setPendingConnect(null);
    },
    [pendingConnect, onConnect],
  );

  const handlePickerCancel = useCallback(() => setPendingConnect(null), []);

  // UI-SPEC "Delete/Backspace on a selected cable calls onDisconnect after
  // nothing else" extends to a selected device: `'chassis'` is always a
  // real device; `'occupant'`/`'fixture'` also match a passive fixture
  // (out of scope), so those two are checked against the view first.
  // React Flow's delete handling stays off (`deleteKeyCode={null}` below)
  // for racks, which have no delete feature yet.
  //
  // ADR-0053 §1/§3 — ctrl Z / Ctrl Shift Z, at
  // this SAME listener (the brief's own words: "at the existing keydown
  // site"), ignored while focus sits in an input, textarea, select or any
  // `contenteditable` — the Trail's own comment box and the Notes editor's
  // own add box (`racks/Trail.tsx`, `drawing/Editor.tsx`) both hold real
  // text fields a browser's own Ctrl Z already has a meaning for, and this
  // canvas has no business stealing that keystroke out of a field someone
  // is typing into.
  useEffect(() => {
    // The key's own target counts too: a field Escape closes is gone before this listener hears the key.
    const focusIsInAField = (event?: KeyboardEvent) => isTypingTarget(event?.target ?? null) || isTypingTarget(document.activeElement);

    function onKeyDown(event: KeyboardEvent) {
      // An arrow key, Delete or Backspace pressed on a button or a list outside the drawing that the keyboard
      // walked to, or that used the key itself, is not for the selection (`keyOwner.ts`).
      if (plainKeyIsElsewhere(event, containerRef.current)) return;
      // A device in a rack: Up and Down move it a unit, Ctrl+D duplicates, Ctrl+C and Ctrl+V copy and paste.
      if (
        rackDeviceKey(event, {
          racks: view.racks,
          selected,
          canDraw,
          clipboard: rackClipboardRef,
          onMove,
          onDuplicate: onDuplicateDevice,
          onPaste: onPasteDevice,
          shake: (rackId) => triggerShake(rackNodeId(rackId)),
        })
      )
        return;
      if (free.onKeyDown(event)) return;
      if (event.key === 'Escape' && !event.defaultPrevented && !focusIsInAField(event)) {
        if (openedRef.current != null) setOpened(null);
        else if (selected != null) onSelect(null);
        return;
      }
      if (!canDraw) return; // ADR-0052 §5: a reader deletes nothing, undoes nothing
      if ((event.key === 'z' || event.key === 'Z') && (event.ctrlKey || event.metaKey)) {
        if (focusIsInAField()) return;
        event.preventDefault();
        if (event.shiftKey) onRedo?.();
        else onUndo?.();
        return;
      }
      if (event.key !== 'Delete' && event.key !== 'Backspace') return;
      if (focusIsInAField()) return;
      if (selected?.kind === 'cable') {
        event.preventDefault();
        onDisconnect?.(selected.id);
        return;
      }
      if (selected?.kind === 'chassis') {
        event.preventDefault();
        onRemoveDevice?.(selected.id);
        return;
      }
      if (selected?.kind === 'occupant') {
        if (findOccupant(view, selected.id)?.occupant.kind !== 'chassis') return;
        event.preventDefault();
        onRemoveDevice?.(selected.id);
        return;
      }
      if (selected?.kind === 'fixture') {
        if (findFixture(view, selected.id)?.fixture.kind !== 'chassis') return;
        event.preventDefault();
        onRemoveDevice?.(selected.id);
        return;
      }
      // An empty rack, shelf or wall, as its Remove does; one with something on it stays, and its
      // panel's greyed Remove says why.
      if (selected?.kind === 'rack' || selected?.kind === 'shelf' || selected?.kind === 'surface') {
        if (onEdit == null || holderOf(view, selected.id)?.onIt !== '') return;
        event.preventDefault();
        if (onEdit({ kind: 'holder-remove', id: selected.id }) == null) onSelect(null);
      }
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [selected, onSelect, onDisconnect, onRemoveDevice, onEdit, canDraw, onUndo, onRedo, view, free.onKeyDown, onMove, onDuplicateDevice, onPasteDevice, triggerShake]);

  // `useLayoutEffect`, not `useEffect` — commits before the browser paints, so a node subscribed to one of these never draws one frame stale.
  useLayoutEffect(() => {
    liveStore.setState({
      selected,
      dragFromPortId,
      livePortIds: livePortIds ?? EMPTY_STRING_SET,
      dropPreview,
      shakingRackId: shakingId,
      dimmedChassisId,
      cameraStop,
      showPortGlyphs,
      splitBundles,
      keyCableIds: keyCableIds ?? null,
      cableStyle,
      cableColour,
    });
  }, [liveStore, selected, dragFromPortId, livePortIds, dropPreview, shakingId, dimmedChassisId, cameraStop, showPortGlyphs, splitBundles, keyCableIds, cableStyle, cableColour]);

  const allNodes = useMemo(() => [...nodes, ...reachNodes, ...free.nodes, ...looseNodes], [nodes, reachNodes, free.nodes, looseNodes]);
  const marks = useMemo(
    () =>
      peerMarks(allNodes, peers ?? [], (id) => {
        const owner = ownerNodeIdForPort(view, id);
        return [chassisNodeId(id), rackNodeId(id), shelfNodeId(id), surfaceNodeId(id), ...(owner != null ? [owner] : [])];
      }),
    [allNodes, peers, view],
  );
  const allEdges = useMemo(() => [...steadyEdges, ...free.edges], [steadyEdges, free.edges]);
  // An open plan's marks and focus first; a Checks Show then fades on top and wins, and a trace on top of both.
  const plansShown = usePlansFade(allNodes, allEdges, resolvePlanPort);
  // An AI idea being shown: its proposed change, drawn as a plan is, until the person decides.
  const planned = useAiPreviewMarks(plansShown.nodes, plansShown.edges, resolvePlanPort);
  useAiPartMarks(containerRef);
  // An open suggestions card's ticked cables, dashed, under the same fades as everything else.
  const suggestedEdges = useSuggestGhosts(planned.nodes, planned.edges, resolvePlanPort);
  const troubled = useTroubleFade(planned.nodes, suggestedEdges);
  // The Power lens with a device selected: its power chain stays lit (MOD-7).
  const powered = usePowerFade(troubled.nodes, troubled.edges);
  const faded = useChecksFade(powered.nodes, powered.edges);
  const traced = useTraceFade(faded.nodes, faded.edges);
  // The monitor's up or down, a dot on each box it knows; nothing when the design reads no source.
  const dots = useContext(StatusDotsContext);
  const dotted = useMemo(() => applyStatus(traced.nodes, dots), [traced.nodes, dots]);
  const shown = useMemo(() => (dotted === traced.nodes ? traced : { nodes: dotted, edges: traced.edges }), [dotted, traced]);
  // Last, so it sees each node as React Flow will: one that has only moved keeps its measured size, and its
  // cables stay on the page while it moves (`movedNodes.ts`).
  const shownNodes = useMovedNodes(shown.nodes);
  const drawOnScreen = useDrawOnScreen(large);
  // Every drawn cable's id, for the copy above the devices (`CableTopLayer`); the ones a Show, a plan or a
  // trace has faded, which get no copy; and the ones "It's down" is checking, which a selected cable does not
  // dim. The same array and sets while what is in them is the same.
  const topCableKey = steadyEdges.flatMap((e) => (e.type === 'cable' ? [e.id] : [])).join('|');
  const topCableIds = useMemo(() => (topCableKey === '' ? [] : topCableKey.split('|')), [topCableKey]);
  const cablesMarked = (mark: 'checksFaded' | 'troubleLit') => shown.edges.flatMap((e) => (e.type === 'cable' && (e.data as { checksFaded?: boolean; troubleLit?: boolean } | undefined)?.[mark] === true ? [e.id] : [])).join('|');
  const fadedCableKey = cablesMarked('checksFaded');
  const fadedCableIds = useMemo(() => new Set(fadedCableKey === '' ? [] : fadedCableKey.split('|')), [fadedCableKey]);
  const keptCableKey = cablesMarked('troubleLit');
  const keptCableIds = useMemo(() => new Set(keptCableKey === '' ? [] : keptCableKey.split('|')), [keptCableKey]);
  // A name on the canvas edits in place only for someone who may edit.
  // Both go through contexts every node reads, so each keeps one identity while editing stays allowed: a new value
  // makes React visit every node, and the parent hands down new callbacks on each zoom it is told of (#72).
  const contextHandlers = useSteadyHandlers({
    rename: (target: Parameters<NameEditApi['rename']>[0], value: string) => void onRename?.(target, value),
    edit: (change: EditorChange) => void onEdit?.(change),
  });
  const mayRename = canDraw && onRename != null;
  const nameEdit = useMemo<NameEditApi | null>(() => (mayRename ? { rename: contextHandlers.rename } : null), [mayRename, contextHandlers]);
  // A tie on a run slides along it, or comes off when dragged clear (`CableRunMarks.tsx`).
  const mayEditRuns = canDraw && onEdit != null;
  const cableRunActions = useMemo<CableRunActions | null>(
    () =>
      mayEditRuns
        ? { moveTie: (id, at) => contextHandlers.edit({ kind: 'cable-tie-move', id, at }), removeTie: (id) => contextHandlers.edit({ kind: 'cable-tie-remove', id }) }
        : null,
    [mayEditRuns, contextHandlers],
  );

  // One identity each for the life of the drawing: React Flow hands these to every node (`useSteady.ts`).
  const flow = useSteadyHandlers({
    onMoveStart: handleMoveStart,
    onMove: handleMove,
    onMoveEnd: handleMoveEnd,
    onNodeClick: handleNodeClick,
    onNodeDoubleClick: handleNodeDoubleClick,
    onNodeDragStart: handleNodeDragStart,
    onNodeContextMenu: handleNodeContextMenu,
    onEdgeContextMenu: handleEdgeContextMenu,
    onPaneContextMenu: handlePaneContextMenu,
    onNodeDrag: handleNodeDrag,
    onNodeDragStop: handleNodeDragStop,
    isValidConnection,
    onConnectStart: handleConnectStart,
    onConnectEnd: handleConnectEnd,
    onPaneClick: () => {
      if (!free.onPaneClick()) onSelect(null);
    },
  });

  return (
    <LiveStoreProvider value={liveStore}>
      <CableRunActionsContext.Provider value={cableRunActions}>
      <NameEditContext.Provider value={nameEdit}>
    <LiveLitPath view={view} portalGroups={portalGroups} selected={selected} liveStore={liveStore} drawnCableIds={drawnCableIds} />
    <div
      className="drawing"
      ref={containerRef}
      data-camera-stop={cameraStop}
      data-zoom-band={zoomBand}
      data-canvas-tool={tool}
      data-node-drag={nodeDragging ? '' : undefined}
      onDrop={handleDrop}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDoubleClick={handleCableDoubleClick}
      onPointerDownCapture={(event) => {
        pressAtRef.current = { x: event.clientX, y: event.clientY };
      }}
      onKeyDown={handleCanvasKey}
      {...free.containerProps}
    >
      <CableCrossingKeys />
      <CableFocus container={containerRef} />
      <CablesYield container={containerRef} />
      <ReactFlow
        nodes={shownNodes}
        edges={shown.edges}
        nodeTypes={ALL_NODE_TYPES}
        edgeTypes={ALL_EDGE_TYPES}
        // A selected wall must not rise over the boxes in front of it.
        elevateNodesOnSelect={false}
        defaultViewport={defaultViewport}
        onMoveStart={flow.onMoveStart}
        onMove={flow.onMove}
        onMoveEnd={flow.onMoveEnd}
        onNodeClick={flow.onNodeClick}
        onNodeDoubleClick={flow.onNodeDoubleClick}
        onPaneClick={flow.onPaneClick}
        onNodeDragStart={flow.onNodeDragStart}
        onNodeContextMenu={flow.onNodeContextMenu}
        onEdgeContextMenu={flow.onEdgeContextMenu}
        onPaneContextMenu={flow.onPaneContextMenu}
        proOptions={PRO_OPTIONS}
        onNodeDrag={flow.onNodeDrag}
        onNodeDragStop={flow.onNodeDragStop}
        onlyRenderVisibleElements={drawOnScreen}
        minZoom={zoomFloor}
        maxZoom={MAX_ZOOM}
        // Left-drag on empty canvas pans (Shift+drag is the marquee); the middle button, Space+drag, the wheel or a trackpad pan too (pinch zooms).
        panOnDrag={tool === 'pan' ? PAN_BUTTONS : MIDDLE_ONLY}
        panActivationKeyCode="Space"
        noDragClassName={spaceHeld ? 'react-flow__node' : 'nodrag'}
        panOnScroll={wheel === 'scroll'}
        zoomOnScroll={wheel === 'zoom'}
        zoomOnPinch
        // UI-SPEC "Cables": a drag may be picked up from either end of a
        // future cable, and dropped on any other live port — loose mode is
        // what lets every port `Handle` (all declared `type="source"`,
        // `ChassisNode.tsx`) both start and receive a connection.
        connectionMode={ConnectionMode.Loose}
        connectionLineComponent={ConnectionLine}
        // "a click without movement selects,
        // a drag connects." React Flow's own threshold (`connectThreshold.ts`'s
        // own file header): `onConnectStart` never fires until the pointer
        // has moved this many flow px past the port glyph's own `onClick`
        // handler already firing for a plain click.
        connectionDragThreshold={PORT_CLICK_DRAG_THRESHOLD_PX}
        isValidConnection={flow.isValidConnection}
        onConnectStart={flow.onConnectStart}
        onConnectEnd={flow.onConnectEnd}
        // ADR-0052 §5: the pane-level defaults a reader's document is drawn
        // under — every node above still names its own `draggable: canDraw`
        // too (React Flow's own per-node field wins over this default when
        // a node sets it explicitly), so dragging is refused both ways.
        nodesDraggable={canDraw}
        nodesConnectable={canDraw}
        elementsSelectable
        deleteKeyCode={null}
        ariaLabelConfig={KEYS_SAID}
      >
        <Background gap={U_PX} size={1} />
        <CanvasMiniMap enabled={minimap === true} />
        {free.portal}
        {marks.length > 0 && (
          <ViewportPortal>
            {marks.map((m) => (
              <div
                key={m.account}
                className="drawing-peer"
                style={{ transform: `translate(${m.x}px, ${m.y}px)`, width: PEER_DOT_PX, height: PEER_DOT_PX }}
                role="img"
                aria-label={`${m.name} has this selected`}
                title={m.name}
              >
                {m.initials}
              </div>
            ))}
          </ViewportPortal>
        )}
        <CableTopLayer cableIds={topCableIds} faded={fadedCableIds} kept={keptCableIds} />
      </ReactFlow>
      {free.overlay}
      <InSideSlot id="canvas-tools">
        <CanvasTools tool={tool} onTool={setTool} wheel={wheel} onWheel={setWheel} />
      </InSideSlot>
      <ChecksCanvasBridge />
      <TraceCanvasBridge room={pathRoom} />
      <TraceBadges />
      <PlansCanvasBridge />
      <AiPreviewCanvasBridge />
      <CollabLayer />
      <TroubleCanvasBridge />
      {panNote.shown ? <PanRackNote onDismiss={panNote.dismiss} /> : null}
      {emptyHint ? (
        <EmptyHint hint={emptyHint} onAddEquipment={onAddEquipment} />
      ) : null}
      {ask?.kind === 'rack' ? (
        <RackSizeAsk
          x={ask.x}
          y={ask.y}
          onPick={(u) => {
            setAsk(null);
            onAddRack?.(u);
          }}
          onClose={() => setAsk(null)}
        />
      ) : ask?.kind === 'run' ? (
        <CableRunAsk key={`${ask.x},${ask.y}`} x={ask.x} y={ask.y} hostId={ask.hostId} actions={menuActions} onClose={() => setAsk(null)} />
      ) : null}
      {menu ? (
        <ContextMenu
          key={`${menu.x},${menu.y}`}
          x={menu.x}
          y={menu.y}
          items={menuItemsFor(menu.target, menuActions)}
          onClose={closeMenu}
        />
      ) : null}
      {pendingConnect && (
        <ColourPicker
          kind={pendingConnect.kind}
          initial={lastSheathByKind[pendingConnect.kind] ?? sheathsFor(pendingConnect.kind)[0]}
          screenX={pendingConnect.screenX}
          screenY={pendingConnect.screenY}
          onConfirm={handlePickerConfirm}
          onCancel={handlePickerCancel}
        />
      )}
      {/* UI-SPEC "Config": "A drawer under the faceplate, not a separate
          page." Motion #9: "A surface slides in from the right and out
          again; the drawing beneath does not move" — an overlay sibling of
          the canvas, like `ColourPicker` above, never a layout change to
          the canvas itself; `drawing.css`'s own transition is the slide. */}
      {configDrawerContent != null && (
        <div className="drawing-config-drawer" role="complementary" aria-label="Config">
          {configDrawerContent}
        </div>
      )}
      {/* UI-SPEC "Inside a box" / Motion #10: "A box on a shelf opens at
          the faceplate stop by the same camera as everything else" — the
          inside stop is the same continuous camera one step further in,
          drawn as its own overlay rather than unmounting the rack canvas
          beneath it. */}
      {insideStopContent != null && (
        <div className="drawing-inside-stop" role="region" aria-label="Inside">
          {/* The way back out to the faceplate; Esc does the same. */}
          <InSideSlot id="jump-trail">
            <BackButton className="inside-back" title="Back out to the faceplate (Esc)" onClick={() => setOpened(null)} />
          </InSideSlot>
          {insideStopContent}
        </div>
      )}
    </div>
      </NameEditContext.Provider>
      </CableRunActionsContext.Provider>
    </LiveStoreProvider>
  );
}

/** The rack drawing: one React Flow node per rack and one per chassis, per
 * the brief. Wrapped in its own `ReactFlowProvider` so `useReactFlow` (needed
 * for the palette drop's `screenToFlowPosition`) is available without the
 * caller having to know that. */
export function Drawing(props: DrawingProps) {
  return (
    <ReactFlowProvider>
      <DrawingInner {...props} />
    </ReactFlowProvider>
  );
}

/** A cable's real ties in the order it meets them, nearest its first port first. */
function orderedWaypoints(list: readonly Waypoint[] | undefined, from: PortPoint | null): Waypoint[] | undefined {
  if (list == null || list.length === 0) return undefined;
  if (from == null) return [...list];
  const d = (w: Waypoint) => Math.hypot(w.x - from.x, w.y - from.y);
  return [...list].sort((a, b) => d(a) - d(b));
}
