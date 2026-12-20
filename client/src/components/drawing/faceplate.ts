/** Where each port sits on a plate, and where the device's name goes. Pure:
 * ports in, flow-space boxes out, so the plate, the cables and the details
 * panel all read the same layout. */

import { GLYPH_SIZE, type PortKind } from '../ports';
import type { InletView, PortView } from './contract';
import type { Facing } from './elevation';
import { RACK_INNER_PX, U_PX } from './geometry';
import { portKindFor } from './portGlyph';

const PAD_X = 4;
const PAD_Y = 1.5;
const GROUP_GAP = 6;
const CELL_GAP = 1.5;
const MAX_SCALE = 0.75;
/** Rough width of one bold 9px character. */
const NAME_CHAR_PX = 5.4;
const NAME_MIN_FREE = 28;
const BAND_PX = 11;

export interface PortBox {
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
  kind: PortKind;
  /** 0 top, 1 bottom, -1 a single port centred between the two rows. */
  row: number;
}

export type NameSpot =
  | { mode: 'inline'; x: number; y: number; w: number }
  | { mode: 'band'; x: number; y: number; w: number }
  | { mode: 'tab' };

export interface FaceplateLayout {
  boxes: PortBox[];
  byId: ReadonlyMap<string, PortBox>;
  /** Flow px per true glyph px. */
  scale: number;
  name: NameSpot;
}

function natural(a: string, b: string): number {
  return a.localeCompare(b, undefined, { numeric: true });
}

interface Cell {
  port: PortView;
  kind: PortKind;
  row: number;
  col: number;
  gap: boolean;
}

/** The order faces flow across a plate that shows the whole box (a free box, jot mode): as if
 * the box were unfolded with its front in the middle. */
const FACE_ORDER: Record<string, number> = { left: 0, front: 1, top: 2, right: 3, rear: 4 };

/** Ports with no catalogue position (typed by hand) are flowed: numbered, two
 * rows when there are more than twelve, one cluster per face and connector. */
function flowed(ports: PortView[], kinds: Map<string, PortKind>): Cell[] {
  const sorted = [...ports].sort((a, b) => natural(a.label, b.label));
  const rows = sorted.length > 12 ? 2 : 1;
  const groups = new Map<string, { face: number; kind: PortKind; members: PortView[] }>();
  for (const p of sorted) {
    const k = kinds.get(p.id)!;
    const key = `${p.face}|${k}`;
    const g = groups.get(key) ?? { face: FACE_ORDER[p.face] ?? 1, kind: k, members: [] };
    g.members.push(p);
    groups.set(key, g);
  }
  const cells: Cell[] = [];
  let col = 0;
  let first = true;
  const ordered = [...groups.values()].sort((a, b) => a.face - b.face || GLYPH_SIZE[a.kind].w - GLYPH_SIZE[b.kind].w);
  for (const { kind, members } of ordered) {
    members.forEach((port, i) => {
      cells.push({ port, kind, row: rows === 2 ? i % 2 : -1, col: col + Math.floor(i / rows), gap: !first && i === 0 });
    });
    col += Math.ceil(members.length / rows);
    first = false;
  }
  return cells;
}

function positioned(ports: PortView[], kinds: Map<string, PortKind>): Cell[] {
  return ports.map((port) => ({
    port,
    kind: kinds.get(port.id)!,
    row: port.rowKind === 'single' ? -1 : port.row,
    col: port.column,
    gap: port.gapBefore === true,
  }));
}

/** Each card's ports as their own flowed block, cards in the order their ports first appear
 * (the view lists them by label), each block starting a new group. */
function cardBlocks(ports: readonly PortView[], kinds: Map<string, PortKind>, startCol: number): Cell[] {
  const byCard = new Map<string, PortView[]>();
  for (const p of ports) {
    if (p.cardId == null) continue;
    const list = byCard.get(p.cardId) ?? [];
    list.push(p);
    byCard.set(p.cardId, list);
  }
  const out: Cell[] = [];
  let col = startCol;
  for (const members of byCard.values()) {
    const block = flowed(members, kinds);
    if (block.length === 0) continue;
    block.forEach((c, i) => out.push({ ...c, col: c.col + col, gap: i === 0 && col > 0 ? true : c.gap }));
    col += Math.max(...block.map((c) => c.col)) + 1;
  }
  return out;
}

/** The outline of each card's block on the plate: the box around its ports, for the bay frame. */
export function cardFrames(layout: FaceplateLayout, ports: readonly PortView[]): Array<{ cardId: string; x: number; y: number; w: number; h: number }> {
  const frames = new Map<string, { x0: number; y0: number; x1: number; y1: number }>();
  for (const p of ports) {
    if (p.cardId == null) continue;
    const b = layout.byId.get(p.id);
    if (!b) continue;
    const f = frames.get(p.cardId) ?? { x0: Infinity, y0: Infinity, x1: -Infinity, y1: -Infinity };
    frames.set(p.cardId, { x0: Math.min(f.x0, b.x), y0: Math.min(f.y0, b.y), x1: Math.max(f.x1, b.x + b.w), y1: Math.max(f.y1, b.y + b.h) });
  }
  return [...frames].map(([cardId, f]) => ({ cardId, x: f.x0 - 2, y: f.y0 - 2, w: f.x1 - f.x0 + 4, h: f.y1 - f.y0 + 4 }));
}

/** A plate coordinate's span: thousandths of the plate (schema 0.20, `PhysicalPort.plate_x`). */
export const PLATE_SPAN = 1000;

/** Top-left of a `w`×`h` port whose centre is stored at `plate`, kept wholly on a plate `plateH` tall. */
export function plateBoxAt(plate: { x: number; y: number }, w: number, h: number, plateH: number, plateW: number = RACK_INNER_PX): { x: number; y: number } {
  const cx = (plate.x / PLATE_SPAN) * plateW;
  const cy = (plate.y / PLATE_SPAN) * plateH;
  return { x: Math.max(0, Math.min(plateW - w, cx - w / 2)), y: Math.max(0, Math.min(plateH - h, cy - h / 2)) };
}

export function layoutFaceplate(ports: readonly PortView[], heightU: number, name: string): FaceplateLayout {
  const kinds = new Map<string, PortKind>();
  const drawable: PortView[] = [];
  for (const p of ports) {
    // A port typed by hand with no connector named is still a port: it draws as the plain glyph, so the face
    // shows every port the panel counts. A connector named but not recognised stays undrawn (absent as absent).
    const k = p.connector.trim() === '' ? 'generic' : portKindFor(p.connector);
    if (k == null) continue;
    kinds.set(p.id, k);
    drawable.push(p);
  }
  const plateH = heightU * U_PX;
  const nameW = name.length * NAME_CHAR_PX + 6;
  if (drawable.length === 0) {
    return { boxes: [], byId: new Map(), scale: 1, name: nameW <= RACK_INNER_PX - 2 * PAD_X ? { mode: 'inline', x: PAD_X, y: 0, w: RACK_INNER_PX - 2 * PAD_X } : { mode: 'tab' } };
  }
  // Schema 0.28: a card's ports are flowed in their own block after the fixed ports, one block
  // per card in slot order (`cardBlocks`), so a card reads as one bay on the plate.
  const fixed0 = drawable.filter((p) => p.cardId == null);
  const placed = fixed0.some((p) => p.row !== fixed0[0]!.row || p.column !== fixed0[0]!.column);
  const cells = [...(placed ? positioned(fixed0, kinds) : flowed(fixed0, kinds))];
  cells.push(...cardBlocks(drawable, kinds, cells.length > 0 ? Math.max(...cells.map((c) => c.col)) + 1 : 0));

  // One column slot per distinct column index, as wide as its widest glyph.
  const cols = [...new Set(cells.map((c) => c.col))].sort((a, b) => a - b);
  const colTrue = new Map<number, number>();
  const colGap = new Map<number, boolean>();
  for (const c of cells) {
    colTrue.set(c.col, Math.max(colTrue.get(c.col) ?? 0, GLYPH_SIZE[c.kind].w));
    if (c.gap) colGap.set(c.col, true);
  }
  const twoRows = cells.some((c) => c.row >= 0);
  const rowCount = twoRows ? 2 : 1;
  const maxTrueH = Math.max(...cells.map((c) => GLYPH_SIZE[c.kind].h));
  const trueW = cols.reduce((n, c) => n + colTrue.get(c)!, 0);
  const fixed = cols.length * CELL_GAP + [...colGap.values()].length * GROUP_GAP;
  const availW = RACK_INNER_PX - 2 * PAD_X;
  const availH = plateH - 2 * PAD_Y;
  const sH = (availH - (rowCount - 1) * CELL_GAP) / rowCount / maxTrueH;
  const sW = (availW - fixed) / trueW;
  const scale = Math.max(0.05, Math.min(sH, sW, MAX_SCALE));

  const colX = new Map<number, number>();
  let x = 0;
  for (const c of cols) {
    if (colGap.get(c)) x += GROUP_GAP;
    colX.set(c, x);
    x += colTrue.get(c)! * scale + CELL_GAP;
  }
  const blockW = x - CELL_GAP;
  const left = RACK_INNER_PX - PAD_X - blockW;
  const rowH = maxTrueH * scale;
  const blockH = rowCount * rowH + (rowCount - 1) * CELL_GAP;
  const top = (plateH - blockH) / 2;

  // Schema 0.20 and 0.43 (ADR-0101): a place is thousandths of the port's own face, and this plate is the
  // front, so only a front port sits where it was put; a port on another face flows with the rest.
  const sitsAt = (c: Cell) => (c.port.plate != null && c.port.rowKind === undefined && c.port.face === 'front' ? c.port.plate : null);
  // Placed glyphs are drawn no larger than leaves every pair of them apart, so a face drawn at scale
  // never shows its ports on top of one another.
  const placedCells = cells.filter((c) => sitsAt(c) !== null);
  let placedScale = scale;
  for (let i = 0; i < placedCells.length; i += 1) {
    for (let j = i + 1; j < placedCells.length; j += 1) {
      const a = placedCells[i]!;
      const b = placedCells[j]!;
      const pa = sitsAt(a)!;
      const pb = sitsAt(b)!;
      const dx = (Math.abs(pa.x - pb.x) / PLATE_SPAN) * RACK_INNER_PX;
      const dy = (Math.abs(pa.y - pb.y) / PLATE_SPAN) * plateH;
      const room = Math.max(dx / ((GLYPH_SIZE[a.kind].w + GLYPH_SIZE[b.kind].w) / 2), dy / ((GLYPH_SIZE[a.kind].h + GLYPH_SIZE[b.kind].h) / 2));
      placedScale = Math.min(placedScale, Math.max(0.05, room * 0.92));
    }
  }

  const boxes: PortBox[] = cells.map((c) => {
    const size = GLYPH_SIZE[c.kind];
    const at0 = sitsAt(c);
    const w = size.w * (at0 ? placedScale : scale);
    const h = size.h * (at0 ? placedScale : scale);
    const slotW = colTrue.get(c.col)! * scale;
    const rowTop = c.row === 1 ? top + rowH + CELL_GAP : top;
    const slotH = c.row === -1 ? blockH : rowH;
    // Schema 0.20: a hand-typed port someone dragged sits where they put it, kept on the plate.
    if (at0) {
      const at = plateBoxAt(at0, w, h, plateH);
      return { id: c.port.id, x: at.x, y: at.y, w, h, kind: c.kind, row: c.row };
    }
    return { id: c.port.id, x: left + colX.get(c.col)! + (slotW - w) / 2, y: (c.row === -1 ? top : rowTop) + (slotH - h) / 2, w, h, kind: c.kind, row: c.row };
  });

  const placedAny = placedCells.length > 0;
  const leftmost = placedAny ? Math.min(...boxes.map((b) => b.x)) : left;
  const topmost = placedAny ? Math.min(...boxes.map((b) => b.y)) : top;
  let spot: NameSpot = { mode: 'tab' };
  const free = leftmost - PAD_X - 4;
  if (nameW <= free && free >= NAME_MIN_FREE) spot = { mode: 'inline', x: PAD_X, y: 0, w: free };
  else if (topmost >= BAND_PX) spot = { mode: 'band', x: PAD_X, y: 0, w: availW };
  return { boxes, byId: new Map(boxes.map((b) => [b.id, b])), scale, name: spot };
}

const layoutCache = new WeakMap<readonly PortView[], Map<string, FaceplateLayout>>();

/** `layoutFaceplate`, remembered per ports array and height so a cable end
 * and the plate itself share one result. */
export function faceplateLayoutFor(ports: readonly PortView[], heightU: number, name: string): FaceplateLayout {
  let byKey = layoutCache.get(ports);
  if (byKey == null) layoutCache.set(ports, (byKey = new Map()));
  const key = `${heightU}|${name.length}`;
  let layout = byKey.get(key);
  if (layout == null) byKey.set(key, (layout = layoutFaceplate(ports, heightU, name)));
  return layout;
}

const CONNECTOR_NAMES: Record<string, string> = {
  rj45: 'RJ45',
  sfp: 'SFP',
  sfp_plus: 'SFP+',
  sfp28: 'SFP28',
  qsfp: 'QSFP',
  qsfp28: 'QSFP28',
  lc: 'LC',
  sc: 'SC',
  c13: 'C13',
  c14: 'C14',
  usb: 'USB',
};

/** What a port whose connector was never said shows (a pasted BIG-IP's `1.1`: the schema's connector is 0..1). */
export const UNKNOWN_CONNECTOR = 'connector not known';

export function connectorName(connector: string): string {
  const key = connector.trim().toLowerCase().replace('+', '_plus');
  if (key === '') return UNKNOWN_CONNECTOR;
  return CONNECTOR_NAMES[key] ?? connector.toUpperCase();
}

const ORDINALS = ['1st', '2nd', '3rd'];
function ordinal(n: number): string {
  return ORDINALS[n - 1] ?? `${n}th`;
}

/** "top row, 4th from left" — where one port sits on the plate. */
export function portWhere(layout: FaceplateLayout, portId: string): string | null {
  const box = layout.byId.get(portId);
  if (box == null) return null;
  const sameRow = layout.boxes.filter((b) => b.row === box.row).sort((a, b) => a.x - b.x);
  const place = box.row === 0 ? 'top row' : box.row === 1 ? 'bottom row' : layout.boxes.some((b) => b.row >= 0) ? 'between the rows' : '';
  const nth = `${ordinal(sameRow.findIndex((b) => b.id === portId) + 1)} from left`;
  return place === '' ? nth : `${place}, ${nth}`;
}

/** What a port says of itself, as its name for a screen reader and as its tip: "Port 7 · RJ45 · top row, 4th from
 * left · cabled". `where` is null for a port drawn in a plain row, on a wall or a shelf, which has no place on a
 * plate. An inlet goes by its slot, and says when no supply is fitted. */
export function portSays(port: PortView, where: string | null, inlet: InletView | null): string {
  const state = port.cable != null ? 'cabled' : 'free';
  const label = inlet != null ? inlet.slot || inlet.label : port.label ? `Port ${port.label}` : 'Port';
  const optic = port.optic ? `optic ${port.optic.type ?? port.optic.part ?? 'fitted'}` : port.optic === null ? 'empty cage' : '';
  return [label, connectorName(port.connector), where, optic, inlet != null && !inlet.fitted ? 'not fitted' : state].filter(Boolean).join(' · ');
}

/** The unit's ports in words, one line per group: "24 × RJ45, ports 1–24, two rows". */
export function describePorts(ports: readonly PortView[], layout: FaceplateLayout): string[] {
  const groups = new Map<string, PortView[]>();
  for (const p of ports) {
    const kind = p.role === 'management' || p.role === 'console' ? p.role : p.uplink ? 'uplink' : 'access';
    const key = `${p.face}|${connectorName(p.connector)}|${kind}`;
    groups.set(key, [...(groups.get(key) ?? []), p]);
  }
  const lines: string[] = [];
  for (const [key, members] of groups) {
    const [face, conn, kind] = key.split('|') as [string, string, string];
    const labels = members.map((m) => m.label).sort(natural);
    const named = kind === 'management' || kind === 'console';
    let line = named ? `${conn} ${kind}` : `${members.length} × ${conn}`;
    if (named && members.length > 1) line = `${members.length} × ${line}`;
    if (!named || labels[0] !== '') {
      line += labels.length === 1 ? `, ${labels[0]}` : `, ports ${labels[0]}–${labels[labels.length - 1]}`;
    }
    const boxes = members.map((m) => layout.byId.get(m.id)).filter((b): b is PortBox => b != null);
    if (boxes.some((b) => b.row === 0) && boxes.some((b) => b.row === 1)) line += ', two rows';
    if (kind === 'uplink') line += ', uplinks';
    if (boxes.length > 0 && layout.boxes.length > 0) {
      const lo = Math.min(...layout.boxes.map((b) => b.x));
      const hi = Math.max(...layout.boxes.map((b) => b.x + b.w));
      const at = (boxes.reduce((n, b) => n + b.x + b.w / 2, 0) / boxes.length - lo) / Math.max(1, hi - lo);
      if (members.length < ports.length) line += at > 0.75 ? ', on the right' : at < 0.25 ? ', on the left' : '';
    }
    if (face === 'rear') line += ', on the rear';
    else if (face === 'left' || face === 'right') line += `, on the ${face} side`;
    else if (face === 'top') line += ', on top';
    lines.push(line);
  }
  return lines;
}

/** An inlet laid out like a port, after the faceplate's own ports, at the
 * plate's trailing edge (ADR-0050 §1: "an inlet strip at the plate's end"). */
function inletAsPort(inlet: InletView, index: number): PortView {
  return {
    ...inlet,
    rowKind: inlet.position?.row ?? 'single',
    row: inlet.position?.row === 'bottom' ? 1 : 0,
    column: 1000 + (inlet.position?.column ?? index),
    gapBefore: index === 0,
    connector: inlet.connector || 'c14',
  };
}

const itemsCache = new WeakMap<readonly PortView[], WeakMap<readonly InletView[], PortView[]>>();

/** What the plate lays out: its ports, plus the inlets in the rear elevation.
 * The same array every call for the same inputs. */
export function plateItems(ports: readonly PortView[], inlets: readonly InletView[], elevation: Facing): readonly PortView[] {
  if (elevation !== 'rear' || inlets.length === 0) return ports;
  let byInlets = itemsCache.get(ports);
  if (byInlets == null) itemsCache.set(ports, (byInlets = new WeakMap()));
  let items = byInlets.get(inlets);
  if (items == null) byInlets.set(inlets, (items = [...ports, ...inlets.map(inletAsPort)]));
  return items;
}
