// The organisation's drawn models on the server (d62, ADR-0101; migration 0240): every version of
// every model, sealed under the organisation content key. Bodies are canonical JSON, as every
// organisation route takes (`fieldDefinitions.ts`'s `body`). Whatever comes back is read
// defensively: a drawing that does not parse is dropped, never trusted.

import { PORT_FACE_VALUES, type PortFace } from '../document/compat';
import { isMarkShape, type Drawing, type DrawnFace, type DrawnMark, type DrawnPort } from '../document/faceMarks';
import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

export interface ModelVersion {
  id: string;
  version: number;
  createdBy: string;
  /** Seconds since 1970. */
  createdAt: number;
  drawing: Drawing;
  /** The Steward who vouched for this version; null while it is unvouched. */
  signedBy: string | null;
}

export interface ModelList {
  /** May the caller sign versions (a Steward of the organisation)? */
  steward: boolean;
  versions: ModelVersion[];
}

const base = (organisationId: string): string => `/organisations/${encodeURIComponent(organisationId)}/drawn-models`;

function parse(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error('malformed drawn-model response: body is not JSON');
  }
}

const isNum = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v);
const optStr = (v: unknown): string | undefined => (typeof v === 'string' ? v : undefined);

function parsePort(raw: unknown): DrawnPort | null {
  const o = (raw ?? {}) as Record<string, unknown>;
  if (typeof o.label !== 'string' || typeof o.connector !== 'string' || !isNum(o.x_mm) || !isNum(o.y_mm)) return null;
  const p: DrawnPort = { label: o.label, connector: o.connector, x_mm: o.x_mm, y_mm: o.y_mm };
  if (typeof o.service === 'string') p.service = o.service;
  return p;
}

function parseMark(raw: unknown): DrawnMark | null {
  const o = (raw ?? {}) as Record<string, unknown>;
  if (typeof o.shape !== 'string' || !isMarkShape(o.shape) || !isNum(o.x_mm) || !isNum(o.y_mm)) return null;
  const m: DrawnMark = { shape: o.shape, x_mm: o.x_mm, y_mm: o.y_mm };
  if (isNum(o.w_mm)) m.w_mm = o.w_mm;
  if (isNum(o.h_mm)) m.h_mm = o.h_mm;
  if (typeof o.points === 'string') m.points = o.points;
  if (typeof o.text === 'string') m.text = o.text;
  return m;
}

/** A drawing as the server keeps it, or null when it is not one. */
export function parseDrawing(raw: unknown): Drawing | null {
  const o = (raw ?? {}) as Record<string, unknown>;
  if (typeof o.name !== 'string' || (o.kind !== 'rack' && o.kind !== 'free')) return null;
  const facesRaw = (o.faces ?? {}) as Record<string, unknown>;
  const faces: Partial<Record<PortFace, DrawnFace>> = {};
  for (const f of PORT_FACE_VALUES) {
    const face = facesRaw[f] as Record<string, unknown> | undefined;
    if (face === undefined) continue;
    const ports = Array.isArray(face.ports) ? face.ports.map(parsePort) : [];
    const marks = Array.isArray(face.marks) ? face.marks.map(parseMark) : [];
    if (ports.includes(null) || marks.includes(null)) return null;
    faces[f] = { ports: ports as DrawnPort[], marks: marks as DrawnMark[] };
  }
  const d: Drawing = { name: o.name, kind: o.kind, faces };
  if (isNum(o.height_u)) d.height_u = o.height_u;
  for (const k of ['vendor', 'cite', 'read_on', 'note'] as const) {
    const v = optStr(o[k]);
    if (v !== undefined) d[k] = v;
  }
  return d;
}

function parseVersion(raw: unknown): ModelVersion | null {
  const o = (raw ?? {}) as Record<string, unknown>;
  const drawing = parseDrawing(o.drawing);
  if (typeof o.id !== 'string' || !isNum(o.version) || drawing === null) return null;
  return {
    id: o.id,
    version: o.version,
    createdBy: typeof o.createdBy === 'string' ? o.createdBy : '',
    createdAt: isNum(o.createdAt) ? o.createdAt : 0,
    drawing,
    signedBy: typeof o.signedBy === 'string' ? o.signedBy : null,
  };
}

export async function fetchModels(organisationId: string): Promise<ModelList> {
  const o = (parse(await signedFetch('GET', base(organisationId))) ?? {}) as Record<string, unknown>;
  if (!Array.isArray(o.versions)) throw new Error('malformed drawn-model list');
  return {
    steward: o.steward === true,
    versions: o.versions.map(parseVersion).filter((v): v is ModelVersion => v !== null),
  };
}

/** Saves a drawing: a new model, or with `model` the next version after `base`. A newer version on
 * the server answers 409, which `signedFetch` throws as a refusal for the caller to show. */
export async function saveModel(organisationId: string, drawing: Drawing, next?: { model: string; base: number }): Promise<ModelVersion> {
  const sent: Record<string, unknown> = { drawing };
  if (next) {
    sent.model = next.model;
    sent.base = next.base;
  }
  const v = parseVersion(parse(await signedFetch('POST', base(organisationId), body(sent))));
  if (v === null) throw new Error('malformed drawn model in the response');
  return v;
}

export async function signModel(organisationId: string, model: string, version: number): Promise<void> {
  await signedFetch('POST', `${base(organisationId)}/${encodeURIComponent(model)}/versions/${version}/sign`);
}

/** Every model's newest version, and each version by model, for the catalogue and the update banner. */
export function byModel(versions: readonly ModelVersion[]): Map<string, ModelVersion[]> {
  const out = new Map<string, ModelVersion[]>();
  for (const v of versions) {
    const list = out.get(v.id) ?? [];
    list.push(v);
    out.set(v.id, list);
  }
  for (const list of out.values()) list.sort((a, b) => a.version - b.version);
  return out;
}
