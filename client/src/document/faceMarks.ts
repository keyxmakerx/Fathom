// Drawn faces (d62, ADR-0101; schema 0.43): what is drawn on a box's face besides its ports, the
// face's size in millimetres, and a box's whole drawing as the organisation's catalogue keeps it.
// Pure, one batch per command, so one undo step each. Ports stay `PhysicalPort`s with their face
// and plate place (`plate.ts`): the drawing adds a face and a place per port, never a second record.

import { sketchPortRemoval } from './commands';
import { PORT_CONNECTOR_VALUES, PORT_FACE_VALUES, PORT_SERVICE_VALUES, isPortFace, type PortFace } from './compat';
import { FieldValueError } from './edit';
import { addEdge, addNode, begin, clearNodeField, finish, setNodeField, tombstone, type Build } from './freeform';
import {
  UnknownReferenceError,
  asNumber,
  asString,
  edgesIn,
  edgesOut,
  fieldValue,
  findNode,
  identifier,
  readPhysicalPortFields,
  text,
  token,
  uint,
  type Document,
  type FieldEntry,
  type GraphNode,
} from './model';
import { PLATE_SPAN, clampPlate, requireSketchChassis } from './plate';

interface Actor {
  actor?: string;
  now?: number;
}

/** `FaceMark.shape`, verbatim. */
export const MARK_SHAPES = ['rect', 'rounded', 'line', 'polyline', 'light', 'fan', 'label', 'psu_bay', 'card_bay', 'drive_bay'] as const;
export type MarkShape = (typeof MARK_SHAPES)[number];
/** The shapes a box that is not a plate is drawn with; they also set a free-standing face's size. */
export const OUTLINE_SHAPES: readonly MarkShape[] = ['rect', 'rounded', 'line', 'polyline'];
/** The bays: a place that takes a part and can stand empty. */
export const BAY_SHAPES: readonly MarkShape[] = ['psu_bay', 'card_bay', 'drive_bay'];

export function isMarkShape(s: string): s is MarkShape {
  return (MARK_SHAPES as readonly string[]).includes(s);
}

/** No face is larger than this (the server's own limit). */
export const MAX_MM = 5000;
/** Corners in a polyline after its first (the server's own limit). */
export const MAX_POINTS = 64;

export interface Pt {
  x: number;
  y: number;
}

export interface FaceMarkView {
  id: string;
  face: PortFace;
  shape: MarkShape;
  /** Millimetres from the face's top-left. A line's first end. */
  x: number;
  y: number;
  /** A line's second end is (x + w, y + h). Null for a status light. */
  w: number | null;
  h: number | null;
  /** A polyline's corners after the first. */
  points: Pt[];
  text: string | null;
}

export function pointsText(points: readonly Pt[]): string {
  return points.map((p) => `${Math.round(p.x)},${Math.round(p.y)}`).join(' ');
}

/** Reads `FaceMark.points`; anything malformed reads as no corners, never trusted. */
export function parsePoints(raw: string | undefined): Pt[] {
  if (raw === undefined || raw === '') return [];
  const out: Pt[] = [];
  for (const pair of raw.split(' ')) {
    const m = /^(\d{1,4}),(\d{1,4})$/.exec(pair);
    if (!m) return [];
    out.push({ x: Number(m[1]), y: Number(m[2]) });
  }
  return out.length <= MAX_POINTS ? out : [];
}

export function readFaceMark(node: GraphNode): FaceMarkView | undefined {
  const f = node.fields;
  const face = asString(fieldValue(f, 'FaceMark.face'));
  const shape = asString(fieldValue(f, 'FaceMark.shape'));
  const x = asNumber(fieldValue(f, 'FaceMark.x_mm'));
  const y = asNumber(fieldValue(f, 'FaceMark.y_mm'));
  if (face === undefined || !isPortFace(face) || shape === undefined || !isMarkShape(shape) || x === undefined || y === undefined) return undefined;
  return {
    id: node.id,
    face,
    shape,
    x,
    y,
    w: asNumber(fieldValue(f, 'FaceMark.w_mm')) ?? null,
    h: asNumber(fieldValue(f, 'FaceMark.h_mm')) ?? null,
    points: parsePoints(asString(fieldValue(f, 'FaceMark.points'))),
    text: asString(fieldValue(f, 'FaceMark.text')) ?? null,
  };
}

/** Every live mark on a box, in the order they were drawn. */
export function marksOf(doc: Document, chassisId: string): FaceMarkView[] {
  return edgesOut(doc, chassisId, 'HasMark')
    .filter((e) => e.absentSince === undefined)
    .map((e) => findNode(doc, e.to))
    .filter((n): n is GraphNode => n !== undefined && n.absentSince === undefined)
    .map(readFaceMark)
    .filter((m): m is FaceMarkView => m !== undefined);
}

/** Which drawn model a box was placed from, and which version; null for a box nobody saved. */
export function drawnModelOf(node: GraphNode | undefined): { id: string; version: number } | null {
  if (!node) return null;
  const id = asString(fieldValue(node.fields, 'Chassis.drawn_model'));
  const version = asNumber(fieldValue(node.fields, 'Chassis.drawn_version'));
  return id !== undefined && version !== undefined ? { id, version } : null;
}

// ---------------------------------------------------------------------------
// Geometry

/** A rack's width across the ears, EIA-310: 19 inches. */
export const RACK_WIDTH_MM = 482.6;
/** One rack unit, EIA-310: 1.75 inches. */
export const U_MM = 44.45;

export type BoxKind = 'rack' | 'free';

/** A free-standing face nobody has outlined yet starts this size. */
export function defaultFaceMm(face: PortFace): { w: number; h: number } {
  if (face === 'left' || face === 'right') return { w: 300, h: 450 };
  if (face === 'top') return { w: 210, h: 300 };
  return { w: 210, h: 450 };
}

/** The far corner of a mark, for a face's size and for snapping. */
export function markBounds(m: Pick<FaceMarkView, 'shape' | 'x' | 'y' | 'w' | 'h' | 'points'>): { x: number; y: number; w: number; h: number } {
  if (m.shape === 'polyline') {
    const xs = [m.x, ...m.points.map((p) => p.x)];
    const ys = [m.y, ...m.points.map((p) => p.y)];
    const x0 = Math.min(...xs);
    const y0 = Math.min(...ys);
    return { x: x0, y: y0, w: Math.max(...xs) - x0, h: Math.max(...ys) - y0 };
  }
  if (m.shape === 'line') {
    const x1 = m.x + (m.w ?? 0);
    const y1 = m.y + (m.h ?? 0);
    return { x: Math.min(m.x, x1), y: Math.min(m.y, y1), w: Math.abs(m.w ?? 0), h: Math.abs(m.h ?? 0) };
  }
  const d = defaultMarkSize(m.shape);
  return { x: m.x, y: m.y, w: m.w ?? d.w, h: m.h ?? d.h };
}

/** The size a mark is dropped at, in millimetres. A status light is a dot. */
export function defaultMarkSize(shape: MarkShape): { w: number; h: number } {
  switch (shape) {
    case 'light':
      return { w: 3, h: 3 };
    case 'fan':
      return { w: 40, h: 40 };
    case 'label':
      return { w: 30, h: 6 };
    case 'psu_bay':
      return { w: 50, h: 40 };
    case 'card_bay':
      return { w: 120, h: 20 };
    case 'drive_bay':
      return { w: 100, h: 26 };
    case 'line':
      return { w: 60, h: 0 };
    default:
      return { w: 100, h: 60 };
  }
}

/** One face's size: rack gear is a rack's width and its U; a free-standing face is as large as
 * its outline, or the starting size until it has one. */
export function faceSizeMm(kind: BoxKind, heightU: number, face: PortFace, marks: readonly Pick<FaceMarkView, 'face' | 'shape' | 'x' | 'y' | 'w' | 'h' | 'points'>[]): { w: number; h: number } {
  if (kind === 'rack') return { w: RACK_WIDTH_MM, h: Math.max(1, heightU) * U_MM };
  const outline = marks.filter((m) => m.face === face && OUTLINE_SHAPES.includes(m.shape));
  if (outline.length === 0) return defaultFaceMm(face);
  let w = 0;
  let h = 0;
  for (const m of outline) {
    const b = markBounds(m);
    w = Math.max(w, b.x + b.w);
    h = Math.max(h, b.y + b.h);
  }
  return { w: Math.max(10, Math.min(MAX_MM, w)), h: Math.max(10, Math.min(MAX_MM, h)) };
}

/** What a connector takes up on a face, in millimetres: roughly the cage or jack opening. */
export function connectorMm(connector: string): { w: number; h: number } {
  switch (connector) {
    case 'rj45':
      return { w: 14, h: 13 };
    case 'sfp':
    case 'sfp_plus':
    case 'sfp28':
      return { w: 14, h: 9 };
    case 'qsfp':
    case 'qsfp28':
      return { w: 19, h: 9 };
    case 'lc':
    case 'sc':
      return { w: 13, h: 10 };
    case 'usb':
      return { w: 13, h: 6 };
    case 'c13':
    case 'c14':
    case 'nema515r':
    case 'nema515p':
      return { w: 27, h: 20 };
    default:
      return { w: 12, h: 12 };
  }
}

export function mmToPlate(c: Pt, size: { w: number; h: number }): Pt {
  return { x: clampPlate((c.x / size.w) * PLATE_SPAN), y: clampPlate((c.y / size.h) * PLATE_SPAN) };
}

export function plateToMm(p: Pt, size: { w: number; h: number }): Pt {
  return { x: (p.x / PLATE_SPAN) * size.w, y: (p.y / PLATE_SPAN) * size.h };
}

// ---------------------------------------------------------------------------
// Commands

export interface NewMark {
  face: PortFace;
  shape: MarkShape;
  x: number;
  y: number;
  w?: number;
  h?: number;
  points?: Pt[];
  text?: string;
}

const mmValue = (n: number) => uint(Math.max(0, Math.min(MAX_MM, Math.round(n))), 32);

function markFields(m: NewMark): Record<string, FieldEntry['value']> {
  if (!isMarkShape(m.shape)) throw new FieldValueError('FaceMark.shape', m.shape, `is not one of: ${MARK_SHAPES.join(', ')}`);
  if (!isPortFace(m.face)) throw new FieldValueError('FaceMark.face', m.face, `is not one of: ${PORT_FACE_VALUES.join(', ')}`);
  const fields: Record<string, FieldEntry['value']> = {
    'FaceMark.face': token(m.face),
    'FaceMark.shape': token(m.shape),
    'FaceMark.x_mm': mmValue(m.x),
    'FaceMark.y_mm': mmValue(m.y),
  };
  if (m.w !== undefined) fields['FaceMark.w_mm'] = mmValue(m.w);
  if (m.h !== undefined) fields['FaceMark.h_mm'] = mmValue(m.h);
  if (m.points !== undefined && m.points.length > 0) {
    if (m.shape !== 'polyline' || m.points.length > MAX_POINTS) throw new FieldValueError('FaceMark.points', String(m.points.length), `is at most ${MAX_POINTS} corners, on a polyline`);
    fields['FaceMark.points'] = text(pointsText(m.points.map((p) => ({ x: Math.max(0, Math.min(MAX_MM, p.x)), y: Math.max(0, Math.min(MAX_MM, p.y)) }))));
  }
  const t = m.text?.trim();
  if (t) fields['FaceMark.text'] = text(t.slice(0, 64));
  return fields;
}

function addMarksInto(b: Build, chassisId: string, marks: readonly NewMark[]): string[] {
  return marks.map((m) => {
    const id = addNode(b, 'FaceMark', markFields(m));
    addEdge(b, 'HasMark', chassisId, id);
    return id;
  });
}

function requireMark(doc: Document, chassisId: string, markId: string): void {
  const on = edgesIn(doc, markId, 'HasMark').some((e) => e.from === chassisId && e.absentSince === undefined);
  if (!on) throw new UnknownReferenceError(markId, 'a mark on this box');
}

/** Draws marks on a hand-typed box, one undo step. */
export function addMarks(doc: Document, chassisId: string, marks: readonly NewMark[], opts?: Actor): Document {
  requireSketchChassis(doc, chassisId);
  const b = begin(doc, opts);
  addMarksInto(b, chassisId, marks);
  return finish(b, marks.length === 1 ? `draw ${marks[0]!.shape.replace('_', ' ')}` : `draw ${marks.length} marks`);
}

export interface MarkPlace {
  id: string;
  x: number;
  y: number;
  w?: number;
  h?: number;
  points?: Pt[];
}

/** Moves or resizes marks, one undo step. */
export function placeMarks(doc: Document, chassisId: string, places: readonly MarkPlace[], opts?: Actor): Document {
  requireSketchChassis(doc, chassisId);
  const b = begin(doc, opts);
  for (const p of places) {
    requireMark(doc, chassisId, p.id);
    const was = readFaceMark(findNode(b.doc, p.id)!)!;
    if (was.x !== Math.round(p.x)) setNodeField(b, p.id, 'FaceMark.x_mm', mmValue(p.x));
    if (was.y !== Math.round(p.y)) setNodeField(b, p.id, 'FaceMark.y_mm', mmValue(p.y));
    if (p.w !== undefined && was.w !== Math.round(p.w)) setNodeField(b, p.id, 'FaceMark.w_mm', mmValue(p.w));
    if (p.h !== undefined && was.h !== Math.round(p.h)) setNodeField(b, p.id, 'FaceMark.h_mm', mmValue(p.h));
    if (p.points !== undefined && was.shape === 'polyline') setNodeField(b, p.id, 'FaceMark.points', text(pointsText(p.points)));
  }
  return finish(b, places.length === 1 ? 'move mark' : 'move marks');
}

/** A label's words or a bay's slot name; empty takes it off. */
export function setMarkText(doc: Document, chassisId: string, markId: string, words: string, opts?: Actor): Document {
  requireSketchChassis(doc, chassisId);
  requireMark(doc, chassisId, markId);
  const b = begin(doc, opts);
  const t = words.trim().slice(0, 64);
  if (t === '') clearNodeField(b, markId, 'FaceMark.text');
  else setNodeField(b, markId, 'FaceMark.text', text(t));
  return finish(b, 'name mark');
}

function dropMarksInto(b: Build, chassisId: string, ids: readonly string[]): void {
  const edges = new Set<string>();
  for (const id of ids) {
    for (const e of edgesIn(b.doc, id, 'HasMark')) if (e.from === chassisId && e.absentSince === undefined) edges.add(e.id);
  }
  tombstone(b, new Set(ids), edges);
}

/** Takes marks off a box, one undo step. A bay with a part in it keeps the part: the part's own
 * slot name still says where it sits. */
export function removeMarks(doc: Document, chassisId: string, ids: readonly string[], opts?: Actor): Document {
  requireSketchChassis(doc, chassisId);
  for (const id of ids) requireMark(doc, chassisId, id);
  const b = begin(doc, opts);
  dropMarksInto(b, chassisId, ids);
  return finish(b, ids.length === 1 ? 'remove mark' : 'remove marks');
}

// ---------------------------------------------------------------------------
// A drawing as the organisation's catalogue keeps it (`drawn_models.rs`'s `clean_drawing`)

export interface DrawnPort {
  label: string;
  connector: string;
  service?: string;
  /** The port's centre, millimetres from the face's top-left. */
  x_mm: number;
  y_mm: number;
}

export interface DrawnMark {
  shape: MarkShape;
  x_mm: number;
  y_mm: number;
  w_mm?: number;
  h_mm?: number;
  points?: string;
  text?: string;
}

export interface DrawnFace {
  ports: DrawnPort[];
  marks: DrawnMark[];
}

export interface Drawing {
  name: string;
  vendor?: string;
  kind: BoxKind;
  height_u?: number;
  faces: Partial<Record<PortFace, DrawnFace>>;
  cite?: string;
  read_on?: string;
  note?: string;
}

export interface BoxShape {
  kind: BoxKind;
  heightU: number;
}

interface PortOnBox {
  id: string;
  label: string;
  connector: string;
  service: string | null;
  face: PortFace;
  plate: Pt | null;
  cabled: boolean;
}

function livePorts(doc: Document, chassisId: string): PortOnBox[] {
  return edgesOut(doc, chassisId, 'HasPort')
    .filter((e) => e.absentSince === undefined)
    .map((e) => findNode(doc, e.to))
    .filter((n): n is GraphNode => n !== undefined && n.absentSince === undefined)
    .map((n) => {
      const f = readPhysicalPortFields(n);
      const face = f.face !== undefined && isPortFace(f.face) ? f.face : 'front';
      return {
        id: n.id,
        label: f.label ?? '',
        connector: f.connector ?? 'other',
        service: f.service ?? null,
        face,
        plate: f.plateX !== undefined && f.plateY !== undefined ? { x: f.plateX, y: f.plateY } : null,
        cabled: edgesIn(doc, n.id, 'Terminates').some((t) => t.absentSince === undefined),
      };
    });
}

function faceSizesOf(shape: BoxShape, marks: readonly Pick<FaceMarkView, 'face' | 'shape' | 'x' | 'y' | 'w' | 'h' | 'points'>[]): Record<PortFace, { w: number; h: number }> {
  return Object.fromEntries(PORT_FACE_VALUES.map((f) => [f, faceSizeMm(shape.kind, shape.heightU, f, marks)])) as Record<PortFace, { w: number; h: number }>;
}

/** Where a port with no plate place sits on its face: along the middle, left to right in turn. */
export function flowedPortMm(index: number, connector: string, size: { w: number; h: number }): Pt {
  const fp = connectorMm(connector);
  return { x: Math.min(size.w - fp.w / 2, 20 + index * (fp.w + 4) + fp.w / 2), y: size.h / 2 };
}

/** A box's whole drawing, to save as a model: every face's ports (centre in millimetres) and marks. */
export function captureDrawing(doc: Document, chassisId: string, shape: BoxShape, meta: Pick<Drawing, 'name' | 'vendor' | 'cite' | 'read_on' | 'note'>): Drawing {
  const marks = marksOf(doc, chassisId);
  const sizes = faceSizesOf(shape, marks);
  const faces: Partial<Record<PortFace, DrawnFace>> = {};
  const face = (f: PortFace) => (faces[f] ??= { ports: [], marks: [] });
  const unplaced = new Map<PortFace, number>();
  const byLabel = (x: PortOnBox, y: PortOnBox) => x.label.localeCompare(y.label, undefined, { numeric: true });
  for (const p of livePorts(doc, chassisId).sort(byLabel)) {
    if (shape.kind === 'rack' && p.face !== 'front' && p.face !== 'rear') continue;
    let at: Pt;
    if (p.plate) at = plateToMm(p.plate, sizes[p.face]);
    else {
      const i = unplaced.get(p.face) ?? 0;
      unplaced.set(p.face, i + 1);
      at = flowedPortMm(i, p.connector, sizes[p.face]);
    }
    const port: DrawnPort = { label: p.label, connector: p.connector, x_mm: Math.round(at.x), y_mm: Math.round(at.y) };
    if (p.service !== null) port.service = p.service;
    face(p.face).ports.push(port);
  }
  for (const m of marks) {
    if (shape.kind === 'rack' && m.face !== 'front' && m.face !== 'rear') continue;
    const mark: DrawnMark = { shape: m.shape, x_mm: m.x, y_mm: m.y };
    if (m.w !== null) mark.w_mm = m.w;
    if (m.h !== null) mark.h_mm = m.h;
    if (m.points.length > 0) mark.points = pointsText(m.points);
    if (m.text !== null) mark.text = m.text;
    face(m.face).marks.push(mark);
  }
  const d: Drawing = { name: meta.name.trim(), kind: shape.kind, faces };
  if (shape.kind === 'rack') d.height_u = Math.max(1, shape.heightU);
  for (const k of ['vendor', 'cite', 'read_on', 'note'] as const) {
    const v = meta[k]?.trim();
    if (v) d[k] = v;
  }
  return d;
}

function drawnMarks(d: Drawing): NewMark[] {
  const out: NewMark[] = [];
  for (const f of PORT_FACE_VALUES) {
    for (const m of d.faces[f]?.marks ?? []) {
      const mark: NewMark = { face: f, shape: m.shape, x: m.x_mm, y: m.y_mm };
      if (m.w_mm !== undefined) mark.w = m.w_mm;
      if (m.h_mm !== undefined) mark.h = m.h_mm;
      if (m.points !== undefined) mark.points = parsePoints(m.points);
      if (m.text !== undefined) mark.text = m.text;
      out.push(mark);
    }
  }
  return out;
}

function drawnSizes(d: Drawing): Record<PortFace, { w: number; h: number }> {
  const marks = drawnMarks(d).map((m) => ({ face: m.face, shape: m.shape, x: m.x, y: m.y, w: m.w ?? null, h: m.h ?? null, points: m.points ?? [] }));
  return faceSizesOf({ kind: d.kind, heightU: d.height_u ?? 1 }, marks);
}

export interface UpdatePlan {
  /** Ports on both, matched by face and label, whose place or connector the new drawing changes. */
  moved: string[];
  /** Ports only the new drawing has. */
  added: string[];
  /** Ports only the box has: named first, and the update waits for the person's choice. */
  removed: Array<{ portId: string; label: string; face: PortFace; cabled: boolean }>;
  marksBefore: number;
  marksAfter: number;
}

const portKey = (face: PortFace, label: string) => `${face}|${label}`;

/** What updating a box to `drawing` would change, without changing it ("See what changes"). */
export function planUpdate(doc: Document, chassisId: string, drawing: Drawing): UpdatePlan {
  const sizes = drawnSizes(drawing);
  const have = new Map(livePorts(doc, chassisId).map((p) => [portKey(p.face, p.label), p]));
  const want = new Set<string>();
  const moved: string[] = [];
  const added: string[] = [];
  for (const f of PORT_FACE_VALUES) {
    for (const p of drawing.faces[f]?.ports ?? []) {
      const key = portKey(f, p.label);
      want.add(key);
      const box = have.get(key);
      if (!box) added.push(p.label);
      else {
        const at = mmToPlate({ x: p.x_mm, y: p.y_mm }, sizes[f]);
        if (box.connector !== p.connector || box.plate === null || box.plate.x !== at.x || box.plate.y !== at.y) moved.push(p.label);
      }
    }
  }
  const removed = [...have.entries()].filter(([k]) => !want.has(k)).map(([, p]) => ({ portId: p.id, label: p.label, face: p.face, cabled: p.cabled }));
  const marksAfter = PORT_FACE_VALUES.reduce((n, f) => n + (drawing.faces[f]?.marks.length ?? 0), 0);
  return { moved, added, removed, marksBefore: marksOf(doc, chassisId).length, marksAfter };
}

export function planIsEmpty(p: UpdatePlan): boolean {
  return p.moved.length === 0 && p.added.length === 0 && p.removed.length === 0 && p.marksBefore === 0 && p.marksAfter === 0;
}

/** Refused when the update would take ports away and the person has not said whether to. */
export class UpdateNeedsChoiceError extends Error {
  readonly removed: UpdatePlan['removed'];
  constructor(removed: UpdatePlan['removed']) {
    super(`the new drawing has no ${removed.map((r) => r.label).join(', ')}; choose whether to keep or remove ${removed.length === 1 ? 'it' : 'them'}`);
    this.name = 'UpdateNeedsChoiceError';
    this.removed = removed;
  }
}

/**
 * Puts `drawing` (version `ref.version` of model `ref.id`) on a hand-typed box, one undo step. A port
 * on both, matched by face and label, is the same port: it moves and keeps its cable. A port only
 * the drawing has is added. A port only the box has stays unless `removeGone` says to remove it;
 * with ports to remove and no choice made (`removeGone` undefined) nothing is changed and
 * `UpdateNeedsChoiceError` names them. The marks are the drawing's.
 */
export function applyDrawing(doc: Document, chassisId: string, drawing: Drawing, ref: { id: string; version: number }, removeGone?: boolean, opts?: Actor): Document {
  requireSketchChassis(doc, chassisId);
  const plan = planUpdate(doc, chassisId, drawing);
  if (plan.removed.length > 0 && removeGone === undefined) throw new UpdateNeedsChoiceError(plan.removed);
  const sizes = drawnSizes(drawing);
  const have = new Map(livePorts(doc, chassisId).map((p) => [portKey(p.face, p.label), p]));
  const b = begin(doc, opts);
  for (const f of PORT_FACE_VALUES) {
    for (const p of drawing.faces[f]?.ports ?? []) {
      if (!(PORT_CONNECTOR_VALUES as readonly string[]).includes(p.connector)) throw new FieldValueError('PhysicalPort.connector', p.connector, `is not one of: ${PORT_CONNECTOR_VALUES.join(', ')}`);
      if (p.service !== undefined && !(PORT_SERVICE_VALUES as readonly string[]).includes(p.service)) throw new FieldValueError('PhysicalPort.service', p.service, `is not one of: ${PORT_SERVICE_VALUES.join(', ')}`);
      const at = mmToPlate({ x: p.x_mm, y: p.y_mm }, sizes[f]);
      const box = have.get(portKey(f, p.label));
      if (box) {
        if (box.connector !== p.connector) setNodeField(b, box.id, 'PhysicalPort.connector', token(p.connector));
        if (box.plate?.x !== at.x) setNodeField(b, box.id, 'PhysicalPort.plate_x', uint(at.x, 16));
        if (box.plate?.y !== at.y) setNodeField(b, box.id, 'PhysicalPort.plate_y', uint(at.y, 16));
        continue;
      }
      const fields: Record<string, FieldEntry['value']> = {
        'PhysicalPort.label': text(p.label),
        'PhysicalPort.connector': token(p.connector),
        'PhysicalPort.face': token(f),
        'PhysicalPort.plate_x': uint(at.x, 16),
        'PhysicalPort.plate_y': uint(at.y, 16),
      };
      if (p.service !== undefined) fields['PhysicalPort.service'] = token(p.service);
      const portId = addNode(b, 'PhysicalPort', fields);
      addEdge(b, 'HasPort', chassisId, portId);
    }
  }
  if (removeGone === true) {
    const nodes = new Set<string>();
    const edges = new Set<string>();
    for (const r of plan.removed) {
      const gone = sketchPortRemoval(b.doc, chassisId, r.portId);
      nodes.add(gone.node);
      gone.edges.forEach((e) => edges.add(e));
    }
    tombstone(b, nodes, edges);
  }
  dropMarksInto(
    b,
    chassisId,
    marksOf(b.doc, chassisId).map((m) => m.id),
  );
  addMarksInto(b, chassisId, drawnMarks(drawing));
  setNodeField(b, chassisId, 'Chassis.drawn_model', identifier(ref.id));
  setNodeField(b, chassisId, 'Chassis.drawn_version', uint(ref.version, 16));
  return finish(b, `drawing ${drawing.name}, version ${ref.version}`);
}

/** Records that a box's drawing was saved as `ref`, so the box is the model's first placed box. */
export function markDrawnAs(doc: Document, chassisId: string, ref: { id: string; version: number }, opts?: Actor): Document {
  requireSketchChassis(doc, chassisId);
  const b = begin(doc, opts);
  setNodeField(b, chassisId, 'Chassis.drawn_model', identifier(ref.id));
  setNodeField(b, chassisId, 'Chassis.drawn_version', uint(ref.version, 16));
  return finish(b, 'save drawing as a model');
}
