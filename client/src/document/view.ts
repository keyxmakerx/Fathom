// The contract the drawing renders: a `Document` (plus the catalogue, for
// the facts the graph itself does not carry — a chassis's height in units
// and its faceplate layout) reduced to one premises's racks, each rack's
// mounted chassis and shelves, each shelf's occupants, each surface's
// fixtures, and every port's cabling.
//
// ADR-0051 §1 (schema 0.8) widens this from "racks of chassis" to "places":
// a shelf takes U and seats occupants by slot (`SitsOn`); a surface (wall,
// floor, desk, ceiling) holds fixtures at a measured or unmeasured position
// (`FixedTo`); a board is itself a fixture that carries its own nested
// fixtures. `Placement` below is the one union every placeable item (a
// Chassis or a PassiveNode) reduces to, read off whichever of `MountedIn` /
// `SitsOn` / `FixedTo` is live for it — `commands.ts`'s `movePlacement` is
// this module's write-side mirror: exactly one of the three survives.

import { drawnModelOf, marksOf, type FaceMarkView } from './faceMarks';
import { portSpeed } from './portSpeed';
import { cableRunsOf, type CableRunView } from './cableRuns';
import { cardOfPort, cardsOf, opticOf, type CardView, type Optic } from './cards';
import { connectorTokenOf, isPortFace, type PortFace } from './compat';
import { BOX_W, labelView, lineEnds, lineLabelOf, liveLabelNodes, liveLineNodes, pinOf } from './freeform';
import type {
  CataloguePort,
  CatalogueFaceplate,
  CatalogueModel,
  CatalogueSize,
  CataloguePsuSlot,
  CatalogueSlotPosition,
} from '../api/catalogue';
// the cable panel's own "length in metres and
// ownership as editable values": `OWNERSHIP_VALUES` names the enum
// `cableView` below checks a stray `Cable.ownership` value against
// (`ownership` reads `null` for anything not in this list, the same guard
// `sheath` already gets), the same read `SHEATH_VALUES` already gives.
import { OWNERSHIP_VALUES, SHEATH_VALUES, type Sheath } from './cables';
import type { CableKind } from './compat';
import {
  edgesIn,
  edgesOut,
  findNode,
  isNodeOfKind,
  parseNodeId,
  readsHold,
  trackReads,
  readChassisFields,
  readDeviceFields,
  readFixedToFields,
  readMountedInFields,
  readPassiveNodeFields,
  readPhysicalPortFields,
  readPowerSupplyFields,
  readRackFields,
  readSitsOnFields,
  readSurfaceFields,
  type Document,
  type GraphEdge,
  type GraphNode,
  type ReadSet,
} from './model';

export type { CableKind, Sheath };

/** Where one placeable item (a Chassis or a PassiveNode) actually is,
 * reduced from whichever of `MountedIn` / `SitsOn` / `FixedTo` is live for it
 * (ADR-0051 §1). `'board'` is its own kind rather than folded into
 * `'surface'`: a board is itself a `FixtureView` (nested under its own
 * surface), so a thing `FixedTo` a board measures from the BOARD's edges,
 * not the wall's (`FixedTo`'s own schema doc) — the drawing needs to tell
 * the two apart to know which coordinate space `xMm`/`yMm` are in.
 * `commands.ts`'s `movePlacement` takes this same type on the write side. */
export type Placement =
  /** `spotUnknown`: in the rack with no `position_u` (#295), drawn in its "spot unknown" strip;
   * `positionU` is then 0. Only the read side sets it; `mountSpotUnknown` is its write side. */
  | { kind: 'rack'; rackId: string; positionU: number; face: 'front' | 'rear'; spotUnknown?: true }
  | { kind: 'shelf'; shelfId: string; slot: number }
  | { kind: 'surface'; surfaceId: string; xMm: number | null; yMm: number | null }
  | { kind: 'board'; boardId: string; xMm: number | null; yMm: number | null }
  | { kind: 'none' };

/** The far end of the cable filling a port, or `null` when the port is
 * free. `farPortId`/`farChassisId` are `null` when the far end is an
 * `ExternalPeer` (`connectToOutside`, `cables.ts`) rather than a
 * `PhysicalPort` — the modelling horizon (11 §6.3), same reading `outside`
 * gives `CableView.ends` below. `outsideCloset` is true whenever the far end
 * is not drawn in this `ClosetView`: not placed (ADR-0051 §1: `MountedIn` a
 * rack, `SitsOn` a shelf itself `MountedIn` a rack, or `FixedTo` a surface or
 * a board on one) in a rack or on a surface this view carries. That is an
 * ExternalPeer, a device at a different Premises, or one placed nowhere.
 * Before sign-off r160 a device on a wall, desk or ceiling of this same room
 * counted as outside, and a port's card said "Leaves this room" for it. */
export interface CableEndView {
  cableId: string;
  farPortId: string | null;
  farChassisId: string | null;
  outsideCloset: boolean;
}

/** ADR-0050 §1: the FACEPLATE this port sits on — a device's own front or
 * rear panel — never to be confused with `ChassisView.face`, the face of the
 * RACK this chassis is mounted on. A rear-mounted chassis's front faceplate
 * still says `face: 'front'` here; it is the rack elevation, not this port
 * grouping, that decides which faceplate a viewer is looking at at any given
 * moment (ADR-0050 §1: "the rear faceplate of a front-mounted chassis, the
 * front faceplate of a rear-mounted one").
 *
 * ADR-0051 §1: `face` now reads `PhysicalPort.face` FIRST when the document
 * itself asserts one (`commands.ts`'s `placeChassis` and `addSketchPort`
 * both write it), falls back to the catalogue faceplate's own face when a
 * match is found (the rule used alone before),
 * and defaults to `'front'` when neither is available — never the chassis's
 * own mounting face, which is a fact about the RACK, not the port. */
export interface PortView {
  id: string;
  label: string;
  connector: string;
  row: number;
  column: number;
  /** The catalogue's own row token and group gap, for drawing the port where
   * the unit has it; absent on a hand-typed port. */
  rowKind?: 'top' | 'bottom' | 'single';
  gapBefore?: boolean;
  uplink: boolean;
  /** The catalogue's own `role` (`api/catalogue.ts`'s `CataloguePort.role`),
   * carried through when a faceplate match supplies one; `null` for a PSU
   * inlet, a port on no catalogue faceplate, or a chassis with no catalogue
   * entry at all. `uplink` above is derived from this when it is present
   * (`role === 'uplink'`), the catalogue's own `uplink` bit otherwise. */
  role: 'access' | 'uplink' | 'management' | 'console' | null;
  /** Schema 0.22 adds left, right and top (`PortFace`): a side or top port draws in neither
   * rack elevation, only where the whole box shows (a free box, jot mode). */
  face: PortFace;
  /** ADR-0051 §1 — the id of the live `PassThrough` edge this port carries
   * ("these two holes are the same hole", `schema/schema.yaml`'s own doc),
   * `null` when this port passes nothing through. Degree above one (a
   * fan-out) is a real shape the schema allows; this is simply the first
   * live one found — the drawing's own rendering rule, not this view's. */
  passThroughId: string | null;
  cable: CableEndView | null;
  /** `PhysicalPort.service` (`schema/schema.yaml`; `document/compat.ts`'s
   * `PORT_SERVICE_VALUES`) — what the cage is for: `ethernet`, `pon`, `rf`,
   * `serial`, `console`, `management`, `power`, `other`. `null` when unset.
   * the selected port's own panel: "connector,
   * service, face." Typed optional, the same reason `CableView.lengthM`/
   * `.ownership` are (this file's own doc on that pattern, just above): a
   * `PortView` literal written before this session (several test fixtures'
   * own, off limits this session) still type-checks without naming it, and
   * every reader added this session treats a missing one exactly as an
   * explicit `null` (`port.service ?? null`). */
  service?: string | null;
  /** Schema 0.20 — where a hand-typed port was dragged on its plate, in
   * thousandths of the plate's width and height to its centre. Absent or
   * `null`: the computed layout places it. Never set on a catalogue port. */
  plate?: { x: number; y: number } | null;
  /** Schema 0.21 — the hardware address seen on this port, `aa:bb:cc:dd:ee:ff`. */
  mac?: string;
  /** Schema 0.33 — a console port's speed in bits per second (ADR-0080 decision 10). */
  consoleBaud?: number;
  /** Schema 0.43 (ADR-0095 decision 8): a connection point's kind, circuit and carrier. */
  connectionPoint?: string;
  circuit?: string;
  carrier?: string;
  /** Its interface's configured speed (`Interface.speed`), in bits per second (sign-off r109). */
  speedBps?: number;
  /** Schema 0.28 — the card this port is on (`OnCard`), absent for a port fixed to the chassis. */
  cardId?: string;
  /** Schema 0.28 — the optic in the cage: absent when nobody looked, `null` for an empty cage. */
  optic?: Optic | null;
}

/** One PSU slot (ADR-0050 §3/§4), joining the catalogue's own `psuSlots`
 * entry with whatever this document has fitted there. `position`/`hotSwap`
 * are the catalogue's, never guessed: a chassis with no matching catalogue
 * model draws no `InletView`s at all rather than invent them
 * (`psuInletsOf` below). */
export interface InletView extends PortView {
  slot: string;
  hotSwap: boolean;
  /** A fixed slot (`hotSwap: false`) is always `fitted: true` — "no part,
   * nothing to fit or remove" (ADR-0050 §4). A hot-swap slot is `fitted:
   * false` when no LIVE `PowerSupply` occupies it — `supplyId`/`cable` are
   * then both `null` and `id` is a synthetic `slot:<chassisId>:<slotName>`,
   * never a real node's id, so the drawing has something to address the
   * empty bay by without inventing a `PhysicalPort` nobody asserted. */
  fitted: boolean;
  supplyId: string | null;
  /** `PowerSupply.serial`/`.model` — present only when `supplyId` is (a
   * fixed slot's inlet has no `PowerSupply` node to read them off). Not in
   * the brief's own `InletView` sketch, added because the editor
   * (`Editor.tsx`, "serial editable") has
   * nothing else to read a supply's serial from. */
  serial: string | null;
  model: string | null;
  /** `PowerSupply.missing_since` and `.warranty_end` (ADR-0110), only when recorded. */
  missingSince?: string;
  warrantyEnd?: string;
  position: CatalogueSlotPosition;
}

export interface ChassisView {
  id: string;
  deviceId: string;
  hostname: string;
  /** #444: the name is this unit's own (`Chassis.hostname`, an HA pair's unit), so a rename
   * renames the unit and not its pair's device. */
  unitName?: true;
  model: string;
  vendor: string;
  positionU: number;
  heightU: number;
  face: 'front' | 'rear';
  ports: PortView[];
  /** `Device.role`, `Device.management_address` and `Chassis.serial` —
   * `null` when the schema field is absent (UI-SPEC "Absent is drawn as
   * absent"; never an empty string standing in for unset). Read straight off
   * `node.fields` rather than through `readDeviceFields`/`readChassisFields`
   * (`document/model.ts`), which does not extend. */
  role: string | null;
  managementAddress: string | null;
  serial: string | null;
  /** `Chassis.condition`, `.warranty_end` and `.missing_since` (ADR-0110), only when recorded. */
  condition?: string;
  warrantyEnd?: string;
  missingSince?: string;
  /** The chassis's PSU slots (ADR-0050 §3/§4), one per catalogue
   * `psuSlots` entry — kept out of `ports` above, which draws only what the
   * catalogue's own faceplate names. Empty when the chassis has no matching
   * catalogue model, or the model declares none. */
  psuInlets: InletView[];
  /** UI-SPEC "Power" / ADR-0050 §4: true when this chassis has two or more
   * FITTED inlets and exactly one of them is cabled. A chassis with a single
   * inlet, fed, is not single-fed — it has no second inlet to be short of —
   * it is simply fed; neither is a chassis with two inlets both fed, or
   * neither. */
  singleFed: boolean;
  /** ADR-0050 §4: true when this chassis has two or more PSU slots and at
   * least one of them is empty (no live supply fitted). */
  oneFitted: boolean;
  /** ADR-0051 §1 — where this chassis actually is: mounted in a rack, sat on
   * a shelf, fixed to a surface or a board, or `{ kind: 'none' }` when
   * nothing has placed it yet. A chassis reached through `RackView.chassis`
   * always has `kind: 'rack'`; one reached through `ShelfView.occupants` or
   * `SurfaceView.fixtures`/`FixtureView.fixtures` carries the matching
   * `'shelf'` / `'surface'` / `'board'` kind — this field is what lets the
   * editor draw the SAME chassis inspector regardless of which of the three
   * it opened it from. */
  placement: Placement;
  /** ADR-0051 §1 — true when this chassis has no catalogue model
   * (`Chassis.model` absent) and at least one port: its ports were typed by
   * hand (`commands.ts`'s `addSketchPort`), not read off a faceplate. */
  sketch: boolean;
  /** Schema 0.28 — the cards in this chassis's slots, each with its own sub-slots. Optional so
   * a `ChassisView` literal written before it still type-checks; absent reads as none. */
  cards?: CardView[];
  /** r35 — the slot names the catalogue gives this model (`card_slots`), in its order. Absent
   * for a model with none, or with no catalogue entry: then any slot name is typed by hand. */
  cardSlots?: string[];
  /** Schema 0.43 (ADR-0101) — what is drawn on the box's faces besides its ports. Optional so a
   * `ChassisView` literal written before it still type-checks; absent reads as none. */
  marks?: FaceMarkView[];
  /** Schema 0.43 — the organisation's drawn model the box was placed from, and which version. */
  drawnModel?: { id: string; version: number } | null;
}

export interface RackView {
  id: string;
  label: string;
  heightU: number;
  unitNumbering: string;
  chassis: ChassisView[];
  /** ADR-0051 §1 — every shelf `MountedIn` this rack, each with its own
   * occupants. A shelf is NOT also counted in `chassis` above (`rackView`
   * below splits `MountedIn`'s occupants by the mounted node's own kind). */
  shelves: ShelfView[];
  freeRuns: Array<{ fromU: number; toU: number }>;
  /** #295: chassis in this rack at a unit nobody knows yet (`MountedIn` with no `position_u`), drawn in
   * the strip under the frame and kept out of `chassis`, so no overlap, free run or count sees them.
   * Absent reads as none. */
  spotUnknown?: ChassisView[];
  /** ADR-0050 §2 — `Rack.row`/`Rack.bay`, `null` when unset (a rack recorded
   * before its closet stop existed, or one whose row/bay nobody has typed
   * yet). */
  row: string | null;
  bay: number | null;
  /** Schema 0.23: the trays and lacing bars on this rack, each with its ties. Absent in views
   * built by hand before runs existed; read as none. */
  cableRuns?: CableRunView[];
  /** Where a person dragged this rack on the canvas (its `LayoutPin`), seen from the front.
   * Absent when nobody has, and the rack sits in its row's bay slot. */
  pin?: { x: number; y: number };
}

/** ADR-0051 §1 — one item `SitsOn` a shelf: a mini PC, a desktop switch, an
 * ONT, any `Chassis` or `PassiveNode`. */
export interface OccupantView {
  id: string;
  kind: 'chassis' | 'passive';
  label: string;
  model: string | null;
  slot: number;
  /** `SitsOn.x_mm` (schema 0.40): millimetres from the shelf's inside left edge, or `null` when
   * nobody has placed it by hand yet (the shelf view then lays it out by slot). */
  xMm?: number | null;
  /** `SitsOn.y_mm` (schema 0.40): millimetres back from the shelf's front lip, or `null` when it is
   * pushed to the front, which is where nobody has moved it from. */
  yMm?: number | null;
  /** The catalogue's outside size for its model, when the catalogue records one (sign-off
   * shelf-view); otherwise the shelf view estimates one from the ports. */
  sizeMm?: CatalogueSize;
  ports: PortView[];
  /** `PassiveNode.missing_since` (ADR-0110), only when a passive occupant is marked; a device's is on `chassis`. */
  missingSince?: string;
  /** True when this occupant has no catalogue model and at least one port
   * (the same rule `ChassisView.sketch` uses, generalised to a passive
   * occupant too — a splitter or panel someone has drawn by hand). */
  sketch: boolean;
  /** A device's whole record, the one a racked device's panel reads, so the panel and its menu are the
   * same wherever the box sits. Absent on a passive occupant. */
  chassis?: ChassisView;
}

/** ADR-0051 §1 — a passive that takes U in place of a device's own; what
 * sits on it takes a slot rather than a unit (`SitsOn.slot`'s own schema
 * doc). */
export interface ShelfView {
  id: string;
  label: string;
  positionU: number;
  heightU: number;
  /** `PassiveNode.slots`, or `null` when nobody set it. */
  slots?: number | null;
  /** `PassiveNode.missing_since` (ADR-0110), only when the shelf is marked. */
  missingSince?: string;
  /** Sorted by `slot` ascending — left to right, the same order the shelf's
   * own render reads them (`design/places/renders/Shelf.png`). */
  occupants: OccupantView[];
}

/** ADR-0051 §1 — one item `FixedTo` a surface or a board: a floor-standing
 * UPS, an ONT screwed to a wall, an outlet block, a backboard itself (which
 * then carries its own nested `fixtures`). */
export interface FixtureView {
  id: string;
  kind: 'chassis' | 'passive';
  label: string;
  model: string | null;
  /** `PassiveNode.form` (e.g. `'outlet'`, `'board'`) for a passive fixture;
   * `null` for a chassis fixture — `Chassis` carries no `form` field. */
  form: string | null;
  /** `PassiveNode.missing_since` (ADR-0110), only when a passive fixture is marked; a device's is on `chassis`. */
  missingSince?: string;
  /** `FixedTo.x_mm`/`.y_mm` — `null` when the position has not been
   * measured yet (`schema/schema.yaml`'s own doc on why both are `0..1`), a
   * true fact rather than a missing one. */
  xMm: number | null;
  yMm: number | null;
  ports: PortView[];
  /** A fixture's own power inlets and cables, drawn exactly like a rack
   * chassis's own (ADR-0050 §3/§4) — a floor-standing UPS needs this as much
   * as a rack-mounted one does. Empty for a passive fixture (a splitter, an
   * outlet block) — PSU slots are a chassis concept. */
  psuInlets: InletView[];
  /** A board's own occupants (`FixedTo` the board rather than the wall) —
   * empty for anything that is not itself a board. */
  fixtures: FixtureView[];
  /** As `OccupantView.chassis`: a device's whole record. Absent on a passive fixture. */
  chassis?: ChassisView;
}

/** ADR-0051 §1 — a wall, floor, desk or ceiling a device or passive can be
 * `FixedTo`, drawn like a rack's elevation: flat, no rear, no flip. */
export interface SurfaceView {
  id: string;
  label: string;
  form: 'wall' | 'floor' | 'desk' | 'ceiling';
  widthMm: number | null;
  heightMm: number | null;
  fixtures: FixtureView[];
  /** Schema 0.23: the trays and lacing bars on this wall, each with its ties. */
  cableRuns?: CableRunView[];
}

/** One row of the closet, as seen from the front (ADR-0050 §2): racks by
 * bay ascending. A rack with no `row` is its own `RowView`, `label: null`,
 * placed after every named row — never grouped with other unrowed racks,
 * which would assert a shared row nobody stated. The rear elevation's own
 * reversed bay order is a drawing-layer concern (ADR-0050 §2: "The flip is
 * one camera, never a page change"), not this view's — `rows` here is
 * always the one front-ascending order. */
export interface RowView {
  label: string | null;
  racks: RackView[];
}

/** One end of a `Cable` (`view.ts`'s own reduction of `Terminates`): a port
 * this document can place somewhere (ADR-0051 §1: `MountedIn` a rack,
 * `SitsOn` a shelf, or `FixedTo` a surface/board), or the outside world.
 * `rackId` is the owning rack when there is one — the port's own rack, or,
 * for a shelf occupant, the shelf's rack — and `null` for a surface/board
 * fixture, which has none. */
export type CableEnd =
  | { portId: string; chassisId: string; rackId: string | null; named?: CableEndName }
  | { outside: true; label: string; far?: { design: string; element: string } };

/** What a far-end tag says of an end the drawing does not show (#462): a floor not drawn, a rear port seen from the
 * front. `on` is where it stands when that is not a rack ("BRS1 floor"); `rack` is its rack's label. */
export interface CableEndName {
  hostname: string;
  port: string;
  rack: string | null;
  on: string | null;
}

export interface CableView {
  id: string;
  kind: CableKind;
  media: string;
  sheath: Sheath | null;
  label: string | null;
  /** `Cable.length_m` (`u32`, `schema/schema.yaml`), `null` when unset
   * (UI-SPEC "Absent is drawn as absent"). Named `lengthM` for the same
   * camelCase reading `Surface.width_mm` → `widthMm` already gives this
   * file's own fields. Typed optional (not the bare `number | null` every
   * other field on this interface carries) for the same reason
   * `contract.ts`'s own file header gives `PortView.cable`/`.cables`: a
   * `CableView` literal written before this session (`paths.test.ts`,
   * `portals.test.ts`) still type-checks without naming it, and every
   * reader added this session treats a missing one exactly as an explicit
   * `null` (`cable.lengthM ?? null`) — the two spellings carry the same
   * meaning throughout. `cableView` below always sets it. */
  lengthM?: number | null;
  /** `Cable.ownership` (`cables.ts`'s `OWNERSHIP_VALUES`), the raw string —
   * `null` when unset or, like `sheath`, when a document somehow holds a
   * value outside that enum. Plain `string`, not the narrower write-side
   * type, the same reading `media` above already gives. Optional for the
   * same reason `lengthM` above is. */
  ownership?: string | null;
  /** Missing links (schema 0.24): this cable has exactly one live `Terminates`, and it lands
   * on a port, not on an outside peer. Read off the drawing, never stored. Optional like
   * `lengthM`, so older literals still type-check; a missing one reads as `false`. */
  looseEnd?: boolean;
  /** `Cable.needs_finishing`: a person marked this cable's open end as planned or unfinished
   * work. Meaningful only while `looseEnd` holds. A missing one reads as `false`. */
  needsFinishing?: boolean;
  ends: CableEnd[];
}

export interface ClosetView {
  premisesId: string;
  racks: RackView[];
  cables: CableView[];
  /** `racks` grouped into rows (ADR-0050 §2) — see `RowView`'s own doc. */
  rows: RowView[];
  /** ADR-0051 §1 — every surface `HasSurface` this closet's premises. */
  surfaces: SurfaceView[];
  /** A `Chassis` with no live `MountedIn`/`SitsOn`/`FixedTo` at all — the
   * same nodes Inventory's "Unplaced" group lists (`rows.ts`'s own
   * `unplacedDeviceRows`), given here too so the editor can open one
   * (`placement.kind === 'none'`). */
  unplaced: ChassisView[];
  /** ADR-0060 step 7: unplaced chassis that carry a canvas position — the free boxes. */
  free: FreeBoxView[];
  /** Lines between two free boxes. */
  lines: FreeLineView[];
  /** Text labels and areas. */
  labels: LabelView[];
  /** #444: the HA pairs with two or more units on the canvas. */
  pairs?: PairView[];
}

/** #444 option A: an HA pair whose units are free boxes. The canvas draws one band round its units
 * when they sit together; its floating addresses sit on the band, not on a unit, because they
 * belong to whichever unit is active. */
export interface PairView {
  deviceId: string;
  /** The pair's name: its sync-failover group, without the partition (the trace's own rule). */
  name: string;
  /** The units' chassis ids, each a free box. */
  unitIds: string[];
  /** The traffic groups' names, in name order. */
  groups: string[];
  /** The floating addresses, without their prefix length, in order. */
  floats: string[];
}

export interface FreeBoxView {
  /** The chassis id, which is also its selection id. */
  id: string;
  hostname: string;
  role: string | null;
  /** The catalogue model, `''` for a box typed by hand. */
  model: string;
  x: number;
  y: number;
  portCount: number;
  /** #444 (sign-off f5-ha-join-look, answer A): a unit of an HA pair that is not placed yet, drawn
   * beside its pair's unit on the canvas until it is moved, or put in a rack. It has no pin. */
  pairOf?: { id: string; name: string };
}

/** The space between a pair's unit on the canvas and its unit not placed yet. */
const PAIR_GAP = 96;

export interface FreeLineView {
  id: string;
  aId: string;
  bId: string;
  label: string | null;
}

export interface LabelView {
  id: string;
  text: string;
  form: 'text' | 'area' | 'note';
  /** A note's author and time, from the provenance of the batch that added it; absent when unknown. */
  author?: { actor: string; at: number };
  x: number;
  y: number;
  /** An area's size; a text label's are the defaults and unused. */
  w: number;
  h: number;
}

function rowNumber(row: 'top' | 'bottom' | 'single'): number {
  // A drawing-layer grid position, not the catalogue's own token: two rows
  // (`top`/`bottom`) for a paired layout, one for `single`.
  return row === 'bottom' ? 1 : 0;
}

function isLiveNode(n: GraphNode): boolean {
  return n.absentSince === undefined;
}

function catalogueMatch(catalogue: readonly CatalogueModel[], model: string): CatalogueModel | undefined {
  return catalogue.find((m) => m.model === model);
}

/** A field's string value straight off a node's `fields` map, or `null` when
 * it is absent or the node itself was not found — `document/model.ts`'s own
 * `fieldValue`/`asString` are private to that file, so this is a local,
 * read-only equivalent rather than a change to that module. */
function fieldString(node: GraphNode | undefined, key: string): string | null {
  const entry = node?.fields[key];
  if (!entry || entry.presence !== 'set') return null;
  return typeof entry.value === 'string' ? entry.value : null;
}

/** `fieldString`'s own numeric twin, added this session for `CableView.lengthM`
 * — the same "local, read-only equivalent" reasoning as `fieldString`'s own
 * doc: `document/model.ts`'s `asNumber` is private to that file. */
function fieldNumber(node: GraphNode | undefined, key: string): number | null {
  const entry = node?.fields[key];
  if (!entry || entry.presence !== 'set') return null;
  return typeof entry.value === 'number' ? entry.value : null;
}

/** A `Terminates` edge counts as an end only while the port or peer it lands on is live. */
function terminatesLiveTarget(doc: Document, edge: GraphEdge): boolean {
  const target = findNode(doc, edge.to);
  return target !== undefined && isLiveNode(target);
}

/** Whichever live `Terminates` edge lands on `portId` (UI-SPEC "one cable
 * per port" — the command layer, `cables.ts`, refuses a second one; this is
 * a read, so it simply takes the first if that invariant were ever
 * violated by a document from elsewhere), reduced to the far end.
 * `closetRackIds` is the set of rack AND surface ids the `ClosetView` being
 * built itself carries — a far port whose owning place (`placeIdOfPlacement`
 * below: a shelf occupant's own shelf's rack, a board's own surface) is not
 * one of them is `outsideCloset`. */
function portCableView(doc: Document, portId: string, closetRackIds: ReadonlySet<string>): CableEndView | null {
  const near = edgesIn(doc, portId, 'Terminates')[0];
  if (!near) return null;
  const cableId = near.from;
  const far = edgesOut(doc, cableId, 'Terminates').find((e) => e.id !== near.id && terminatesLiveTarget(doc, e));
  if (!far) {
    // A one-ended cable (out: "0..2" — the far end may simply not exist yet).
    return { cableId, farPortId: null, farChassisId: null, outsideCloset: false };
  }
  if (isNodeOfKind(far.to, 'ExternalPeer')) {
    return { cableId, farPortId: null, farChassisId: null, outsideCloset: true };
  }
  const farPortId = far.to;
  const farHasPort = edgesIn(doc, farPortId, 'HasPort')[0];
  const farChassisId = farHasPort?.from ?? null;
  const farPlaceId = farChassisId ? placeIdOfPlacement(doc, placementOf(doc, farChassisId)) : null;
  const outsideCloset = !farPlaceId || !closetRackIds.has(farPlaceId);
  return { cableId, farPortId, farChassisId, outsideCloset };
}

/** ADR-0051 §1 — the id of the live `PassThrough` edge carrying this port
 * through, in either direction (`PassThrough` is symmetric — `schema/schema.yaml`'s
 * own doc), or `null` when this port passes nothing through. */
function passThroughIdOf(doc: Document, portId: string): string | null {
  const edges = [...edgesOut(doc, portId, 'PassThrough'), ...edgesIn(doc, portId, 'PassThrough')];
  if (edges.length > 1) edges.sort((a, b) => doc.edges.indexOf(a) - doc.edges.indexOf(b));
  return edges[0]?.id ?? null;
}

/** A `CataloguePort`'s own label: the silkscreen number, or the vendor's own
 * word for a named port (ADR-0050 §5; `commands.ts`'s `placeChassis` writes
 * the same choice to `PhysicalPort.label`) — a port carries exactly one of
 * `number`/`name` (`api/catalogue.ts`'s module doc). */
function catalogueLabelOf(port: CataloguePort): string {
  return port.name ?? String(port.number);
}

function faceplatePortMatch(faceplate: CatalogueFaceplate, label: string, connector: string): CataloguePort | undefined {
  return faceplate.ports.find((p) => catalogueLabelOf(p) === label && connectorTokenOf(p.kind) === connector);
}

/** A port's own faceplate role (`api/catalogue.ts`'s `CataloguePort.role`)
 * and the `uplink` bit it derives: `role === 'uplink'` when a role is
 * known, the catalogue's own `uplink` bit otherwise — ADR-0050 §5's
 * "the fuller picture uplink is one bit of". */
function roleAndUplinkOf(match: CataloguePort): { role: PortView['role']; uplink: boolean } {
  if (match.role) return { role: match.role, uplink: match.role === 'uplink' };
  return { role: null, uplink: match.uplink };
}

function explicitFaceOf(face: string | undefined): PortFace | undefined {
  return isPortFace(face) ? face : undefined;
}

/** Natural, numeric-aware compare for a typed-by-hand port's own label —
 * `"eth2"` before `"eth10"`, not lexicographic order. Splits into runs of
 * digits and non-digits, comparing digit runs numerically. */
export function naturalLabelCompare(a: string, b: string): number {
  const parts = /\d+|\D+/g;
  const aParts = a.match(parts) ?? [];
  const bParts = b.match(parts) ?? [];
  const len = Math.max(aParts.length, bParts.length);
  for (let i = 0; i < len; i += 1) {
    const ap = aParts[i] ?? '';
    const bp = bParts[i] ?? '';
    if (ap === bp) continue;
    const aIsNum = /^\d+$/.test(ap);
    const bIsNum = /^\d+$/.test(bp);
    if (aIsNum && bIsNum) {
      const diff = Number(ap) - Number(bp);
      if (diff !== 0) return diff;
      continue; // e.g. "007" vs "7" — same value, keep comparing the rest
    }
    return ap < bp ? -1 : ap > bp ? 1 : 0;
  }
  return 0;
}

/** A device's ports in the order its faceplate gives them. Hand-typed (no
 * catalogue model): natural label order. Catalogued: the catalogue's own
 * port order, faceplate by faceplate, matched the way `portView` matches
 * (first faceplate wins); a port on no faceplate (a card's) comes after, in
 * label order. Never the document's `HasPort` edge order: edges sort by id,
 * and ids are random, so a desk switch drew its ports 8, 5, 3, 7, 2, 6, 4, 1
 * (sign-off r160). */
function inFaceplateOrder(ports: PortView[], faceplates: readonly CatalogueFaceplate[] | undefined): PortView[] {
  if (faceplates === undefined) return [...ports].sort((a, b) => naturalLabelCompare(a.label, b.label));
  const rank = new Map<string, number>();
  let i = 0;
  for (const faceplate of faceplates) {
    for (const p of faceplate.ports) {
      const key = `${catalogueLabelOf(p)}|${connectorTokenOf(p.kind)}`;
      if (!rank.has(key)) rank.set(key, i);
      i += 1;
    }
  }
  const rankOf = (p: PortView): number => rank.get(`${p.label}|${p.connector}`) ?? Number.POSITIVE_INFINITY;
  return [...ports].sort((a, b) => {
    const ra = rankOf(a);
    const rb = rankOf(b);
    if (ra !== rb) return ra < rb ? -1 : 1;
    return naturalLabelCompare(a.label, b.label);
  });
}

/** One port, matched against EVERY faceplate the catalogue model declares
 * (ADR-0050 §1: the rear elevation needs a chassis's rear faceplate ports
 * exactly as the front elevation needs its front ones, regardless of which
 * way the chassis is mounted) — tried in the model's own faceplate order,
 * first match wins. `face` follows ADR-0051 §1's rule (`PortView.face`'s own
 * doc): `PhysicalPort.face` when the document asserts one, else the matched
 * faceplate's face, else `'front'`. A port whose (label, connector) matches
 * no faceplate at all is not drawn here — `undefined` — unless there is no
 * catalogue model to consult, in which case the port is shown undecorated
 * rather than silently dropped: a real node this document holds is never
 * hidden for want of a catalogue lookup. */
function portView(
  doc: Document,
  portId: string,
  faceplates: readonly CatalogueFaceplate[],
  catalogueModelKnown: boolean,
  closetRackIds: ReadonlySet<string>,
): PortView | undefined {
  const node = findNode(doc, portId);
  const fields = node ? readPhysicalPortFields(node) : {};
  const label = fields.label ?? '';
  const connector = fields.connector ?? '';
  const cable = portCableView(doc, portId, closetRackIds);
  const passThroughId = passThroughIdOf(doc, portId);
  const explicit = explicitFaceOf(fields.face);
  const cardId = cardOfPort(doc, portId);
  const optic = node ? opticOf(node) : undefined;
  const speed = node ? portSpeed(doc, portId) : null;
  const extra = {
    ...(cardId !== null ? { cardId } : {}),
    ...(optic !== undefined ? { optic } : {}),
    ...(speed !== null ? { speedBps: speed } : {}),
  };
  for (const faceplate of faceplates) {
    const match = faceplatePortMatch(faceplate, label, connector);
    if (match) {
      const { role, uplink } = roleAndUplinkOf(match);
      return {
        id: portId,
        label,
        connector,
        row: rowNumber(match.row),
        column: match.column,
        rowKind: match.row,
        gapBefore: match.groupGapBefore,
        uplink,
        role,
        face: explicit ?? faceplate.face,
        passThroughId,
        cable,
        service: fields.service ?? null,
        ...(fields.mac !== undefined ? { mac: fields.mac } : {}),
    ...(fields.consoleBaud !== undefined ? { consoleBaud: fields.consoleBaud } : {}),
    ...(fields.connectionPoint !== undefined ? { connectionPoint: fields.connectionPoint } : {}),
    ...(fields.circuit !== undefined ? { circuit: fields.circuit } : {}),
    ...(fields.carrier !== undefined ? { carrier: fields.carrier } : {}),
        ...extra,
      };
    }
  }
  // A card's ports are never on the catalogue faceplate: they are drawn in the card's own bay.
  if (catalogueModelKnown && cardId === null) return undefined;
  return {
    id: portId,
    label,
    connector,
    row: 0,
    column: 0,
    uplink: false,
    role: null,
    face: explicit ?? 'front',
    passThroughId,
    cable,
    service: fields.service ?? null,
    ...(fields.plateX !== undefined && fields.plateY !== undefined ? { plate: { x: fields.plateX, y: fields.plateY } } : {}),
    ...(fields.mac !== undefined ? { mac: fields.mac } : {}),
    ...(fields.consoleBaud !== undefined ? { consoleBaud: fields.consoleBaud } : {}),
    ...(fields.connectionPoint !== undefined ? { connectionPoint: fields.connectionPoint } : {}),
    ...(fields.circuit !== undefined ? { circuit: fields.circuit } : {}),
    ...(fields.carrier !== undefined ? { carrier: fields.carrier } : {}),
    ...extra,
  };
}

/** Every LIVE `FittedIn` this chassis has, whichever slot each is in. */
function fittedSupplies(doc: Document, chassisId: string): GraphEdge[] {
  return edgesOut(doc, chassisId, 'FittedIn');
}

/** One `InletView` for a FIXED slot (`hotSwap: false`) — its `c14` inlet is
 * a `PhysicalPort` directly on the chassis (`commands.ts`'s `placeChassis`),
 * matched by `label`. Always `fitted: true` (ADR-0050 §4: nothing to fit or
 * remove); a synthetic id only if the port itself is somehow missing (a
 * document Fathom's own writer never produces, but `view.ts` never
 * assumes it is the only writer). */
function fixedInletView(
  doc: Document,
  chassisId: string,
  hasPorts: readonly GraphEdge[],
  slot: CataloguePsuSlot,
  closetRackIds: ReadonlySet<string>,
): InletView {
  const edge = hasPorts.find((e) => {
    const p = findNode(doc, e.to);
    if (!p || !isLiveNode(p)) return false;
    const f = readPhysicalPortFields(p);
    return f.connector === 'c14' && f.label === slot.name;
  });
  const node = edge ? findNode(doc, edge.to) : undefined;
  const fields = node ? readPhysicalPortFields(node) : {};
  return {
    id: edge?.to ?? `slot:${chassisId}:${slot.name}`,
    label: fields.label ?? slot.name,
    connector: fields.connector ?? 'c14',
    row: rowNumber(slot.position.row),
    column: slot.position.column,
    uplink: false,
    role: null,
    face: explicitFaceOf(fields.face) ?? slot.face,
    passThroughId: edge ? passThroughIdOf(doc, edge.to) : null,
    cable: edge ? portCableView(doc, edge.to, closetRackIds) : null,
    service: fields.service ?? null,
    slot: slot.name,
    hotSwap: false,
    fitted: true,
    supplyId: null,
    serial: null,
    model: null,
    position: slot.position,
  };
}

/** One `InletView` for a HOT-SWAP slot (`hotSwap: true`) — a live
 * `PowerSupply`, `FittedIn` this chassis, whose `PowerSupply.slot` matches;
 * `fitted: false` (and a synthetic id) when `removeSupply` (`supplies.ts`)
 * has emptied it, or it was never fitted. */
function hotSwapInletView(
  doc: Document,
  chassisId: string,
  fitted: readonly GraphEdge[],
  slot: CataloguePsuSlot,
  closetRackIds: ReadonlySet<string>,
): InletView {
  const fittedEdge = fitted.find((e) => {
    const supply = findNode(doc, e.to);
    return supply !== undefined && readPowerSupplyFields(supply).slot === slot.name;
  });
  const base = {
    row: rowNumber(slot.position.row),
    column: slot.position.column,
    uplink: false,
    role: null,
    slot: slot.name,
    hotSwap: true as const,
    position: slot.position,
  };
  if (!fittedEdge) {
    return {
      ...base,
      id: `slot:${chassisId}:${slot.name}`,
      label: slot.name,
      connector: 'c14',
      face: slot.face,
      passThroughId: null,
      cable: null,
      service: null,
      fitted: false,
      supplyId: null,
      serial: null,
      model: null,
    };
  }
  const supplyId = fittedEdge.to;
  const supplyNode = findNode(doc, supplyId);
  const supplyFields = supplyNode ? readPowerSupplyFields(supplyNode) : {};
  const inletEdge = edgesOut(doc, supplyId, 'HasPort')[0];
  const inletNode = inletEdge ? findNode(doc, inletEdge.to) : undefined;
  const portFields = inletNode ? readPhysicalPortFields(inletNode) : {};
  return {
    ...base,
    id: inletEdge?.to ?? `slot:${chassisId}:${slot.name}`,
    label: portFields.label ?? slot.name,
    connector: portFields.connector ?? 'c14',
    face: explicitFaceOf(portFields.face) ?? slot.face,
    passThroughId: inletEdge ? passThroughIdOf(doc, inletEdge.to) : null,
    cable: inletEdge ? portCableView(doc, inletEdge.to, closetRackIds) : null,
    service: portFields.service ?? null,
    fitted: true,
    supplyId,
    serial: supplyFields.serial ?? null,
    model: supplyFields.model ?? null,
    ...missingOf(supplyNode, 'PowerSupply.missing_since'),
    ...warrantyOf(supplyNode, 'PowerSupply.warranty_end'),
  };
}

/** Every PSU slot the catalogue model declares, joined with what this
 * document has fitted (`fixedInletView`/`hotSwapInletView` above). Empty
 * when there is no catalogue model to read `psuSlots` from — `position`,
 * `hotSwap` and `face` all come from the catalogue, never guessed
 * (ADR-0050 §3: "the catalogue stops recording an inlet as a count"). */
function psuInletsOf(
  doc: Document,
  chassisId: string,
  catalogueModel: CatalogueModel | undefined,
  closetRackIds: ReadonlySet<string>,
): InletView[] {
  if (!catalogueModel) return [];
  const hasPorts = edgesOut(doc, chassisId, 'HasPort');
  const fitted = fittedSupplies(doc, chassisId);
  return catalogueModel.psuSlots.map((slot) =>
    slot.hotSwap
      ? hotSwapInletView(doc, chassisId, fitted, slot, closetRackIds)
      : fixedInletView(doc, chassisId, hasPorts, slot, closetRackIds),
  );
}

/** ADR-0051 §1 — where `itemId` (a Chassis or PassiveNode) actually is,
 * read off whichever of `MountedIn` / `SitsOn` / `FixedTo` is live for it —
 * `commands.ts`'s `movePlacement` doc: "exactly one … survives". A `FixedTo`
 * target that is itself a `PassiveNode` is a board (`'board'`); any other
 * live target is a `Surface` (`'surface'`) — `FixedTo.to` names no other
 * kind (`schema/schema.yaml`). */
function placementOf(doc: Document, itemId: string): Placement {
  const mounted = edgesOut(doc, itemId, 'MountedIn')[0];
  if (mounted) {
    const f = readMountedInFields(mounted);
    const face = f.face === 'rear' ? 'rear' : 'front';
    return f.positionU === undefined
      ? { kind: 'rack', rackId: mounted.to, positionU: 0, face, spotUnknown: true }
      : { kind: 'rack', rackId: mounted.to, positionU: f.positionU, face };
  }
  const sitsOn = edgesOut(doc, itemId, 'SitsOn')[0];
  if (sitsOn) {
    const f = readSitsOnFields(sitsOn);
    return { kind: 'shelf', shelfId: sitsOn.to, slot: f.slot ?? 0 };
  }
  const fixedTo = edgesOut(doc, itemId, 'FixedTo')[0];
  if (fixedTo) {
    const f = readFixedToFields(fixedTo);
    const xMm = f.xMm ?? null;
    const yMm = f.yMm ?? null;
    if (isNodeOfKind(fixedTo.to, 'PassiveNode')) {
      return { kind: 'board', boardId: fixedTo.to, xMm, yMm };
    }
    return { kind: 'surface', surfaceId: fixedTo.to, xMm, yMm };
  }
  return { kind: 'none' };
}

/** One `ChassisView` for a rack-mounted or an unplaced chassis, so the editor opens either the same way.
 * `positionU`, `heightU` and `face` mean something only for a `'rack'` placement. */
function chassisView(
  doc: Document,
  chassisId: string,
  catalogue: readonly CatalogueModel[],
  closetRackIds: ReadonlySet<string>,
): ChassisView | undefined {
  const chassisNode = findNode(doc, chassisId);
  if (!chassisNode || !isLiveNode(chassisNode)) return undefined;

  const hasChassis = edgesIn(doc, chassisId, 'HasChassis')[0];
  const deviceId = hasChassis?.from ?? '';
  const deviceNode = deviceId ? findNode(doc, deviceId) : undefined;
  const chassisFields = readChassisFields(chassisNode);
  // A unit of an HA pair (#444) carries its own hostname; one chassis goes by its device's.
  const hostname = chassisFields.hostname || (deviceNode ? (readDeviceFields(deviceNode).hostname ?? '') : '');
  const role = fieldString(deviceNode, 'Device.role');
  const managementAddress = fieldString(deviceNode, 'Device.management_address');
  const serial = fieldString(chassisNode, 'Chassis.serial');

  const model = chassisFields.model ?? '';
  const catalogueModel = catalogueMatch(catalogue, model);

  const placement = placementOf(doc, chassisId);
  const mounted = placement.kind === 'rack' ? edgesOut(doc, chassisId, 'MountedIn')[0] : undefined;
  const mountedFields = mounted ? readMountedInFields(mounted) : undefined;
  const face = mountedFields?.face === 'rear' ? 'rear' : 'front';
  const heightU = catalogueModel?.rackUnits ?? mountedFields?.heightU ?? 1;

  const hasPorts = edgesOut(doc, chassisId, 'HasPort');
  // Filters the chassis's `c14` PSU inlet out of `ports` only when a
  // catalogue model exists to route it into `psuInlets` instead.
  const otherEdges = hasPorts.filter((e) => {
    if (!catalogueModel) return true;
    const portNode = findNode(doc, e.to);
    return portNode === undefined || readPhysicalPortFields(portNode).connector !== 'c14';
  });

  const ports = inFaceplateOrder(
    otherEdges
      .map((e) => portView(doc, e.to, catalogueModel?.faceplates ?? [], catalogueModel !== undefined, closetRackIds))
      .filter((p): p is PortView => p !== undefined),
    catalogueModel?.faceplates,
  );

  const psuInlets = psuInletsOf(doc, chassisId, catalogueModel, closetRackIds);
  const fittedInlets = psuInlets.filter((p) => p.fitted);
  const fedCount = fittedInlets.filter((p) => p.cable !== null).length;
  const singleFed = fittedInlets.length >= 2 && fedCount === 1;
  const oneFitted = psuInlets.length >= 2 && psuInlets.some((p) => !p.fitted);

  return {
    id: chassisId,
    deviceId,
    hostname,
    ...(chassisFields.hostname ? { unitName: true as const } : {}),
    model,
    vendor: catalogueModel?.vendor ?? '',
    positionU: mounted ? (mountedFields?.positionU ?? 0) : 1,
    heightU,
    face,
    ports,
    role,
    managementAddress,
    serial,
    ...conditionOfNode(chassisNode),
    ...missingOf(chassisNode, 'Chassis.missing_since'),
    ...warrantyOf(chassisNode, 'Chassis.warranty_end'),
    psuInlets,
    singleFed,
    oneFitted,
    placement,
    sketch: chassisFields.model === undefined && hasPorts.length > 0,
    cards: cardsOf(doc, chassisId),
    marks: marksOf(doc, chassisId),
    drawnModel: drawnModelOf(chassisNode),
    ...(catalogueModel?.cardSlots?.length ? { cardSlots: catalogueModel.cardSlots.map((s) => s.name) } : {}),
  };
}

/** ADR-0110: the "not found since" mark and the condition, only when recorded. */
function missingOf(node: GraphNode | undefined, key: string): { missingSince?: string } {
  const since = fieldString(node, key);
  return since === null ? {} : { missingSince: since };
}
function warrantyOf(node: GraphNode | undefined, key: string): { warrantyEnd?: string } {
  const end = fieldString(node, key);
  return end === null ? {} : { warrantyEnd: end };
}
function conditionOfNode(node: GraphNode): { condition?: string } {
  const condition = fieldString(node, 'Chassis.condition');
  return condition === null ? {} : { condition };
}

/** A shelf's or wall's device as `chassisView` reads it, spread into its occupant or fixture. */
function withChassis(doc: Document, chassisId: string, catalogue: readonly CatalogueModel[], closetRackIds: ReadonlySet<string>): { chassis?: ChassisView } {
  const chassis = chassisView(doc, chassisId, catalogue, closetRackIds);
  return chassis ? { chassis } : {};
}

/** ADR-0051 §1 — one item `SitsOn` a shelf, chassis or passive alike. */
function occupantView(
  doc: Document,
  sitsOnEdge: GraphEdge,
  catalogue: readonly CatalogueModel[],
  closetRackIds: ReadonlySet<string>,
): OccupantView | undefined {
  const itemId = sitsOnEdge.from;
  const node = findNode(doc, itemId);
  if (!node || !isLiveNode(node)) return undefined;
  const sits = readSitsOnFields(sitsOnEdge);
  const slot = sits.slot ?? 0;
  const xMm = sits.xMm ?? null;
  const yMm = sits.yMm ?? null;
  const hasPorts = edgesOut(doc, itemId, 'HasPort');

  if (isNodeOfKind(itemId, 'Chassis')) {
    const hasChassis = edgesIn(doc, itemId, 'HasChassis')[0];
    const deviceId = hasChassis?.from ?? '';
    const deviceNode = deviceId ? findNode(doc, deviceId) : undefined;
    const label = deviceNode ? (readDeviceFields(deviceNode).hostname ?? '') : '';
    const chassisFields = readChassisFields(node);
    const model = chassisFields.model ?? null;
    const catalogueModel = chassisFields.model ? catalogueMatch(catalogue, chassisFields.model) : undefined;
    // ADR-0051 §1: unlike `chassisView`'s own `otherEdges` (which keeps a
    // fixed-slot c14 inlet out of `ports` so `psuInletsOf` can draw it once,
    // in `ChassisView.psuInlets`), `OccupantView` has no `psuInlets` field of
    // its own to route a c14 port to instead — its one `ports` list is the
    // occupant's WHOLE faceplate, inlet included (`elevation.ts`'s own
    // `ShelfOccupantFaceplateItem` doc). Filtering c14 out here the same way
    // would simply drop the port from the view entirely, never drawn
    // anywhere — `design/places/renders/Shelf.png`'s own `nuc-01` shows its
    // C14 inlet listed under one PORTS heading, not a separate strip.
    const ports = inFaceplateOrder(
      hasPorts
        .map((e) => portView(doc, e.to, catalogueModel?.faceplates ?? [], catalogueModel !== undefined, closetRackIds))
        .filter((p): p is PortView => p !== undefined),
      catalogueModel?.faceplates,
    );
    return {
      id: itemId,
      kind: 'chassis',
      label,
      model,
      slot,
      xMm,
      yMm,
      ...(catalogueModel?.sizeMm ? { sizeMm: catalogueModel.sizeMm } : {}),
      ports,
      sketch: chassisFields.model === undefined && hasPorts.length > 0,
      ...withChassis(doc, itemId, catalogue, closetRackIds),
    };
  }

  const passiveFields = readPassiveNodeFields(node);
  const model = passiveFields.model ?? null;
  const catalogueModel = passiveFields.model ? catalogueMatch(catalogue, passiveFields.model) : undefined;
  const ports = inFaceplateOrder(
    hasPorts
      .map((e) => portView(doc, e.to, catalogueModel?.faceplates ?? [], catalogueModel !== undefined, closetRackIds))
      .filter((p): p is PortView => p !== undefined),
    catalogueModel?.faceplates,
  );
  return {
    id: itemId,
    kind: 'passive',
    label: passiveFields.label ?? '',
    model,
    slot,
    xMm,
    yMm,
    ...(catalogueModel?.sizeMm ? { sizeMm: catalogueModel.sizeMm } : {}),
    ...missingOf(node, 'PassiveNode.missing_since'),
    ports,
    sketch: passiveFields.model === undefined && hasPorts.length > 0,
  };
}

function shelfView(
  doc: Document,
  mountedEdge: GraphEdge,
  catalogue: readonly CatalogueModel[],
  closetRackIds: ReadonlySet<string>,
): ShelfView | undefined {
  const shelfId = mountedEdge.from;
  const node = findNode(doc, shelfId);
  if (!node || !isLiveNode(node)) return undefined;
  const passiveFields = readPassiveNodeFields(node);
  const mountedFields = readMountedInFields(mountedEdge);
  const catalogueModel = passiveFields.model ? catalogueMatch(catalogue, passiveFields.model) : undefined;
  const heightU = catalogueModel?.rackUnits ?? mountedFields.heightU ?? 1;
  const occupants = edgesIn(doc, shelfId, 'SitsOn')
    .map((e) => occupantView(doc, e, catalogue, closetRackIds))
    .filter((o): o is OccupantView => o !== undefined)
    .sort((a, b) => a.slot - b.slot);
  return {
    id: shelfId,
    label: passiveFields.label ?? '',
    positionU: mountedFields.positionU ?? 1,
    heightU,
    slots: passiveFields.slots ?? null,
    ...missingOf(node, 'PassiveNode.missing_since'),
    occupants,
  };
}

/** ADR-0051 §1 — one item `FixedTo` `targetId` (a surface or a board),
 * recursing into its own nested `fixtures` when `itemId` is itself a board
 * (`PassiveNode` form `board`) other things are `FixedTo`. */
function fixtureView(
  doc: Document,
  itemId: string,
  xMm: number | null,
  yMm: number | null,
  catalogue: readonly CatalogueModel[],
  closetRackIds: ReadonlySet<string>,
): FixtureView | undefined {
  const node = findNode(doc, itemId);
  if (!node || !isLiveNode(node)) return undefined;

  let label: string;
  let model: string | null;
  let form: string | null;
  let ports: PortView[];
  let psuInlets: InletView[];
  const kind: FixtureView['kind'] = isNodeOfKind(itemId, 'Chassis') ? 'chassis' : 'passive';

  if (kind === 'chassis') {
    const hasChassis = edgesIn(doc, itemId, 'HasChassis')[0];
    const deviceId = hasChassis?.from ?? '';
    const deviceNode = deviceId ? findNode(doc, deviceId) : undefined;
    label = deviceNode ? (readDeviceFields(deviceNode).hostname ?? '') : '';
    const chassisFields = readChassisFields(node);
    model = chassisFields.model ?? null;
    form = null;
    const catalogueModel = chassisFields.model ? catalogueMatch(catalogue, chassisFields.model) : undefined;
    const hasPorts = edgesOut(doc, itemId, 'HasPort');
    // `chassisView`'s own choice: a sketch fixture has no PSU slot for a
    // typed `c14` to route into, so it stays in `ports` rather than vanish.
    const otherEdges = hasPorts.filter((e) => {
      if (!catalogueModel) return true;
      const portNode = findNode(doc, e.to);
      return portNode === undefined || readPhysicalPortFields(portNode).connector !== 'c14';
    });
    ports = inFaceplateOrder(
      otherEdges
        .map((e) => portView(doc, e.to, catalogueModel?.faceplates ?? [], catalogueModel !== undefined, closetRackIds))
        .filter((p): p is PortView => p !== undefined),
      catalogueModel?.faceplates,
    );
    psuInlets = psuInletsOf(doc, itemId, catalogueModel, closetRackIds);
  } else {
    const passiveFields = readPassiveNodeFields(node);
    label = passiveFields.label ?? '';
    model = passiveFields.model ?? null;
    form = passiveFields.form ?? null;
    const catalogueModel = passiveFields.model ? catalogueMatch(catalogue, passiveFields.model) : undefined;
    ports = inFaceplateOrder(
      edgesOut(doc, itemId, 'HasPort')
        .map((e) => portView(doc, e.to, catalogueModel?.faceplates ?? [], catalogueModel !== undefined, closetRackIds))
        .filter((p): p is PortView => p !== undefined),
      catalogueModel?.faceplates,
    );
    psuInlets = [];
  }

  const nestedEdges = edgesIn(doc, itemId, 'FixedTo');
  const fixtures = nestedEdges
    .map((e) => {
      const f = readFixedToFields(e);
      return fixtureView(doc, e.from, f.xMm ?? null, f.yMm ?? null, catalogue, closetRackIds);
    })
    .filter((f): f is FixtureView => f !== undefined);

  const marked = kind === 'passive' ? missingOf(node, 'PassiveNode.missing_since') : {};
  return { id: itemId, kind, label, model, form, ...marked, xMm, yMm, ports, psuInlets, fixtures, ...(kind === 'chassis' ? withChassis(doc, itemId, catalogue, closetRackIds) : {}) };
}

function surfaceView(
  doc: Document,
  surfaceId: string,
  catalogue: readonly CatalogueModel[],
  closetRackIds: ReadonlySet<string>,
): SurfaceView | undefined {
  const node = findNode(doc, surfaceId);
  if (!node || !isLiveNode(node)) return undefined;
  const fields = readSurfaceFields(node);
  const fixedEdges = edgesIn(doc, surfaceId, 'FixedTo');
  const fixtures = fixedEdges
    .map((e) => {
      const f = readFixedToFields(e);
      return fixtureView(doc, e.from, f.xMm ?? null, f.yMm ?? null, catalogue, closetRackIds);
    })
    .filter((f): f is FixtureView => f !== undefined);
  const form =
    fields.form === 'wall' || fields.form === 'floor' || fields.form === 'desk' || fields.form === 'ceiling'
      ? fields.form
      : 'wall';
  return {
    id: surfaceId,
    label: fields.label ?? '',
    form,
    widthMm: fields.widthMm ?? null,
    heightMm: fields.heightMm ?? null,
    fixtures,
    cableRuns: cableRunsOf(doc, surfaceId),
  };
}

function freeRuns(rackHeightU: number, occupied: readonly { positionU: number; heightU: number }[]): Array<{ fromU: number; toU: number }> {
  const taken = new Array<boolean>(rackHeightU + 1).fill(false); // 1-indexed
  for (const c of occupied) {
    for (let u = c.positionU; u < c.positionU + c.heightU && u <= rackHeightU; u += 1) {
      if (u >= 1) taken[u] = true;
    }
  }
  const runs: Array<{ fromU: number; toU: number }> = [];
  let runStart: number | undefined;
  for (let u = 1; u <= rackHeightU; u += 1) {
    if (!taken[u]) {
      if (runStart === undefined) runStart = u;
    } else if (runStart !== undefined) {
      runs.push({ fromU: runStart, toU: u - 1 });
      runStart = undefined;
    }
  }
  if (runStart !== undefined) runs.push({ fromU: runStart, toU: rackHeightU });
  return runs;
}

function rackView(
  doc: Document,
  rackId: string,
  catalogue: readonly CatalogueModel[],
  closetRackIds: ReadonlySet<string>,
): RackView | undefined {
  const node = findNode(doc, rackId);
  if (!node || !isLiveNode(node)) return undefined;
  const fields = readRackFields(node);
  const heightU = fields.heightU ?? 0;

  // ADR-0051 §1 widens `MountedIn.from` to `[Chassis, PassiveNode]` — a
  // shelf occupies rack units exactly as a chassis does. Split the live
  // `MountedIn` edges by the mounted node's own kind so a shelf is drawn as
  // a `ShelfView`, never also counted in `chassis` below.
  const mountedEdges = edgesIn(doc, rackId, 'MountedIn');
  const chassisEdges = mountedEdges.filter((e) => isNodeOfKind(e.from, 'Chassis'));
  const shelfEdges = mountedEdges.filter((e) => isNodeOfKind(e.from, 'PassiveNode'));

  const allChassis = chassisEdges
    .map((e) => chassisView(doc, e.from, catalogue, closetRackIds))
    .filter((c): c is ChassisView => c !== undefined);
  const chassis = allChassis.filter((c) => c.placement.kind !== 'rack' || !c.placement.spotUnknown);
  const spotUnknown = allChassis.filter((c) => c.placement.kind === 'rack' && c.placement.spotUnknown);
  const shelves = shelfEdges
    .map((e) => shelfView(doc, e, catalogue, closetRackIds))
    .filter((s): s is ShelfView => s !== undefined);

  const occupied = [
    ...chassis.map((c) => ({ positionU: c.positionU, heightU: c.heightU })),
    ...shelves.map((s) => ({ positionU: s.positionU, heightU: s.heightU })),
  ];
  const pin = pinOf(doc, rackId);

  return {
    id: rackId,
    label: fields.label ?? '',
    heightU,
    unitNumbering: fields.unitNumbering ?? '',
    chassis,
    shelves,
    freeRuns: freeRuns(heightU, occupied),
    ...(spotUnknown.length > 0 ? { spotUnknown } : {}),
    row: fields.row ?? null,
    bay: fields.bay ?? null,
    cableRuns: cableRunsOf(doc, rackId),
    ...(pin ? { pin } : {}),
  };
}

/** Every device in `rack`, at a known unit or in its spot-unknown strip (#295). */
export function rackDevices<C>(rack: { chassis: readonly C[]; spotUnknown?: readonly C[] }): readonly C[] {
  return rack.spotUnknown?.length ? [...rack.chassis, ...rack.spotUnknown] : rack.chassis;
}

/** A chassis in a known rack at a unit nobody knows yet (#295): its `positionU` is 0, which no real unit is. */
export function isSpotUnknown(ch: Pick<ChassisView, 'positionU'>): boolean {
  return ch.positionU === 0;
}

/** Where in its rack a chassis is, as a person says it: "spot unknown", or its unit as `known` words it ("U12"). */
export function rackSpot<C extends Pick<ChassisView, 'positionU'>>(ch: C, known: (ch: C) => string = (c) => `U${c.positionU}`): string {
  return isSpotUnknown(ch) ? 'spot unknown' : known(ch);
}

/** `racks` grouped by `RackView.row`, front-ascending by `bay` within each
 * (ADR-0050 §2). Named rows sort by label, numerically aware so "Row 2"
 * precedes "Row 10" — the order a person expects, and a deterministic one:
 * creation order tied two racks made in the same millisecond to the random
 * half of their ulids, which made the row test flake on 2026-09-16. A rack
 * with no row is its own row, `label: null`, after every named one — never
 * grouped with other unrowed racks, which would assert a shared row nobody
 * stated. Two racks tied on `bay` (including two both `null`) order by
 * their own labels, the same way. */
function rowsOf(racks: readonly RackView[]): RowView[] {
  const named = new Map<string, RackView[]>();
  const namedOrder: string[] = [];
  const unrowed: RackView[] = [];
  for (const r of racks) {
    if (r.row !== null) {
      if (!named.has(r.row)) {
        named.set(r.row, []);
        namedOrder.push(r.row);
      }
      named.get(r.row)!.push(r);
    } else {
      unrowed.push(r);
    }
  }
  const byLabel = (a: string, b: string): number => a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' });
  const byBayAscending = (a: RackView, b: RackView): number =>
    (a.bay ?? Number.POSITIVE_INFINITY) - (b.bay ?? Number.POSITIVE_INFINITY) || byLabel(a.label, b.label);
  const rows: RowView[] = [...namedOrder].sort(byLabel).map((label) => ({
    label,
    racks: [...named.get(label)!].sort(byBayAscending),
  }));
  for (const r of [...unrowed].sort((a, b) => byLabel(a.label, b.label))) rows.push({ label: null, racks: [r] });
  return rows;
}

/** `media` → `kind` (`compat.ts`'s `CableKind`, docs/UI-SPEC.md "Cables"):
 * `power` is power; `smf`/`mmf` are fibre; everything else (the copper
 * media, plus `virtual`/`other`/an unrecognised token) draws as copper. */
function cableKindOfMedia(media: string): CableKind {
  if (media === 'power') return 'power';
  if (media === 'smf' || media === 'mmf') return 'fibre';
  return 'copper';
}

/** The rack that owns `placement`, for `cableEnd`/`portCableView` below —
 * the placement's own rack when it is `MountedIn` one directly, or, for a
 * shelf occupant, the shelf's own rack (a shelf is itself `MountedIn` a
 * rack — `shelfView`'s own doc); `null` for a surface/board fixture or an
 * unplaced item, neither of which has one. */
/** The rack or surface a placement finally stands in: `rackIdOfPlacement` for a rack or a shelf, the surface for a
 * thing fixed to one, and for a thing fixed to a board, the place the board stands in (boards nest). */
function placeIdOfPlacement(doc: Document, placement: Placement, depth = 0): string | null {
  if (placement.kind === 'surface') return placement.surfaceId;
  if (placement.kind === 'board') return depth > 16 ? null : placeIdOfPlacement(doc, placementOf(doc, placement.boardId), depth + 1);
  return rackIdOfPlacement(doc, placement);
}

function rackIdOfPlacement(doc: Document, placement: Placement): string | null {
  if (placement.kind === 'rack') return placement.rackId;
  if (placement.kind === 'shelf') {
    const mounted = edgesOut(doc, placement.shelfId, 'MountedIn')[0];
    return mounted ? mounted.to : null;
  }
  return null;
}

/** One `Terminates` edge off a `Cable`, resolved: a live `PhysicalPort`
 * placed somewhere (ADR-0051 §1: `MountedIn` a rack, `SitsOn` a shelf, or
 * `FixedTo` a surface/board — `placementOf`'s own three) becomes
 * `{portId, chassisId, rackId}`, `rackId` from `rackIdOfPlacement` above; a
 * live `ExternalPeer` becomes `{outside: true, label}` (`ExternalPeer.label`,
 * `schema/schema.yaml`, card "1" — `''` only if that invariant is somehow
 * violated). Anything this document cannot resolve (a dangling `to`, or a
 * port whose owner is not placed anywhere at all) is left out of
 * `CableView.ends` rather than guessed. */
function cableEnd(doc: Document, edge: GraphEdge): CableEnd | undefined {
  const kind = parseNodeId(edge.to).kind;
  if (kind === 'ExternalPeer') {
    const peer = findNode(doc, edge.to);
    if (!peer || !isLiveNode(peer)) return undefined;
    const label = fieldString(peer, 'ExternalPeer.label') ?? '';
    // A link between sites (ADR-0079 decision 5): both ids, or it is an ordinary outside end.
    const design = fieldString(peer, 'ExternalPeer.far_design');
    const element = fieldString(peer, 'ExternalPeer.far_element');
    return design && element ? { outside: true, label, far: { design, element } } : { outside: true, label };
  }
  const portId = edge.to;
  const portNode = findNode(doc, portId);
  if (!portNode || !isLiveNode(portNode)) return undefined;
  const hasPort = edgesIn(doc, portId, 'HasPort')[0];
  if (!hasPort) return undefined;
  const chassisId = hasPort.from;
  const placement = placementOf(doc, chassisId);
  // A free box (no rack, but a place on the canvas) is placed: step 8's open-device view cables to it.
  if (placement.kind === 'none' && pinOf(doc, chassisId) === null) return undefined;
  const rackId = rackIdOfPlacement(doc, placement);
  // The words for a far-end tag are read only when a tag needs them (a view holds thousands of ends): a getter
  // that leaves the end's own shape, and every comparison of it, as it was.
  const end: CableEnd = { portId, chassisId, rackId };
  let named: CableEndName | undefined;
  Object.defineProperty(end, 'named', { get: () => (named ??= endName(doc, portNode, chassisId, placement, rackId)), enumerable: false });
  return end;
}

/** The words a far-end tag uses for this end (`CableEndName`). */
function endName(doc: Document, portNode: GraphNode, chassisId: string, placement: Placement, rackId: string | null): CableEndName {
  const deviceId = edgesIn(doc, chassisId, 'HasChassis')[0]?.from;
  const deviceNode = deviceId ? findNode(doc, deviceId) : undefined;
  const rackNode = rackId != null ? findNode(doc, rackId) : undefined;
  const placeId = rackId == null ? placeIdOfPlacement(doc, placement) : null;
  const placeNode = placeId != null ? findNode(doc, placeId) : undefined;
  const on = placeNode != null ? readSurfaceFields(placeNode).label || null : null;
  return {
    hostname: deviceNode ? (readDeviceFields(deviceNode).hostname ?? '') : '',
    port: fieldString(portNode, 'PhysicalPort.label') ?? '',
    rack: rackNode != null ? readRackFields(rackNode).label || null : null,
    on,
  };
}

/** One `Cable` node, reduced for the drawing — `kind` from `media`,
 * `sheath` only when it is one of `SHEATH_VALUES` (`cables.ts`; a document
 * holding anything else is a shape Fathom's writer never produces),
 * `ends` from whatever live `Terminates` edges this cable actually has
 * (0, 1 — a one-ended or planned cable, 19 §3.4 — or 2). */
function cableView(doc: Document, node: GraphNode): CableView {
  const media = fieldString(node, 'Cable.media') ?? '';
  const sheathRaw = fieldString(node, 'Cable.sheath');
  const sheath = sheathRaw !== null && (SHEATH_VALUES as readonly string[]).includes(sheathRaw) ? (sheathRaw as Sheath) : null;
  const ownershipRaw = fieldString(node, 'Cable.ownership');
  const ownership = ownershipRaw !== null && (OWNERSHIP_VALUES as readonly string[]).includes(ownershipRaw) ? ownershipRaw : null;
  // Only a `Terminates` whose target is still there is an end: one left pointing at a removed port is not.
  const terminates = edgesOut(doc, node.id, 'Terminates').filter((e) => terminatesLiveTarget(doc, e));
  const ends = terminates.map((e) => cableEnd(doc, e)).filter((e): e is CableEnd => e !== undefined);
  // Counted from the edges, not from `ends`: a cable whose far device is not on the canvas yet
  // still has two ends, and is not a loose one.
  const looseEnd = terminates.length === 1 && parseNodeId(terminates[0]!.to).kind === 'PhysicalPort';
  const needsFinishing = node.fields['Cable.needs_finishing'];
  return {
    id: node.id,
    kind: cableKindOfMedia(media),
    media,
    sheath,
    label: fieldString(node, 'Cable.label'),
    lengthM: fieldNumber(node, 'Cable.length_m'),
    ownership,
    looseEnd,
    needsFinishing: needsFinishing?.presence === 'set' && needsFinishing.value === true,
    ends,
  };
}

// ---------------------------------------------------------------------------
// Incremental building (#459). A rack, a surface, a cable and an unplaced box each read a bounded
// part of the document, and `trackReads` records which. A view kept from an earlier document is
// handed back, the same object, while that document and this one give the same answers to every
// read, so an edit rebuilds only what it touched and the screens above keep what they hold by identity.

interface Kept {
  /** What else the build depended on besides the document (the rooms the view names). */
  context: string;
  value: unknown;
  reads: ReadSet;
}
const KEPT = new WeakMap<object, Map<string, Kept>>();

function keptFor(scope: object): Map<string, Kept> {
  let m = KEPT.get(scope);
  if (!m) KEPT.set(scope, (m = new Map()));
  return m;
}

/** `build`'s answer for `key`, kept from an earlier document when nothing it read has changed. */
function kept<T>(scope: object, doc: Document, key: string, context: string, used: Set<string>, build: () => T): T {
  used.add(key);
  const store = keptFor(scope);
  const was = store.get(key);
  if (was && was.context === context) {
    if (readsHold(doc, was.reads)) return was.value as T;
  }
  const { value, reads } = trackReads(build);
  store.set(key, { context, value, reads });
  return value;
}

/** How many views a store holds, for the test that it shrinks. */
export function keptCount(scope: object): number {
  return KEPT.get(scope)?.size ?? 0;
}
/** The store the cables' views live in (they need no catalogue). */
export const CABLE_STORE: object = {};

/** Lets go of what the last build did not ask for (a design closed, a cable or rack deleted). A second document built
 * alternately (the proposed one) costs the other its kept views, which only slows it. */
function tidy(scope: object, used: Set<string>): void {
  const store = KEPT.get(scope);
  if (!store) return;
  for (const k of [...store.keys()]) if (!used.has(k)) store.delete(k);
}

/** The first live `Premises` this document carries, and every live `Rack`
 * `HasRack` hangs off it, and every live `Surface` `HasSurface` hangs off it
 * (ADR-0051 §1). A document with none is an empty closet, not a refusal —
 * nothing has been drawn yet. `cables` is every live `Cable` this document
 * holds, regardless of premises: `Cable` is root-level (`cables.ts`'s module
 * doc — `HasCable`'s `from: [root]` is not a containment edge this document
 * ever writes), found the same way `premises` above is, by scanning
 * `doc.nodes` for the kind rather than following an edge — "a cable spans
 * two premises and cannot be contained by one" (`schema/schema.yaml`'s own
 * doc on `HasCable`). */
export function viewOf(doc: Document, catalogue: CatalogueModel[]): ClosetView {
  const premises = doc.nodes.find(
    (n) => isLiveNode(n) && isNodeOfKind(n.id, 'Premises'),
  );
  const used = new Set<string>();
  const cables = cableViews(doc, used);
  if (!premises) {
    const unplaced = unplacedChassisViews(doc, catalogue, new Set(), used);
    tidy(catalogue, used);
    return { premisesId: '', racks: [], cables, rows: [], surfaces: [], unplaced, ...freeViews(doc, unplaced) };
  }
  const rackEdges = edgesOut(doc, premises.id, 'HasRack');
  const surfaceEdges = edgesOut(doc, premises.id, 'HasSurface');
  // Every place this view draws: a cable to a device in any of them names it, not "Leaves this room".
  const closetRackIds = new Set([...rackEdges, ...surfaceEdges].map((e) => e.to));
  const context = [...closetRackIds].join(',');
  const racks = rackEdges
    .map((e) => kept(catalogue, doc, `rack:${e.to}`, context, used, () => rackView(doc, e.to, catalogue, closetRackIds)))
    .filter((r): r is RackView => r !== undefined);
  const surfaces = surfaceEdges
    .map((e) => kept(catalogue, doc, `surface:${e.to}`, context, used, () => surfaceView(doc, e.to, catalogue, closetRackIds)))
    .filter((s): s is SurfaceView => s !== undefined);
  const unplaced = unplacedChassisViews(doc, catalogue, closetRackIds, used);
  tidy(catalogue, used);
  return { premisesId: premises.id, racks, cables, rows: rowsOf(racks), surfaces, unplaced, ...freeViews(doc, unplaced) };
}

/** A premises and what stands in it, for the Inventory's Where bar. */
export interface PremisesIn {
  id: string;
  rackIds: string[];
  surfaceIds: string[];
}

/** Every live Premises (not only the first), their racks and surfaces merged into one view. */
export interface AllPremisesView extends ClosetView {
  premises: PremisesIn[];
}

/**
 * The Inventory's view: what `viewOf` gives for the first premises, widened to every live premises.
 * Racks, surfaces and rows of all of them are in one `ClosetView`; `premises` says which stands where.
 * With one premises (or none) it is `viewOf`'s answer. Cables are root-level, so already all there.
 */
export function viewOfAll(doc: Document, catalogue: CatalogueModel[]): AllPremisesView {
  const all = doc.nodes.filter((n) => isLiveNode(n) && isNodeOfKind(n.id, 'Premises'));
  if (all.length <= 1) {
    const v = viewOf(doc, catalogue);
    return { ...v, premises: all.map((p) => ({ id: p.id, rackIds: v.racks.map((r) => r.id), surfaceIds: v.surfaces.map((s) => s.id) })) };
  }
  const closetRackIds = new Set<string>();
  const edges = all.map((p) => ({ p, racks: edgesOut(doc, p.id, 'HasRack'), surfaces: edgesOut(doc, p.id, 'HasSurface') }));
  for (const e of edges) for (const r of [...e.racks, ...e.surfaces]) closetRackIds.add(r.to);
  const context = [...closetRackIds].join(',');
  const used = new Set<string>();
  const racks: RackView[] = [];
  const surfaces: SurfaceView[] = [];
  const premises: PremisesIn[] = [];
  for (const e of edges) {
    const mine = e.racks
      .map((r) => kept(catalogue, doc, `rack:${r.to}`, context, used, () => rackView(doc, r.to, catalogue, closetRackIds)))
      .filter((r): r is RackView => r !== undefined);
    const flat = e.surfaces
      .map((s) => kept(catalogue, doc, `surface:${s.to}`, context, used, () => surfaceView(doc, s.to, catalogue, closetRackIds)))
      .filter((s): s is SurfaceView => s !== undefined);
    racks.push(...mine);
    surfaces.push(...flat);
    premises.push({ id: e.p.id, rackIds: mine.map((r) => r.id), surfaceIds: flat.map((s) => s.id) });
  }
  const cables = cableViews(doc, used);
  const unplaced = unplacedChassisViews(doc, catalogue, closetRackIds, used);
  tidy(catalogue, used);
  return { premisesId: all[0]!.id, racks, cables, rows: rowsOf(racks), surfaces, unplaced, ...freeViews(doc, unplaced), premises };
}

/** The free boxes, lines and labels (`document/freeform.ts` writes them). */
function freeViews(doc: Document, unplaced: readonly ChassisView[]): Pick<ClosetView, 'free' | 'lines' | 'labels' | 'pairs'> {
  const free: FreeBoxView[] = [];
  for (const c of unplaced) {
    const pin = pinOf(doc, c.id);
    if (pin) free.push({ id: c.id, hostname: c.hostname, role: c.role, model: c.model, x: pin.x, y: pin.y, portCount: c.ports.length });
  }
  // #444: a unit with no pin whose pair has a unit on the canvas is drawn beside it, one box along
  // for each such unit, until a move pins it or a rack takes it. Inventory still lists it as not placed.
  const pinned = new Map(free.map((f) => [f.id, f]));
  const along = new Map<string, number>();
  for (const c of unplaced) {
    if (pinned.has(c.id)) continue;
    const device = edgesIn(doc, c.id, 'HasChassis')[0]?.from;
    if (!device) continue;
    const pair = edgesOut(doc, device, 'HasChassis')
      .map((e) => pinned.get(e.to))
      .find((f) => f !== undefined);
    if (!pair) continue;
    const n = (along.get(pair.id) ?? 0) + 1;
    along.set(pair.id, n);
    free.push({
      id: c.id,
      hostname: c.hostname,
      role: c.role,
      model: c.model,
      x: pair.x + n * (BOX_W + PAIR_GAP),
      y: pair.y,
      portCount: c.ports.length,
      pairOf: { id: pair.id, name: pair.hostname },
    });
  }
  const freeIds = new Set(free.map((f) => f.id));
  const lines: FreeLineView[] = [];
  for (const n of liveLineNodes(doc)) {
    const [aId, bId] = lineEnds(doc, n.id);
    if (aId && bId && freeIds.has(aId) && freeIds.has(bId)) lines.push({ id: n.id, aId, bId, label: lineLabelOf(doc, n.id) });
  }
  const labels: LabelView[] = [];
  for (const n of liveLabelNodes(doc)) {
    const v = labelView(doc, n);
    if (v) labels.push(v);
  }
  return { free, lines, labels, pairs: pairViews(doc, free) };
}

/** A device's group without its partition (`/Common/dg-web` is `dg-web`). */
function groupName(group: string): string {
  return group.split('/').filter((p) => p !== '').pop() ?? group;
}

/** #444: the HA pair a device is, if it is one: it names its sync-failover group, and two or more of
 * its chassis carry their own names, as the join writes them (`crates/fathom-inventory/src/trace.rs`'s
 * `pair_of`, the trace's own rule). `name` is the group's, without the partition; the device's own
 * hostname is its first unit's, so naming the pair by it would name a unit. */
export function haPairOf(doc: Document, deviceId: string): { name: string; unitIds: string[] } | null {
  const group = fieldString(findNode(doc, deviceId), 'Device.ha_group');
  if (!group) return null;
  const unitIds = edgesOut(doc, deviceId, 'HasChassis')
    .map((e) => findNode(doc, e.to))
    .filter((c): c is GraphNode => c !== undefined && c.absentSince === undefined && fieldString(c, 'Chassis.hostname') !== null)
    .map((c) => c.id);
  return unitIds.length >= 2 ? { name: groupName(group), unitIds } : null;
}

/** #444: each HA pair ([`haPairOf`]) with two or more units among the free boxes. */
function pairViews(doc: Document, free: readonly FreeBoxView[]): PairView[] {
  const onCanvas = new Set(free.map((f) => f.id));
  const out: PairView[] = [];
  const seen = new Set<string>();
  for (const f of free) {
    const deviceId = edgesIn(doc, f.id, 'HasChassis')[0]?.from;
    if (!deviceId || seen.has(deviceId)) continue;
    seen.add(deviceId);
    const pair = haPairOf(doc, deviceId);
    const unitIds = pair ? pair.unitIds.filter((id) => onCanvas.has(id)) : [];
    if (!pair || unitIds.length < 2) continue;
    const groups: string[] = [];
    const floats: string[] = [];
    for (const rg of edgesOut(doc, deviceId, 'HasRedundancyGroup')) {
      const node = findNode(doc, rg.to);
      if (!node || node.absentSince !== undefined) continue;
      const name = fieldString(node, 'RedundancyGroup.name');
      if (name) groups.push(groupName(name));
      for (const fl of edgesIn(doc, rg.to, 'FloatsIn')) {
        for (const a of edgesOut(doc, fl.from, 'HasAddress')) {
          const value = fieldString(findNode(doc, a.to), 'Address.value');
          if (value) floats.push(value.split('/')[0]!);
        }
      }
    }
    groups.sort((a, b) => a.localeCompare(b));
    floats.sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
    out.push({ deviceId, name: pair.name, unitIds, groups, floats: [...new Set(floats)] });
  }
  return out;
}

/** A `Chassis` node with no live `MountedIn`/`SitsOn`/`FixedTo` at all — the
 * same walk `rows.ts`'s own `unplacedDeviceRows` runs over `doc.nodes`
 * directly, since `chassisView`/`rackView`/`surfaceView` above only ever
 * reach a chassis by following one of those three edges outward from a
 * placed root. */
function unplacedChassisViews(
  doc: Document,
  catalogue: readonly CatalogueModel[],
  closetRackIds: ReadonlySet<string>,
  used: Set<string>,
): ChassisView[] {
  const out: ChassisView[] = [];
  const context = [...closetRackIds].join(',');
  for (const node of doc.nodes) {
    if (!isLiveNode(node) || !isNodeOfKind(node.id, 'Chassis')) continue;
    const view = kept(catalogue, doc, `unplaced:${node.id}`, context, used, () => {
      const placed =
        edgesOut(doc, node.id, 'MountedIn').length > 0 ||
        edgesOut(doc, node.id, 'SitsOn').length > 0 ||
        edgesOut(doc, node.id, 'FixedTo').length > 0;
      return placed ? undefined : chassisView(doc, node.id, catalogue, closetRackIds);
    });
    if (view !== undefined) out.push(view);
  }
  return out;
}

/** Every live cable's view, each kept while nothing it read has changed. */
function cableViews(doc: Document, used: Set<string>): CableView[] {
  const out: CableView[] = [];
  for (const n of doc.nodes) {
    if (!isLiveNode(n) || !isNodeOfKind(n.id, 'Cable')) continue;
    // `n` itself is a read: a cable's own fields change the view, and `cableView` is handed the node, not its id.
    out.push(kept(CABLE_STORE, doc, `cable:${n.id}`, '', used, () => cableView(doc, findNode(doc, n.id) ?? n)));
  }
  tidy(CABLE_STORE, used);
  return out;
}
