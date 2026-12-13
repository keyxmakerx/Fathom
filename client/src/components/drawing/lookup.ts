import type { ChassisView, ClosetView, PortView, RackView } from './contract';
// `ShelfView`/`OccupantView`/`SurfaceView`/`FixtureView` are ADR-0051 §1's
// own new shapes — read straight off `document/view.ts`, the one place
// they are declared, for the same reason `elevation.ts`'s and
// `ShelfPlate.tsx`'s own file headers give: `./contract.ts` (off limits
// this session) has not widened its re-export list to carry them yet.
import { rackDevices, type FixtureView, type OccupantView, type ShelfView, type SurfaceView } from '../../document/view';
import { shelfNodeId, surfaceNodeId } from './nodeId';

/** Pure lookups over the view, shared by the editor and the drawing. Never
 * invents a result: each returns `undefined` when the id names nothing in
 * this view, rather than guessing. */

/** A view is never changed once built: each lookup kind is indexed the first time it is asked, and the index lives as
 * long as its view. A scan per lookup made drawing a big design quadratic (#72). The first match wins, as a scan's. */
const indexes = new WeakMap<ClosetView, Map<string, Map<string, unknown>>>();

function indexed<T>(view: ClosetView, kind: string, build: (put: (id: string, value: T) => void) => void): Map<string, T> {
  let kinds = indexes.get(view);
  if (kinds == null) indexes.set(view, (kinds = new Map()));
  let index = kinds.get(kind) as Map<string, T> | undefined;
  if (index == null) {
    const made = new Map<string, T>();
    build((id, value) => {
      if (!made.has(id)) made.set(id, value);
    });
    kinds.set(kind, made);
    index = made;
  }
  return index;
}

export function findRack(view: ClosetView, rackId: string): RackView | undefined {
  return indexed<RackView>(view, 'rack', (put) => {
    for (const rack of view.racks) put(rack.id, rack);
  }).get(rackId);
}

/** ADR-0051 §1, A shelf itself, found by
 * its OWN id (`Selection`'s `'shelf'` kind, `contract.ts`) — the rack that
 * carries it alongside, the same shape `findChassis` gives a rack chassis.
 * `undefined` when this view carries no such shelf, never invented. */
export function findShelf(view: ClosetView, shelfId: string): { rack: RackView; shelf: ShelfView } | undefined {
  return indexed<{ rack: RackView; shelf: ShelfView }>(view, 'shelf', (put) => {
    for (const rack of view.racks) for (const shelf of rack.shelves ?? []) put(shelf.id, { rack, shelf });
  }).get(shelfId);
}

export function findChassis(
  view: ClosetView,
  chassisId: string,
): { rack: RackView; chassis: ChassisView } | undefined {
  return indexed<{ rack: RackView; chassis: ChassisView }>(view, 'chassis', (put) => {
    for (const rack of view.racks) for (const chassis of rackDevices(rack)) put(chassis.id, { rack, chassis });
  }).get(chassisId);
}

/** A chassis with no live `MountedIn`/`SitsOn`/`FixedTo` at all
 * (`ClosetView.unplaced`, `document/view.ts`) — found by its own id, the
 * same "search, never guess" rule every other lookup in this module keeps.
 * `undefined` when this view carries no such chassis. */
export function findUnplacedChassis(view: ClosetView, chassisId: string): ChassisView | undefined {
  return view.unplaced.find((c) => c.id === chassisId);
}

export function findPort(
  view: ClosetView,
  portId: string,
): { rack: RackView; chassis: ChassisView; port: PortView } | undefined {
  return indexed<{ rack: RackView; chassis: ChassisView; port: PortView }>(view, 'port', (put) => {
    for (const rack of view.racks) for (const chassis of rackDevices(rack)) for (const port of chassis.ports) put(port.id, { rack, chassis, port });
  }).get(portId);
}

/** Same lookup, widened to a chassis's `psuInlets` too — UI-SPEC "Power":
 * the inlets draw on the rack's own left rail, not the faceplate, so a
 * cable ending at one routes through the rack node's rail handle
 * (`Drawing.tsx`), not the chassis node's — `isPsuInlet` is what tells a
 * caller which handle to reach for. */
export function findAnyPort(
  view: ClosetView,
  portId: string,
): { rack: RackView; chassis: ChassisView; port: PortView; isPsuInlet: boolean } | undefined {
  const onFaceplate = findPort(view, portId);
  if (onFaceplate) return { ...onFaceplate, isPsuInlet: false };
  return indexed<{ rack: RackView; chassis: ChassisView; port: PortView; isPsuInlet: boolean }>(view, 'inlet', (put) => {
    for (const rack of view.racks) for (const chassis of rackDevices(rack)) for (const inlet of chassis.psuInlets) put(inlet.id, { rack, chassis, port: inlet, isPsuInlet: true });
  }).get(portId);
}

/** ADR-0051 §1 — a port on a shelf occupant (`RackView.shelves[].occupants[].ports`,
 * `ShelfPlate.tsx`'s own faceplate), found the same way `findPort` finds one
 * on a rack chassis's own: `undefined` when no shelf occupant in this view
 * carries it, never invented. An occupant's own PSU inlet (if it has one)
 * is already one of its `ports` (`elevation.ts`'s own note: unlike
 * `ChassisView`, `OccupantView` has no separate `psuInlets` list), so there
 * is nothing extra to search here the way `findAnyPort` above needs for a
 * chassis. */
export function findShelfOccupantPort(
  view: ClosetView,
  portId: string,
): { rack: RackView; shelf: ShelfView; occupant: OccupantView; port: PortView } | undefined {
  return indexed<{ rack: RackView; shelf: ShelfView; occupant: OccupantView; port: PortView }>(view, 'occupant-port', (put) => {
    for (const rack of view.racks)
      for (const shelf of rack.shelves ?? []) for (const occupant of shelf.occupants) for (const port of occupant.ports) put(port.id, { rack, shelf, occupant, port });
  }).get(portId);
}

/** Every port on a surface's fixtures, depth first: a fixture's ports, then its inlets, then its nested fixtures'. */
function eachFixturePort(
  surface: SurfaceView,
  fixtures: readonly FixtureView[],
  put: (id: string, value: { surface: SurfaceView; fixture: FixtureView; port: PortView; isPsuInlet: boolean }) => void,
): void {
  for (const fixture of fixtures) {
    for (const port of fixture.ports) put(port.id, { surface, fixture, port, isPsuInlet: false });
    for (const inlet of fixture.psuInlets) put(inlet.id, { surface, fixture, port: inlet, isPsuInlet: true });
    eachFixturePort(surface, fixture.fixtures, put);
  }
}

/** ADR-0051 §1 — a port on a surface fixture (a floor-standing UPS, an ONT
 * screwed to a wall, an outlet block on a board), wherever it sits in the
 * closet's surfaces: `undefined` when no fixture in this view carries it,
 * never invented — the same "search, never guess" rule every lookup in this
 * module already keeps. */
export function findSurfaceFixturePort(
  view: ClosetView,
  portId: string,
): { surface: SurfaceView; fixture: FixtureView; port: PortView; isPsuInlet: boolean } | undefined {
  return indexed<{ surface: SurfaceView; fixture: FixtureView; port: PortView; isPsuInlet: boolean }>(view, 'fixture-port', (put) => {
    for (const surface of view.surfaces ?? []) eachFixturePort(surface, surface.fixtures, put);
  }).get(portId);
}

/** Where a port is, ANYWHERE this closet draws one — a rack chassis's own
 * faceplate or rail inlet (`findAnyPort`), a shelf occupant's (`findShelfOccupantPort`),
 * or a surface fixture's (`findSurfaceFixturePort`), tried in that order.
 * `Drawing.tsx`'s one entry point for resolving a drag-to-connect end or a
 * cable's own end to a real node/handle regardless of which of the three
 * places it lands in (ADR-0051 §1/§2: a shelf occupant or a surface
 * fixture's ports resolve to a real handle exactly as a chassis port
 * already does). `undefined` when this view carries no such port at all. */
export type PortLocation =
  | ({ place: 'chassis' } & NonNullable<ReturnType<typeof findAnyPort>>)
  | ({ place: 'shelf' } & NonNullable<ReturnType<typeof findShelfOccupantPort>>)
  | ({ place: 'fixture' } & NonNullable<ReturnType<typeof findSurfaceFixturePort>>);

export function locatePort(view: ClosetView, portId: string): PortLocation | undefined {
  const onChassis = findAnyPort(view, portId);
  if (onChassis) return { place: 'chassis', ...onChassis };
  const onShelf = findShelfOccupantPort(view, portId);
  if (onShelf) return { place: 'shelf', ...onShelf };
  const onFixture = findSurfaceFixturePort(view, portId);
  if (onFixture) return { place: 'fixture', ...onFixture };
  return undefined;
}

/** ADR-0051 §1/§2 — the two of `locatePort`'s three places `Drawing.tsx`'s
 * own `resolveEnd` cannot read a real React Flow node for off `findAnyPort`
 * alone: a shelf occupant's port resolves to its shelf's ONE node
 * (`shelfNodeId`, `ShelfPlate.tsx` — an occupant is content inside it, not a
 * node of its own), and a surface fixture's resolves to its surface's ONE
 * node (`surfaceNodeId`, `SurfaceNode.tsx`) however deep the fixture nests
 * under a board — a board's own fixtures are content inside their surface's
 * one node too. Both draw a real `Handle` under the port's own id
 * (`ShelfPlate.tsx`'s `GlyphRow`, `SurfaceNode.tsx`'s `PortGlyphs`), so the
 * handle id is always just `portId`. Pure and DOM-free on purpose — the
 * chassis case (`findAnyPort`) stays `Drawing.tsx`'s own concern, since a
 * PSU inlet's power lead needs elevation/camera-stop state this function
 * does not have (`elevation.ts`'s `powerLeadHandle`). `undefined` when
 * `portId` names neither place — including a chassis port, which this
 * function never resolves (that is `findAnyPort`'s job, tried first by the
 * caller). */
export function resolvePlaceNode(view: ClosetView, portId: string): { nodeId: string; handleId: string } | undefined {
  const location = locatePort(view, portId);
  if (location?.place === 'shelf') return { nodeId: shelfNodeId(location.shelf.id), handleId: portId };
  if (location?.place === 'fixture') return { nodeId: surfaceNodeId(location.surface.id), handleId: portId };
  return undefined;
}

/** ADR-0051 §1 — an occupant (`SitsOn` a shelf), found by its OWN id, not a
 * port's — the editor's own entry point for the `Selection`'s `'occupant'`
 * kind (`contract.ts`), alongside the shelf and rack that carry it so a
 * caller can build the `Placement` (`document/view.ts`) that placement
 * reduces to: `{ kind: 'shelf', shelfId: shelf.id, slot: occupant.slot }`.
 * `undefined` when this view carries no such occupant, never invented. */
export function findOccupant(
  view: ClosetView,
  occupantId: string,
): { rack: RackView; shelf: ShelfView; occupant: OccupantView } | undefined {
  return indexed<{ rack: RackView; shelf: ShelfView; occupant: OccupantView }>(view, 'occupant', (put) => {
    for (const rack of view.racks) for (const shelf of rack.shelves ?? []) for (const occupant of shelf.occupants) put(occupant.id, { rack, shelf, occupant });
  }).get(occupantId);
}

/** ADR-0051 §1 — a fixture (`FixedTo` a surface or a board), found by its OWN
 * id, alongside the surface it hangs off and its immediate parent fixture —
 * the board it nests under, `null` when it sits directly on the surface —
 * so a caller can build the matching `Placement`: `{ kind: 'surface', ... }`
 * when `parent` is `null`, `{ kind: 'board', boardId: parent.id, ... }`
 * otherwise (`document/view.ts`'s own `placementOf` reads the same
 * distinction back off which kind of node `FixedTo.to` names). `undefined`
 * when this view carries no such fixture, never invented. */
export function findFixture(
  view: ClosetView,
  fixtureId: string,
): { surface: SurfaceView; parent: FixtureView | null; fixture: FixtureView } | undefined {
  function search(
    fixtures: readonly FixtureView[],
    parent: FixtureView | null,
  ): { parent: FixtureView | null; fixture: FixtureView } | undefined {
    for (const fixture of fixtures) {
      if (fixture.id === fixtureId) return { parent, fixture };
      const nested = search(fixture.fixtures, fixture);
      if (nested) return nested;
    }
    return undefined;
  }
  for (const surface of view.surfaces ?? []) {
    const found = search(surface.fixtures, null);
    if (found) return { surface, parent: found.parent, fixture: found.fixture };
  }
  return undefined;
}

/** A device wherever it sits: in a rack, on a shelf, on a wall or board, or unplaced. `rack` is set only in a
 * rack unit; `where` names a shelf's slot or a wall instead. */
export function findDevice(
  view: ClosetView,
  chassisId: string,
): { chassis: ChassisView; rack?: RackView; where?: string } | undefined {
  const racked = findChassis(view, chassisId);
  if (racked != null) return racked;
  const occupant = findOccupant(view, chassisId);
  if (occupant?.occupant.chassis != null) {
    return { chassis: occupant.occupant.chassis, where: `${occupant.shelf.label || 'Shelf'}, slot ${occupant.occupant.slot}` };
  }
  const fixture = findFixture(view, chassisId);
  if (fixture?.fixture.chassis != null) {
    return { chassis: fixture.fixture.chassis, where: fixture.parent?.label || fixture.surface.label || 'On a wall' };
  }
  const unplaced = findUnplacedChassis(view, chassisId);
  return unplaced != null ? { chassis: unplaced } : undefined;
}
