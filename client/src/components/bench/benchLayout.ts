// ADR-0102, the bench: racks, shelves, walls and boxes pulled out together at the faceplate zoom. Pure. What
// is on the bench and where it sits is scratch, never written to the design; only the cables drawn are facts.

import type { CableView, ChassisView, ClosetView, FixtureView, PortView, RackView } from '../../document/view';
import { faceplateItem } from '../drawing/elevation';
import { faceplateLayoutFor } from '../drawing/faceplate';
import { U_PX, uToOffsetPx } from '../drawing/geometry';
import { findDevice, findFixture, findOccupant, findRack, findShelf } from '../drawing/lookup';
import { NAME_PX, PLATE_W, type JotPlate } from '../jot/jotLayout';

/** What was pulled out. A rack comes as a rack; a shelf or a wall comes as the boxes on it. */
export type BenchItem = { kind: 'rack' | 'shelf' | 'surface' | 'chassis'; id: string };

export type Side = 'front' | 'rear';

/** The U numbers' column beside a rack on the bench. */
export const U_COL = 22;
/** Room above a rack for its title. */
export const RACK_TITLE_PX = 16;
/** Space between things laid out side by side. */
export const GAP = 64;

/** A plate on the bench: the jot plate, where its device lives, and whether it stands free of a rack. */
export interface BenchPlate extends JotPlate {
  /** The rack it is drawn in, when it is drawn in one. */
  rackId: string | null;
  /** Where it lives in the design, in words: "R1 · U5", "Shelf A, slot 2", "Study wall", "on the canvas". */
  lives: string;
  /** Not in a rack unit: on a shelf, a wall, the canvas or nowhere yet. Its sides show when turned round. */
  freeStanding: boolean;
}

/** One row of a rack drawn on the bench, top to bottom. */
export interface RackRow {
  /** Top of the row from the rack's top, in stage units. */
  y: number;
  h: number;
  kind: 'device' | 'shelf' | 'free' | 'out';
  /** U number of the row's top unit. */
  topU: number;
  /** The words a row says when it draws no plate: a shelf's name and what sits on it, or a box pulled beside. */
  text: string;
}

/** A rack on the bench: its frame and the plates mounted in it. */
export interface BenchRack {
  rack: RackView;
  /** The frame's top-left on the bench; plates are placed from it. */
  x: number;
  y: number;
  w: number;
  h: number;
  rows: RackRow[];
  plates: BenchPlate[];
}

/** One thing that moves as a unit: a rack with its plates, or a loose plate. */
export type BenchBlock = { key: string; rack: BenchRack; plate?: undefined } | { key: string; rack?: undefined; plate: BenchPlate };

export interface Bench {
  blocks: BenchBlock[];
  /** Every item asked for that is still in the design. */
  items: BenchItem[];
}

export const itemKey = (item: BenchItem): string => `${item.kind}:${item.id}`;

/** The ports a plate shows from `side`. A racked device shows the faceplate facing that way with its inlets
 * (ADR-0050 §1). A free-standing box shows its front (and top) from the front, its rear and both sides turned. */
export function portsFacing(chassis: ChassisView, side: Side, freeStanding: boolean): PortView[] {
  if (!freeStanding) {
    const item = faceplateItem(chassis, side);
    return [...item.ports, ...item.inlets];
  }
  const faces = side === 'front' ? ['front', 'top'] : ['rear', 'left', 'right'];
  return [...chassis.ports, ...chassis.psuInlets].filter((p) => faces.includes(p.face));
}

function plateFor(chassis: ChassisView, side: Side, opts: { rackId: string | null; lives: string; freeStanding: boolean; heightU: number }): BenchPlate {
  const ports = portsFacing(chassis, side, opts.freeStanding);
  const name = chassis.hostname || 'unnamed';
  return {
    chassis,
    x: 0,
    y: 0,
    w: PLATE_W,
    h: opts.heightU * U_PX,
    layout: faceplateLayoutFor(ports, opts.heightU, name),
    ports,
    isDevice: false,
    rackId: opts.rackId,
    lives: opts.lives,
    freeStanding: opts.freeStanding,
  };
}

/** Where a device lives, in words, and whether it sits in a rack unit. */
export function livesAt(view: ClosetView, chassisId: string): { lives: string; rackId: string | null } | null {
  const found = findDevice(view, chassisId);
  if (!found) return null;
  if (found.rack) return { lives: `${found.rack.label || 'Rack'} · U${found.chassis.positionU}`, rackId: found.rack.id };
  if (found.where) return { lives: found.where, rackId: null };
  return { lives: view.free.some((f) => f.id === chassisId) ? 'on the canvas' : 'not placed yet', rackId: null };
}

function fixtureChassis(fixtures: readonly FixtureView[], out: string[]): void {
  for (const f of fixtures) {
    if (f.chassis) out.push(f.chassis.id);
    fixtureChassis(f.fixtures, out);
  }
}

/** The loose plates an item brings: a box itself, or the boxes on a shelf or wall. */
function looseOf(view: ClosetView, item: BenchItem): string[] {
  const out: string[] = [];
  if (item.kind === 'chassis') out.push(item.id);
  else if (item.kind === 'shelf') {
    for (const o of findShelf(view, item.id)?.shelf.occupants ?? []) if (o.chassis) out.push(o.chassis.id);
  } else if (item.kind === 'surface') {
    const surface = (view.surfaces ?? []).find((s) => s.id === item.id);
    if (surface) fixtureChassis(surface.fixtures, out);
  }
  // A rack brings nothing loose here: `pullOut` lists what sits on its shelves as boxes of their own.
  return out;
}

function exists(view: ClosetView, item: BenchItem): boolean {
  switch (item.kind) {
    case 'rack':
      return findRack(view, item.id) != null;
    case 'shelf':
      return findShelf(view, item.id) != null;
    case 'surface':
      return (view.surfaces ?? []).some((s) => s.id === item.id);
    case 'chassis':
      return findDevice(view, item.id) != null;
  }
}

/** A rack drawn on the bench from `side`: the frame mirrored on the rear (U numbers on the right), each device
 * at its units, a shelf's row naming what stands beside, and a device in `beside` drawn as a gap that says so. */
export function benchRack(rack: RackView, side: Side, beside: ReadonlySet<string>): BenchRack {
  const w = U_COL + PLATE_W;
  const h = rack.heightU * U_PX;
  const plateX = side === 'front' ? U_COL : 0;
  const rows: RackRow[] = [];
  const plates: BenchPlate[] = [];
  for (const c of rack.chassis) {
    const y = uToOffsetPx(rack.heightU, c.positionU, c.heightU);
    const topU = c.positionU + c.heightU - 1;
    if (beside.has(c.id)) {
      rows.push({ y, h: c.heightU * U_PX, kind: 'out', topU, text: `${c.hostname || 'unnamed'} · out beside the rack` });
      continue;
    }
    rows.push({ y, h: c.heightU * U_PX, kind: 'device', topU, text: '' });
    const plate = plateFor(c, side, { rackId: rack.id, lives: `${rack.label || 'Rack'} · U${c.positionU}`, freeStanding: false, heightU: c.heightU });
    plates.push({ ...plate, x: plateX, y });
  }
  for (const s of rack.shelves ?? []) {
    const names = s.occupants.map((o) => o.label).filter((n) => n !== '');
    const text = `${s.label || 'Shelf'}${names.length > 0 ? ` · ${names.join(', ')} beside` : ' · empty'}`;
    rows.push({ y: uToOffsetPx(rack.heightU, s.positionU, s.heightU), h: s.heightU * U_PX, kind: 'shelf', topU: s.positionU + s.heightU - 1, text });
  }
  for (const run of rack.freeRuns) rows.push({ y: uToOffsetPx(rack.heightU, run.fromU, run.toU - run.fromU + 1), h: (run.toU - run.fromU + 1) * U_PX, kind: 'free', topU: run.toU, text: '' });
  rows.sort((a, b) => a.y - b.y);
  return { rack, x: 0, y: 0, w, h, rows, plates };
}

/**
 * Everything on the bench, laid out: racks left to right, then the loose plates in columns to their right.
 * `at` holds where a person has dragged a block (by its key); the rest take the next free place. `beside`
 * names racked devices pulled out of their rack frame to stand on the bench. Items no longer in the design
 * drop out (a colleague removed them, or an undo).
 */
export function benchLayout(
  view: ClosetView,
  asked: readonly BenchItem[],
  side: Side,
  at: ReadonlyMap<string, { x: number; y: number }>,
  beside: ReadonlySet<string> = new Set(),
  /** A narrow screen (a phone): the loose plates go under the racks rather than beside them. */
  narrow = false,
): Bench {
  const items = asked.filter((i) => exists(view, i));
  const racks = items.filter((i) => i.kind === 'rack').map((i) => findRack(view, i.id)!);
  const rackIds = new Set(racks.map((r) => r.id));
  const loose: string[] = [];
  const seen = new Set<string>();
  const take = (id: string) => {
    if (seen.has(id)) return;
    seen.add(id);
    const home = livesAt(view, id);
    // A device in a rack already on the bench is drawn in it, unless it was pulled out beside.
    if (home?.rackId != null && rackIds.has(home.rackId) && !beside.has(id)) return;
    loose.push(id);
  };
  for (const i of items) for (const id of looseOf(view, i)) take(id);
  for (const id of beside) take(id);

  const blocks: BenchBlock[] = [];
  let x = 0;
  for (const rack of racks) {
    const key = `rack:${rack.id}`;
    const r = benchRack(rack, side, beside);
    const p = at.get(key) ?? { x, y: RACK_TITLE_PX };
    blocks.push({ key, rack: { ...r, x: p.x, y: p.y, plates: r.plates.map((pl) => ({ ...pl, x: pl.x + p.x, y: pl.y + p.y })) } });
    x = Math.max(x, p.x + r.w) + GAP;
  }
  const below = Math.max(0, ...racks.map((r) => RACK_TITLE_PX + r.heightU * U_PX)) + (racks.length > 0 ? GAP : 0);
  const column = narrow ? { x: 0, y: below + NAME_PX, w: 0 } : { x, y: NAME_PX, w: 0 };
  const top = column.y;
  const COLUMN_H = 6 * (2 * U_PX + NAME_PX + 24);
  for (const id of loose) {
    const found = findDevice(view, id);
    if (!found) continue;
    const home = livesAt(view, id)!;
    const occupant = findOccupant(view, id);
    const fixture = findFixture(view, id);
    const freeStanding = home.rackId == null || occupant != null || fixture != null;
    const heightU = Math.max(found.chassis.heightU, 2);
    const plate = plateFor(found.chassis, side, { rackId: null, lives: beside.has(id) ? `${home.lives}, out beside the rack` : home.lives, freeStanding: freeStanding && !beside.has(id), heightU });
    const key = `chassis:${id}`;
    let p = at.get(key);
    if (!p) {
      if (!narrow && column.y + plate.h > COLUMN_H && column.y > top) {
        column.x += column.w + GAP;
        column.y = top;
        column.w = 0;
      }
      p = { x: column.x, y: column.y };
      column.y += plate.h + NAME_PX + 24;
      column.w = Math.max(column.w, plate.w);
    }
    blocks.push({ key, plate: { ...plate, x: p.x, y: p.y } });
  }
  return { blocks, items };
}

/** Every plate on the bench, racked or loose. */
export function benchPlates(bench: Bench): BenchPlate[] {
  return bench.blocks.flatMap((b) => (b.rack ? b.rack.plates : [b.plate]));
}

/** The plate a port is on, by port id. */
export function plateOfPort(plates: readonly BenchPlate[]): Map<string, BenchPlate> {
  const m = new Map<string, BenchPlate>();
  for (const p of plates) for (const port of p.ports) m.set(port.id, p);
  return m;
}

/** Centre of a port on the bench, in stage units. */
export function portAt(plate: BenchPlate, portId: string): { x: number; y: number } | null {
  const box = plate.layout.byId.get(portId);
  return box ? { x: plate.x + box.x + box.w / 2, y: plate.y + box.y + box.h / 2 } : null;
}

/** The cables with both ends on the bench, once each, read off the ports themselves: a box placed nowhere is
 * outside the closet's cable list, but its port still names the far port. */
export function benchCables(plates: readonly BenchPlate[], view: ClosetView): { id: string; cable: CableView | null; a: { x: number; y: number }; b: { x: number; y: number } }[] {
  const byPort = plateOfPort(plates);
  const listed = new Map(view.cables.map((c) => [c.id, c]));
  const seen = new Set<string>();
  const out: { id: string; cable: CableView | null; a: { x: number; y: number }; b: { x: number; y: number } }[] = [];
  for (const p of plates) {
    for (const port of p.ports) {
      const end = port.cable;
      if (end == null || end.farPortId == null || seen.has(end.cableId)) continue;
      const far = byPort.get(end.farPortId);
      if (!far) continue;
      const a = portAt(p, port.id);
      const b = portAt(far, end.farPortId);
      if (!a || !b) continue;
      seen.add(end.cableId);
      out.push({ id: end.cableId, cable: listed.get(end.cableId) ?? null, a, b });
    }
  }
  return out;
}
