// Verify: counting what is there (ADR-0094). Anyone who can read a design starts a count over a room,
// a rack, a store or a site and adds scans to it; someone who can draw reviews a finished count and
// accepts or dismisses it. A count is its own server record, never part of the design: accepting is
// the caller's own edit, made elsewhere. The client matches each scan against the design and says
// which bucket it landed in; the server only checks shape. Bodies are canonical JSON.

import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

export const SCOPE_KINDS = ['room', 'rack', 'store', 'site'] as const;
export type ScopeKind = (typeof SCOPE_KINDS)[number];
export type CountState = 'open' | 'finished' | 'accepted' | 'dismissed';
/** found: in the scope and the records agree. elsewhere: the records put it elsewhere. unknown: not
 * in Fathom. repeat: already counted in this run. */
export const BUCKETS = ['found', 'elsewhere', 'unknown', 'repeat'] as const;
export type ScanBucket = (typeof BUCKETS)[number];

export interface ScanView {
  id: string;
  countId: string;
  bucket: ScanBucket;
  /** The node it matched, as `<kind>:<ULID>`; null exactly when nothing matched. */
  node: string | null;
  /** What the camera or the person read. Empty once the count was dismissed. */
  read: string;
  scannedBy: string;
  scannedByName: string;
  /** Milliseconds since the epoch. */
  createdAt: number;
}

export interface CountView {
  id: string;
  /** `room:`, `rack:` or `store:` and a ULID; for a site, its `premises:` node. */
  scope: string;
  scopeKind: ScopeKind;
  /** The optional typed note. Empty once the count was dismissed. */
  note: string;
  startedBy: string;
  startedByName: string;
  createdAt: number;
  state: CountState;
  finishedAt: number | null;
  decidedBy: string | null;
  decidedAt: number | null;
  version: number;
  scanCount: number;
  /** Present only on `fetchCount`. */
  scans?: ScanView[];
}

/** When a node was last found by an accepted count, and by whom. */
export interface VerifiedView {
  node: string;
  /** Milliseconds since the epoch. */
  at: number;
  by: string;
  byName: string;
}

const base = (organisationId: string, designId: string): string =>
  `/organisations/${encodeURIComponent(organisationId)}/designs/${encodeURIComponent(designId)}`;

const countsBase = (organisationId: string, designId: string): string => `${base(organisationId, designId)}/counts`;

const STATES: readonly string[] = ['open', 'finished', 'accepted', 'dismissed'];

function parseScan(raw: unknown): ScanView {
  const o = (raw ?? {}) as Record<string, unknown>;
  const bucket = o.bucket as ScanBucket;
  if (
    typeof o.id !== 'string' ||
    typeof o.countId !== 'string' ||
    !BUCKETS.includes(bucket) ||
    (o.node !== null && typeof o.node !== 'string') ||
    typeof o.scannedBy !== 'string' ||
    typeof o.createdAt !== 'number'
  ) {
    throw new Error('malformed scan in the response');
  }
  return {
    id: o.id,
    countId: o.countId,
    bucket,
    node: o.node,
    read: typeof o.read === 'string' ? o.read : '',
    scannedBy: o.scannedBy,
    scannedByName: typeof o.scannedByName === 'string' && o.scannedByName !== '' ? o.scannedByName : 'Someone',
    createdAt: o.createdAt,
  };
}

function parseCount(raw: unknown): CountView {
  const o = (raw ?? {}) as Record<string, unknown>;
  const scopeKind = o.scopeKind as ScopeKind;
  if (
    typeof o.id !== 'string' ||
    typeof o.scope !== 'string' ||
    !SCOPE_KINDS.includes(scopeKind) ||
    typeof o.state !== 'string' ||
    !STATES.includes(o.state) ||
    typeof o.startedBy !== 'string' ||
    typeof o.createdAt !== 'number' ||
    typeof o.version !== 'number'
  ) {
    throw new Error('malformed count in the response');
  }
  const count: CountView = {
    id: o.id,
    scope: o.scope,
    scopeKind,
    note: typeof o.note === 'string' ? o.note : '',
    startedBy: o.startedBy,
    startedByName: typeof o.startedByName === 'string' && o.startedByName !== '' ? o.startedByName : 'Someone',
    createdAt: o.createdAt,
    state: o.state as CountState,
    finishedAt: typeof o.finishedAt === 'number' ? o.finishedAt : null,
    decidedBy: typeof o.decidedBy === 'string' ? o.decidedBy : null,
    decidedAt: typeof o.decidedAt === 'number' ? o.decidedAt : null,
    version: o.version,
    scanCount: typeof o.scanCount === 'number' ? o.scanCount : 0,
  };
  if (o.scans !== undefined) {
    if (!Array.isArray(o.scans)) throw new Error('malformed count in the response');
    count.scans = o.scans.map(parseScan);
  }
  return count;
}

function parseVerified(raw: unknown): VerifiedView {
  const o = (raw ?? {}) as Record<string, unknown>;
  if (typeof o.node !== 'string' || typeof o.at !== 'number' || typeof o.by !== 'string') {
    throw new Error('malformed verified entry in the response');
  }
  return { node: o.node, at: o.at, by: o.by, byName: typeof o.byName === 'string' && o.byName !== '' ? o.byName : 'Someone' };
}

function parse(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error('malformed count response: body is not JSON');
  }
}

/** A draw reader gets every open and finished count (and recent decisions); a read-only one gets their own. */
export async function fetchCounts(organisationId: string, designId: string): Promise<CountView[]> {
  const list = parse(await signedFetch('GET', countsBase(organisationId, designId)));
  if (!Array.isArray(list)) throw new Error('malformed count list');
  return list.map(parseCount);
}

/** One count with its scans, oldest first. Visible as in `fetchCounts`. */
export async function fetchCount(organisationId: string, designId: string, countId: string): Promise<CountView> {
  return parseCount(parse(await signedFetch('GET', `${countsBase(organisationId, designId)}/${encodeURIComponent(countId)}`)));
}

/** Starts a count. `scope` is the node id: `room:`, `rack:`, `store:`, or for a site its `premises:` node. */
export async function startCount(
  organisationId: string,
  designId: string,
  count: { scopeKind: ScopeKind; scope: string; note?: string },
): Promise<CountView> {
  return parseCount(parse(await signedFetch('POST', countsBase(organisationId, designId), body(count))));
}

/** Adds one scan to an open count. `node` is required for every bucket but `unknown`, and refused for it. */
export async function addScan(
  organisationId: string,
  designId: string,
  countId: string,
  scan: { read: string; bucket: ScanBucket; node?: string },
): Promise<ScanView> {
  const path = `${countsBase(organisationId, designId)}/${encodeURIComponent(countId)}/scans`;
  return parseScan(parse(await signedFetch('POST', path, body(scan))));
}

/** Finishes an open count: its starter, or anyone who can draw. */
export async function finishCount(
  organisationId: string,
  designId: string,
  count: Pick<CountView, 'id' | 'version'>,
): Promise<CountView> {
  const path = `${countsBase(organisationId, designId)}/${encodeURIComponent(count.id)}/finish`;
  return parseCount(parse(await signedFetch('POST', path, body({ ifVersion: count.version }))));
}

/** Accepts or dismisses a finished count, who can draw. The edit an acceptance makes is the caller's
 * own. A dismissal empties the note and every scan's text on the server. */
export async function decideCount(
  organisationId: string,
  designId: string,
  count: Pick<CountView, 'id' | 'version'>,
  verb: 'accept' | 'dismiss',
): Promise<CountView> {
  const path = `${countsBase(organisationId, designId)}/${encodeURIComponent(count.id)}/${verb}`;
  return parseCount(parse(await signedFetch('POST', path, body({ ifVersion: count.version }))));
}

/** For each node an accepted count found or moved, when and by whom it was last verified. */
export async function fetchVerified(organisationId: string, designId: string): Promise<VerifiedView[]> {
  const list = parse(await signedFetch('GET', `${base(organisationId, designId)}/verified`));
  if (!Array.isArray(list)) throw new Error('malformed verified list');
  return list.map(parseVerified);
}
