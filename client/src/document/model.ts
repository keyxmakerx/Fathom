// The in-memory graph: a near-literal mirror of `fathom-graph`'s `Snapshot`
// (`crates/fathom-graph/src/snap.rs`) so `plain.ts` can read and write it
// without lossy translation, plus typed field readers/writers for the five
// kinds and four edges this session draws — `Premises`, `Rack`, `Device`,
// `Chassis`, `PhysicalPort`; `HasRack`, `HasChassis`, `MountedIn`, `HasPort`.
//
// A node or edge of any OTHER declared kind is carried unchanged: its
// `fields` are opaque `FieldEntry` records keyed by the same wire name
// `fathom-workspace`'s `field_name` writes, never interpreted, never
// dropped. Nothing here invents a field; every wire name used below is
// checked at the field registry, `schema/generated/ir_types.ts`'s
// `FIELD_KEYS` (CLAUDE.md rule 3).

import { FIELD_KEYS, NODE_KINDS, EDGE_KINDS, type NodeKind, type EdgeKind } from '../../../schema/generated/ir_types';
import type { CanonValue } from './canon';
import { batchLabel } from './batchLabel';
import { canonicalUlid, newUlid } from './ulid';

// ---------------------------------------------------------------------------
// Ids: `<kebab-kind>:<ulid>`, `.context/conventions.md`'s spelling, mirrored
// from `crates/fathom-graph/src/id.rs`.

/** `CamelCase` -> `kebab-case`, byte-identical to `fathom-graph::id::kebab`. */
export function kebab(name: string): string {
  let out = '';
  for (let i = 0; i < name.length; i += 1) {
    const c = name[i];
    if (c >= 'A' && c <= 'Z') {
      if (i > 0) out += '-';
      out += c.toLowerCase();
    } else {
      out += c;
    }
  }
  return out;
}

const NODE_KIND_INDEX = new Map<NodeKind, number>(NODE_KINDS.map((k, i) => [k, i]));
const EDGE_KIND_INDEX = new Map<EdgeKind, number>(EDGE_KINDS.map((k, i) => [k, i]));
const NODE_KIND_BY_KEBAB = new Map<string, NodeKind>(NODE_KINDS.map((k) => [kebab(k), k]));
const EDGE_KIND_BY_KEBAB = new Map<string, EdgeKind>(EDGE_KINDS.map((k) => [kebab(k), k]));

export class IdParseError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'IdParseError';
  }
}

/** Ids already split and found canonical. The check is a bigint decode and encode, and an edit at estate size parsed
 * the same ids hundreds of thousands of times (#72). Only an id that passed is kept, so a bad one still throws each
 * time; the map starts again past its bound rather than growing for ever. */
const SPLIT_IDS = new Map<string, readonly [string, string]>();
const SPLIT_IDS_MAX = 200_000;

function splitId(s: string): readonly [string, string] {
  const known = SPLIT_IDS.get(s);
  if (known !== undefined) return known;
  const at = s.indexOf(':');
  if (at < 0) throw new IdParseError(`id "${s}": missing ":"`);
  const kebabPart = s.slice(0, at);
  const ulidPart = s.slice(at + 1);
  if (kebabPart.length === 0 || ulidPart.length !== 26) {
    throw new IdParseError(`id "${s}": wrong shape`);
  }
  canonicalUlid(ulidPart); // throws on a non-canonical spelling
  if (SPLIT_IDS.size >= SPLIT_IDS_MAX) SPLIT_IDS.clear();
  const split = [kebabPart, ulidPart] as const;
  SPLIT_IDS.set(s, split);
  return split;
}

/** Is this element id a node's (not an edge's)? By the kind in its prefix. */
export function isNodeId(s: string): boolean {
  const at = s.indexOf(':');
  return at > 0 && NODE_KIND_BY_KEBAB.has(s.slice(0, at));
}

export function formatNodeId(kind: NodeKind, ulid: string): string {
  return `${kebab(kind)}:${ulid}`;
}

export function formatEdgeId(kind: EdgeKind, ulid: string): string {
  return `${kebab(kind)}:${ulid}`;
}

export function parseNodeId(s: string): { kind: NodeKind; ulid: string } {
  const [kebabPart, ulid] = splitId(s);
  const kind = NODE_KIND_BY_KEBAB.get(kebabPart);
  if (!kind) throw new IdParseError(`id "${s}": "${kebabPart}" is not a declared node kind`);
  return { kind, ulid };
}

export function parseEdgeId(s: string): { kind: EdgeKind; ulid: string } {
  const [kebabPart, ulid] = splitId(s);
  const kind = EDGE_KIND_BY_KEBAB.get(kebabPart);
  if (!kind) throw new IdParseError(`id "${s}": "${kebabPart}" is not a declared edge kind`);
  return { kind, ulid };
}

/** An edge id's kind, read off its prefix alone. For a hot loop over a
 * document's own edges, whose ids were checked when they came in:
 * `parseEdgeId` also re-checks the ulid's spelling, which costs a bigint
 * decode and encode per edge. Throws on an undeclared kind, as that does. */
export function edgeKindOf(s: string): EdgeKind {
  const kind = EDGE_KIND_BY_KEBAB.get(s.slice(0, s.indexOf(':')));
  if (!kind) throw new IdParseError(`id "${s}": not a declared edge kind`);
  return kind;
}

/** Ascending (kind declaration order, then ulid) — the store's own iteration
 * order (`id.rs`'s derived `Ord`), and therefore `Snapshot`'s array order. */
export function compareNodeId(a: string, b: string): number {
  const pa = parseNodeId(a);
  const pb = parseNodeId(b);
  const ki = NODE_KIND_INDEX.get(pa.kind)! - NODE_KIND_INDEX.get(pb.kind)!;
  if (ki !== 0) return ki;
  return pa.ulid < pb.ulid ? -1 : pa.ulid > pb.ulid ? 1 : 0;
}

export function compareEdgeId(a: string, b: string): number {
  const pa = parseEdgeId(a);
  const pb = parseEdgeId(b);
  const ki = EDGE_KIND_INDEX.get(pa.kind)! - EDGE_KIND_INDEX.get(pb.kind)!;
  if (ki !== 0) return ki;
  return pa.ulid < pb.ulid ? -1 : pa.ulid > pb.ulid ? 1 : 0;
}

function insertSorted<T>(arr: readonly T[], item: T, compare: (a: T, b: T) => number): T[] {
  const out = arr.slice();
  let lo = 0;
  let hi = out.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (compare(out[mid], item) < 0) lo = mid + 1;
    else hi = mid;
  }
  out.splice(lo, 0, item);
  return out;
}

// ---------------------------------------------------------------------------
// The registry — `FIELD_KEYS` is the one place a wire name is allowed to
// come from (CLAUDE.md rule 3). A name this function does not find is not a
// field that exists, and every call site below is checked by it rather than
// trusted to have typed the string correctly.

/** Refused: an id this document has no live node/edge for. Lives here
 * (rather than in `commands.ts`, where it was born) so `edit.ts` can throw
 * it without importing `commands.ts` — `commands.ts` itself now imports
 * `edit.ts`'s `FieldValueError` (ADR-0051 §1's `createSurface`/
 * `addSketchPort`), and a two-way import between those two modules would be
 * a real cycle, not just an inconvenience. `commands.ts` re-exports this
 * class so every existing `import { UnknownReferenceError } from './commands'`
 * (`cables.ts`, `supplies.ts`, the test files) keeps working unchanged. */
export class UnknownReferenceError extends Error {
  readonly id: string;
  readonly wanted: string;
  constructor(id: string, wanted: string) {
    super(`${wanted} "${id}" is not in this document`);
    this.name = 'UnknownReferenceError';
    this.id = id;
    this.wanted = wanted;
  }
}

export function requireFieldName(name: string): string {
  if (!(name in FIELD_KEYS)) {
    throw new Error(`field "${name}" is not in the schema's field registry`);
  }
  return name;
}

// ---------------------------------------------------------------------------
// The snapshot shape — `crates/fathom-graph/src/snap.rs`.

export type FieldPresence = 'set' | 'absent';

export interface FieldEntry {
  presence: FieldPresence;
  /** A `ProvenanceId` — an entry this document's `provenance` array carries. */
  prov: string;
  /** Present iff `presence === 'set'`. */
  value?: CanonValue;
}

export interface GraphNode {
  id: string;
  existence: string;
  absentSince?: number;
  fields: Readonly<Record<string, FieldEntry>>;
}

export interface GraphEdge {
  id: string;
  from: string;
  to: string;
  prov: string;
  absentSince?: number;
  fields: Readonly<Record<string, FieldEntry>>;
}

export type Origin =
  | { kind: 'hand' }
  | { kind: 'parsed'; capture: string; span: { start: number; end: number } };

export type Confidence = 'asserted' | 'derived' | 'heuristic';

export interface ProvenanceRecord {
  id: string;
  origin: Origin;
  assertedAt: number;
  /** `Actor::User` is the one variant this build ships; the ulid of a `UserId`. */
  assertedBy: string;
  confidence: Confidence;
  supersedes?: string;
}

export interface HistoryEntry {
  presence: FieldPresence | 'unknown';
  prov: string;
  value?: CanonValue;
}

export interface HistoryRecord {
  element: string;
  field: string;
  entries: HistoryEntry[];
  truncated: number;
}

export type Op =
  | { type: 'add_node'; node: string; prov: string }
  | { type: 'add_edge'; edge: string; from: string; to: string; prov: string }
  | { type: 'set_field'; element: string; key: string; presence: FieldPresence | 'unknown'; prov: string }
  | { type: 'tombstone'; element: string; at: number; by: string }
  /** ADR-0053 §1 — the fifth op: reviving a tombstoned element, because a
   * re-add under a new id would lose identity, history and capture links.
   * `crates/fathom-workspace/src/lib.rs`'s `Op::Revive` carries the same
   * three fields as `Tombstone`, for the same reason (an authored act, not
   * entitled to travel with no name attached). */
  | { type: 'revive'; element: string; at: number; by: string };

export interface Batch {
  id: string;
  label: string;
  ops: Op[];
  /** ADR-0053 §4 — a comment on a pending change. Optional on the wire,
   * omitted when absent. */
  comment?: string;
  /** ADR-0053 §4/§1 — the batch this one reverses, when this batch is an
   * undo (or a redo — the undo of an undo). Optional, omitted when this
   * batch is not itself a reversal. */
  reverses?: string;
}

export interface Document {
  nodes: readonly GraphNode[];
  edges: readonly GraphEdge[];
  provenance: readonly ProvenanceRecord[];
  history: readonly HistoryRecord[];
  batches: readonly Batch[];
}

export function emptyDocument(): Document {
  return { nodes: [], edges: [], provenance: [], history: [], batches: [] };
}

// ---------------------------------------------------------------------------
// Immutable edits. Every command in `commands.ts` is built from these.

export function withNode(doc: Document, node: GraphNode): Document {
  return { ...doc, nodes: insertSorted(doc.nodes, node, (a, b) => compareNodeId(a.id, b.id)) };
}

export function withEdge(doc: Document, edge: GraphEdge): Document {
  return { ...doc, edges: insertSorted(doc.edges, edge, (a, b) => compareEdgeId(a.id, b.id)) };
}

export function withProvenance(doc: Document, record: ProvenanceRecord): Document {
  return {
    ...doc,
    provenance: insertSorted(doc.provenance, record, (a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)),
  };
}

export function withBatch(doc: Document, batch: Batch): Document {
  return { ...doc, batches: [...doc.batches, { ...batch, label: batchLabel(batch.label) }] };
}

// ---------------------------------------------------------------------------
// History — the browser side of `fathom-graph::Graph::archive_replaced`
// (`crates/fathom-graph/src/graph.rs`): every field write moves the slot it
// replaces into the side table first, so an undo asking for the prior value
// finds one. `11` §8.6's retention rule is mirrored too — "the most recent 16
// entries, plus the earliest entry from each distinct Origin discriminant,
// always" — computed from `doc.provenance` rather than a parallel origins
// array, since `HistoryEntry`'s own wire shape (`plain.ts`) carries no origin
// column and one is not invented here either; an entry's origin is always
// resolvable from its `prov` because provenance records are append-only
// (`withProvenance` never removes one).
const HISTORY_RECENT = 16;

function originOf(doc: Document, provId: string): Origin['kind'] {
  return doc.provenance.find((p) => p.id === provId)?.origin.kind ?? 'hand';
}

function pruneHistoryEntries(doc: Document, entries: HistoryEntry[]): { entries: HistoryEntry[]; dropped: number } {
  const n = entries.length;
  if (n <= HISTORY_RECENT) return { entries, dropped: 0 };
  const keep = new Array<boolean>(n).fill(false);
  for (let i = n - HISTORY_RECENT; i < n; i += 1) keep[i] = true;
  const seenOrigins = new Set<Origin['kind']>();
  for (let i = 0; i < n; i += 1) {
    const origin = originOf(doc, entries[i].prov);
    if (!seenOrigins.has(origin)) {
      seenOrigins.add(origin);
      keep[i] = true;
    }
  }
  const kept = entries.filter((_, i) => keep[i]);
  return { entries: kept, dropped: n - kept.length };
}

/** Archive `replaced` (the entry a field write is about to overwrite) into
 * `doc.history` for `(element, field)` — `archive_replaced`'s own "move the
 * replaced slot into history" (`graph.rs`), called by every `setField`-style
 * writer (`commands.ts`, `edit.ts`, `undo.ts`) BEFORE the new entry is
 * written, so a value is never simply gone the moment it is edited. Entries
 * are oldest first, matching `FieldHistory::entries`'s own doc comment. */
export function archiveField(doc: Document, element: string, field: string, replaced: FieldEntry): Document {
  return appendHistory(doc, element, field, { presence: replaced.presence, prov: replaced.prov, value: replaced.value });
}

/** Append one entry to a field's history, pruned as `FieldHistory::push` prunes. A clear records
 * its own `unknown` entry here, as `clear_field` does, since no slot remains to carry it. */
export function appendHistory(doc: Document, element: string, field: string, entry: HistoryEntry): Document {
  const idx = doc.history.findIndex((h) => h.element === element && h.field === field);
  const prior = idx >= 0 ? doc.history[idx] : undefined;
  const appended: HistoryEntry[] = [
    ...(prior?.entries ?? []),
    entry,
  ];
  const { entries, dropped } = pruneHistoryEntries(doc, appended);
  const record: HistoryRecord = { element, field, entries, truncated: (prior?.truncated ?? 0) + dropped };
  const history =
    idx >= 0 ? doc.history.map((h, i) => (i === idx ? record : h)) : insertSorted(doc.history, record, compareHistoryRecord);
  return { ...doc, history };
}

/** `Snapshot`'s history order (`snap.rs`): nodes before edges, each by its id order, then the
 * field's wire key. The server refuses a save whose history is out of this order. */
export function compareHistoryRecord(a: { element: string; field: string }, b: { element: string; field: string }): number {
  const aNode = NODE_KIND_BY_KEBAB.has(splitId(a.element)[0]);
  const bNode = NODE_KIND_BY_KEBAB.has(splitId(b.element)[0]);
  if (aNode !== bNode) return aNode ? -1 : 1;
  const byElement = aNode ? compareNodeId(a.element, b.element) : compareEdgeId(a.element, b.element);
  if (byElement !== 0) return byElement;
  return FIELD_KEYS[a.field] - FIELD_KEYS[b.field];
}

export function replaceNode(doc: Document, id: string, update: (n: GraphNode) => GraphNode): Document {
  return { ...doc, nodes: doc.nodes.map((n) => (n.id === id ? update(n) : n)) };
}

export function replaceEdge(doc: Document, id: string, update: (e: GraphEdge) => GraphEdge): Document {
  return { ...doc, edges: doc.edges.map((e) => (e.id === id ? update(e) : e)) };
}

// Lookups by id and by end, built once per nodes or edges array. A document is never changed in
// place (every write returns new arrays), so an index stays true for the array it was built from.
interface EdgeIndex {
  byId: Map<string, GraphEdge>;
  out: Map<string, GraphEdge[]>;
  into: Map<string, GraphEdge[]>;
}

const NODE_INDEX = new WeakMap<readonly GraphNode[], Map<string, GraphNode>>();
const EDGE_INDEX = new WeakMap<readonly GraphEdge[], EdgeIndex>();
const NO_EDGES: readonly GraphEdge[] = [];
const ID_PREFIX = new Map<string, string>();

// Reads the kind off the id's `kebab(kind):` prefix. Ids come from `formatNodeId`/`formatEdgeId` or
// from a payload the server's reader has already checked, so the ulid is not decoded again here.
function hasKindPrefix(id: string, kind: NodeKind | EdgeKind): boolean {
  let prefix = ID_PREFIX.get(kind);
  if (prefix === undefined) {
    prefix = `${kebab(kind)}:`;
    ID_PREFIX.set(kind, prefix);
  }
  return id.startsWith(prefix);
}

/** Whether `id` names a node of `kind`, without `parseNodeId`'s check of the ulid. */
export function isNodeOfKind(id: string, kind: NodeKind): boolean {
  return hasKindPrefix(id, kind);
}

function nodeIndex(nodes: readonly GraphNode[]): Map<string, GraphNode> {
  let byId = NODE_INDEX.get(nodes);
  if (!byId) {
    byId = new Map();
    for (const n of nodes) if (!byId.has(n.id)) byId.set(n.id, n);
    NODE_INDEX.set(nodes, byId);
  }
  return byId;
}

function pushEdge(map: Map<string, GraphEdge[]>, key: string, e: GraphEdge): void {
  const list = map.get(key);
  if (list) list.push(e);
  else map.set(key, [e]);
}

function edgeIndex(edges: readonly GraphEdge[]): EdgeIndex {
  let idx = EDGE_INDEX.get(edges);
  if (!idx) {
    idx = { byId: new Map(), out: new Map(), into: new Map() };
    for (const e of edges) {
      if (!idx.byId.has(e.id)) idx.byId.set(e.id, e);
      pushEdge(idx.out, e.from, e);
      pushEdge(idx.into, e.to, e);
    }
    EDGE_INDEX.set(edges, idx);
  }
  return idx;
}

// ---------------------------------------------------------------------------
// Read tracking. A view built from the four lookups below (`findNode`, `findEdge`, `edgesOut`,
// `edgesIn`/`everyEdgeIn`) can say exactly what it read, and a later document that still gives the
// same answers to every one of those reads gives the same view: that is how `view.ts` keeps a rack,
// a surface or a cable's view by identity across an edit that did not touch it (#459). Code run
// inside `trackReads` must reach the document only through these lookups, never `doc.nodes` or
// `doc.edges` directly, or the reads it makes are invisible.

/** What a tracked build read: each node by id, each edge by id, each node's out- and in-edge lists. */
export interface ReadSet {
  nodes: Map<string, GraphNode | undefined>;
  edges: Map<string, GraphEdge | undefined>;
  out: Map<string, readonly GraphEdge[]>;
  into: Map<string, readonly GraphEdge[]>;
}

let reading: ReadSet | null = null;

/** Runs `build`, returning its value and everything it read through the document's lookups. */
export function trackReads<T>(build: () => T): { value: T; reads: ReadSet } {
  const outer = reading;
  const mine: ReadSet = { nodes: new Map(), edges: new Map(), out: new Map(), into: new Map() };
  reading = mine;
  try {
    return { value: build(), reads: mine };
  } finally {
    reading = outer;
    if (outer) {
      for (const [k, v] of mine.nodes) outer.nodes.set(k, v);
      for (const [k, v] of mine.edges) outer.edges.set(k, v);
      for (const [k, v] of mine.out) outer.out.set(k, v);
      for (const [k, v] of mine.into) outer.into.set(k, v);
    }
  }
}

function sameEdges(a: readonly GraphEdge[], b: readonly GraphEdge[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) if (a[i] !== b[i]) return false;
  return true;
}

/** Whether `doc` answers every read in `reads` as the document they were made on did. */
export function readsHold(doc: Document, reads: ReadSet): boolean {
  const nodes = nodeIndex(doc.nodes);
  for (const [id, was] of reads.nodes) if (nodes.get(id) !== was) return false;
  const edges = edgeIndex(doc.edges);
  for (const [id, was] of reads.edges) if (edges.byId.get(id) !== was) return false;
  for (const [id, was] of reads.out) if (!sameEdges(edges.out.get(id) ?? NO_EDGES, was)) return false;
  for (const [id, was] of reads.into) if (!sameEdges(edges.into.get(id) ?? NO_EDGES, was)) return false;
  return true;
}

const KIND_BUCKETS = new WeakMap<readonly GraphNode[], Map<string, GraphNode[]>>();
const NO_NODES: readonly GraphNode[] = [];

/** Every node of `kind` (those marked absent included), in document order: one pass over the design the first time
 * it is asked, then a lookup, so a screen that lists a kind does not walk every node each render. */
export function nodesOfKind(doc: Document, kind: NodeKind): readonly GraphNode[] {
  let buckets = KIND_BUCKETS.get(doc.nodes);
  if (!buckets) {
    buckets = new Map();
    for (const n of doc.nodes) {
      const at = n.id.indexOf(':');
      const prefix = at < 0 ? '' : n.id.slice(0, at);
      const list = buckets.get(prefix);
      if (list) list.push(n);
      else buckets.set(prefix, [n]);
    }
    KIND_BUCKETS.set(doc.nodes, buckets);
  }
  return buckets.get(kebab(kind)) ?? NO_NODES;
}

export function findNode(doc: Document, id: string): GraphNode | undefined {
  const found = nodeIndex(doc.nodes).get(id);
  if (reading) reading.nodes.set(id, found);
  return found;
}

export function findEdge(doc: Document, id: string): GraphEdge | undefined {
  const found = edgeIndex(doc.edges).byId.get(id);
  if (reading) reading.edges.set(id, found);
  return found;
}

function outOf(doc: Document, from: string): readonly GraphEdge[] {
  const list = edgeIndex(doc.edges).out.get(from) ?? NO_EDGES;
  if (reading) reading.out.set(from, list);
  return list;
}

function intoOf(doc: Document, to: string): readonly GraphEdge[] {
  const list = edgeIndex(doc.edges).into.get(to) ?? NO_EDGES;
  if (reading) reading.into.set(to, list);
  return list;
}

/** Every live (not `absentSince`-marked) edge of `kind` out of `from`, in document order. */
export function edgesOut(doc: Document, from: string, kind: EdgeKind): GraphEdge[] {
  return outOf(doc, from).filter((e) => e.absentSince === undefined && hasKindPrefix(e.id, kind));
}

export function edgesIn(doc: Document, to: string, kind: EdgeKind): GraphEdge[] {
  return intoOf(doc, to).filter((e) => e.absentSince === undefined && hasKindPrefix(e.id, kind));
}

/** Every edge into `to` of any kind, those marked absent included, in document order. */
export function everyEdgeIn(doc: Document, to: string): readonly GraphEdge[] {
  return intoOf(doc, to);
}

// ---------------------------------------------------------------------------
// Provenance: every assertion this module writes is `Origin::Hand`,
// `Confidence::Asserted` (ADR-0036: "Nothing parses a rack" — every fact this
// session's commands write is one a person placed). `LOCAL` mirrors
// `fathom_graph::UserId::LOCAL` (ulid 0): no actor is threaded through the
// four command signatures the brief fixes, and inventing one nobody supplied
// would itself be the kind of fact CLAUDE.md rule 4's neighbours warn against.
// A caller that has a real session actor passes it through `actor` in each
// command's trailing options.
export const LOCAL_ACTOR = '00000000000000000000000000';

export function assertHand(
  doc: Document,
  opts: { assertedAt: number; assertedBy: string; supersedes?: string },
): { doc: Document; id: string } {
  const id = newUlid(opts.assertedAt);
  const record: ProvenanceRecord = {
    id,
    origin: { kind: 'hand' },
    assertedAt: opts.assertedAt,
    assertedBy: opts.assertedBy,
    confidence: 'asserted',
    supersedes: opts.supersedes,
  };
  return { doc: withProvenance(doc, record), id };
}

// ---------------------------------------------------------------------------
// Scalar encoders — `crates/fathom-ir/src/canon.rs`'s rules for the types
// these fields use. `Text` accepts any string (its `Scalar::parse`
// never refuses); `Identifier` is non-empty, printable ASCII with no space
// (`0x21..=0x7E`); an integer field is refused outside its declared bit
// width; a generated enum's wire form is its bare token, including an
// undeclared one — every kind-specific enum this schema generates ships an
// `Unknown(String)` arm precisely so a catalogue's own vocabulary (e.g.
// `PortKind::token()`'s `"RJ45"`) can be carried verbatim rather than
// force-fit into the schema's own token set.

export function text(s: string): CanonValue {
  return s;
}

/** `MacAddress` (scalar.rs): six lowercase colon-separated hex pairs. Any common spelling is read
 * (colons, dashes, Cisco dots, bare) and written canonically; anything else is refused. */
export function macAddress(s: string): CanonValue {
  const t = s.trim();
  const shapes = [/^[0-9a-f]{2}(:[0-9a-f]{2}){5}$/i, /^[0-9a-f]{2}(-[0-9a-f]{2}){5}$/i, /^[0-9a-f]{4}([.-][0-9a-f]{4}){2}$/i, /^[0-9a-f]{12}$/i];
  if (!shapes.some((r) => r.test(t))) throw new RangeError(`MacAddress: "${s}" is not a MAC address`);
  return (t.replace(/[^0-9a-f]/gi, '').toLowerCase().match(/.{2}/g) ?? []).join(':');
}

export function identifier(s: string): CanonValue {
  if (s.length === 0) {
    throw new RangeError('Identifier: must not be empty');
  }
  for (let i = 0; i < s.length; i += 1) {
    const code = s.charCodeAt(i);
    if (code < 0x21 || code > 0x7e) {
      throw new RangeError(`Identifier: "${s}" contains a byte outside 0x21..=0x7E at index ${i}`);
    }
  }
  return s;
}

export function uint(n: number, bits: 8 | 16 | 32): CanonValue {
  const max = 2 ** bits - 1;
  if (!Number.isInteger(n) || n < 0 || n > max) {
    throw new RangeError(`u${bits}: ${n} is outside 0..=${max}`);
  }
  return n;
}

export function boolField(b: boolean): CanonValue {
  return b;
}

/** A generated enum's wire token — any string; see the doc comment above. */
export function token(s: string): CanonValue {
  return s;
}

// ---------------------------------------------------------------------------
// The scalar encoders VLAN and subnet commands need, each byte-identical to
// its `Scalar::canonical()` in `crates/fathom-ir/src/scalar.rs` (line refs
// are that file's) and each wire-boxed as a JSON string, `scalar_canon!`'s
// rule (`crates/fathom-ir/src/canon.rs`). IPv4 only (ADR-0058 decision 8) --
// an IPv6 literal is refused, not guessed.

/** `InterfaceName` (scalar.rs ~1028-1039): same charset as `Identifier`, its
 * `ascii_graphic` check -- non-empty, `0x21..=0x7E`. */
export function interfaceName(s: string): CanonValue {
  return identifier(s);
}

/** `VlanId` (scalar.rs ~825-839): `1..=4094`, canonical form is the decimal
 * string. */
export function vlanId(n: number): CanonValue {
  if (!Number.isInteger(n) || n < 1 || n > 4094) {
    throw new RangeError(`VlanId: ${n} is outside 1..=4094`);
  }
  return String(n);
}

/** Four dot-separated decimal octets, each `0..=255`, no leading zero unless
 * the octet is exactly "0" -- `std::net::Ipv4Addr`'s parser (`"010.0.0.1"`
 * refused, `"10.0.0.1"` accepted). Returns the four octets so callers can
 * mask them against a prefix length without re-parsing. */
function parseIpv4(s: string): [number, number, number, number] {
  const parts = s.split('.');
  if (parts.length !== 4) {
    throw new RangeError(`IPv4 address: "${s}" is not four dot-separated octets`);
  }
  const octets = parts.map((p) => {
    if (!/^\d{1,3}$/.test(p) || (p.length > 1 && p[0] === '0')) {
      throw new RangeError(`IPv4 address: "${s}": "${p}" is not a canonical octet`);
    }
    const n = Number(p);
    if (n > 255) {
      throw new RangeError(`IPv4 address: "${s}": "${p}" is outside 0..=255`);
    }
    return n;
  });
  return octets as [number, number, number, number];
}

/** Whether `s` is an IPv4 address exactly as Rust's `std::net::Ipv4Addr`
 * reads it -- the one IPv4 rule every browser-side check uses, so the browser
 * never writes an address the engine then refuses. */
export function isCanonicalIpv4(s: string): boolean {
  try {
    parseIpv4(s);
    return true;
  } catch {
    return false;
  }
}

/** `s` as a 32-bit number, or undefined when it is not a canonical IPv4
 * address (see [`isCanonicalIpv4`]). */
export function ipv4Number(s: string): number | undefined {
  try {
    const o = parseIpv4(s);
    return ((o[0] * 256 + o[1]) * 256 + o[2]) * 256 + o[3];
  } catch {
    return undefined;
  }
}

function formatIpv4(o: readonly [number, number, number, number]): string {
  return o.join('.');
}

/** `IpAddr` (scalar.rs ~663-675): IPv4 only (ADR-0058 decision 8) -- an
 * address that is not four dotted octets, in particular any IPv6 spelling,
 * is refused rather than guessed at. */
export function ipAddr(s: string): CanonValue {
  return formatIpv4(parseIpv4(s));
}

function splitPrefix(s: string, name: string): [string, number] {
  const at = s.indexOf('/');
  if (at < 0) {
    throw new RangeError(`${name}: "${s}" is not "<address>/<prefix-length>"`);
  }
  const addr = s.slice(0, at);
  const lenText = s.slice(at + 1);
  // `parse_unsigned` (scalar.rs ~462): one or more digits, no leading zero
  // unless the whole token is exactly "0" -- "/08" and "/00" are refused,
  // "/0" stays legal.
  if (!/^\d{1,2}$/.test(lenText) || (lenText.length > 1 && lenText[0] === '0')) {
    throw new RangeError(`${name}: "${s}": prefix length is not a plain decimal`);
  }
  const len = Number(lenText);
  if (len > 32) {
    throw new RangeError(`${name}: "${s}": IPv4 prefix length is outside 0..=32`);
  }
  return [addr, len];
}

/** `IpPrefix` (scalar.rs ~677-698): `<address>/<len>`, IPv4 only, host bits
 * refused -- every bit past `len` must be zero. */
export function ipPrefix(s: string): CanonValue {
  const [addrText, len] = splitPrefix(s, 'IpPrefix');
  const octets = parseIpv4(addrText);
  const value = (octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3];
  const mask = len === 0 ? 0 : (~0 << (32 - len)) >>> 0;
  if ((value & ~mask) >>> 0 !== 0) {
    throw new RangeError(`IpPrefix: "${s}" carries host bits past /${len}`);
  }
  return `${formatIpv4(octets)}/${len}`;
}

/** `InterfaceAddress` (scalar.rs ~700-718): `<address>/<len>`, IPv4 only.
 * Unlike [`ipPrefix`], host bits are KEPT -- this is a host address, not a
 * network. */
export function interfaceAddress(s: string): CanonValue {
  const [addrText, len] = splitPrefix(s, 'InterfaceAddress');
  const octets = parseIpv4(addrText);
  return `${formatIpv4(octets)}/${len}`;
}

/** A canonical `<address>/<len>` or bare dotted-quad string, already checked
 * by [`ipAddr`]/[`ipPrefix`]/[`interfaceAddress`], to its 32-bit value and
 * mask -- for numeric containment checks only (never re-serialised). Shared
 * by the VLAN/subnet commands and their derivation, both of which need "is
 * this address inside that prefix" without re-parsing octets twice. */
export function ipv4NetworkOf(canonical: string): { value: number; len: number } {
  const [addrText, lenText] = canonical.includes('/') ? canonical.split('/') : [canonical, '32'];
  const octets = parseIpv4(addrText);
  const value = ((octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3]) >>> 0;
  const len = Number(lenText);
  const mask = len === 0 ? 0 : (~0 << (32 - len)) >>> 0;
  return { value: (value & mask) >>> 0, len };
}

/** `LogicalUnit.families`'s `set{family}` (`schema/enums/family.yaml`'s
 * declared order: inet, inet6, iso, mpls, ethernet_switching) --
 * `BTreeSet<Family>`'s ascending order (`Family`'s derived `Ord` follows
 * variant declaration order, `crates/fathom-ir/src/generated/ir_types.rs`),
 * so the JSON array is written in exactly the order a Rust reader requires.
 * A token outside this set is refused rather than carried as `Unknown` --
 * unlike a catalogue-sourced enum, every value here is one the VLAN and
 * subnet commands choose, so there is no undeclared vocabulary to
 * preserve. */
const FAMILY_DECLARED_ORDER = ['inet', 'inet6', 'iso', 'mpls', 'ethernet_switching'];

export function familySet(tokens: readonly string[]): CanonValue {
  for (const t of tokens) {
    if (!FAMILY_DECLARED_ORDER.includes(t)) {
      throw new RangeError(`Family: "${t}" is not one of: ${FAMILY_DECLARED_ORDER.join(', ')}`);
    }
  }
  const unique = Array.from(new Set(tokens));
  const sorted = unique.slice().sort((a, b) => FAMILY_DECLARED_ORDER.indexOf(a) - FAMILY_DECLARED_ORDER.indexOf(b));
  return sorted;
}

// ---------------------------------------------------------------------------
// ADR-0058 — the scalar encoders the Docker commands need, same rule as
// the block above: byte-identical to `Scalar::canonical()` (scalar.rs line
// refs are that file's).

/** `L4Port` (scalar.rs ~790-800): `0..=65535`, canonical form is the plain
 * decimal string (no leading zero unless the whole token is "0"). */
export function l4Port(n: number): CanonValue {
  if (!Number.isInteger(n) || n < 0 || n > 65_535) {
    throw new RangeError(`L4Port: ${n} is outside 0..=65535`);
  }
  return String(n);
}

/** `IpProtocol` (scalar.rs ~777-788): a bare `0..=255` protocol number,
 * canonical form the plain decimal string. docker/go-connections
 * `nat.validateProto` names tcp (6), udp (17) and sctp (132) as
 * `docker run -p`'s three `/proto` suffixes; unsuffixed defaults to tcp. */
export function ipProtocol(n: number): CanonValue {
  if (!Number.isInteger(n) || n < 0 || n > 255) {
    throw new RangeError(`IpProtocol: ${n} is outside 0..=255`);
  }
  return String(n);
}

/** Whether `s` is well-formed UTF-16 — no unpaired surrogate. Docker's own
 * names are always valid UTF-8, so a lone surrogate cannot occur in one;
 * letting one through would silently become U+FFFD at the canonical-JSON
 * boundary (`canon.ts`'s `TextEncoder`), breaking the wire's round trip. */
export function isWellFormedUnicode(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    const c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const next = s.charCodeAt(i + 1);
      if (Number.isNaN(next) || next < 0xdc00 || next > 0xdfff) return false;
      i += 1;
    } else if (c >= 0xdc00 && c <= 0xdfff) {
      return false;
    }
  }
  return true;
}

/** The exact code points Go's `unicode.IsSpace` accepts (`src/unicode/
 * graphic.go`): the Latin-1 special case plus the Unicode `White_Space`
 * property's remaining code points. Not the same set as JavaScript's `\s`/
 * `trim()`, which also treats U+FEFF (BOM) as whitespace — a BOM-only name
 * Go's `TrimSpace` leaves non-blank must not be refused as blank here. */
const GO_WHITESPACE_CODEPOINTS: ReadonlySet<number> = new Set([
  0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20, 0x85, 0xa0, 0x1680, 0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006,
  0x2007, 0x2008, 0x2009, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000,
]);

/** Whether `s` is blank the way Go's `strings.TrimSpace(s) == ""` would
 * find it — every code point in `s` is one `unicode.IsSpace` accepts. An
 * empty string is trivially blank, matching `TrimSpace`. */
export function isGoTrimSpaceBlank(s: string): boolean {
  for (const ch of s) {
    if (!GO_WHITESPACE_CODEPOINTS.has(ch.codePointAt(0)!)) return false;
  }
  return true;
}

export function fieldValue(fields: Readonly<Record<string, FieldEntry>>, name: string): CanonValue | undefined {
  const e = fields[name];
  return e && e.presence === 'set' ? e.value : undefined;
}

/** A node's string field, or '' when it is unset or not a string. */
export function fieldStr(n: { readonly fields: Readonly<Record<string, FieldEntry>> }, key: string): string {
  return asString(fieldValue(n.fields, key)) ?? '';
}

export function asString(v: CanonValue | undefined): string | undefined {
  return typeof v === 'string' ? v : undefined;
}

export function asNumber(v: CanonValue | undefined): number | undefined {
  return typeof v === 'number' ? v : undefined;
}

// ---------------------------------------------------------------------------
// Typed field access for the five kinds this session draws. Reads are always
// total (a field absent, or a document silent about a kind this session did
// not draw, is simply `undefined`); writes go through `requireFieldName` and
// the scalar encoders above.

export interface RackFields {
  label?: string;
  heightU?: number;
  unitNumbering?: string;
  /** ADR-0050 §2 — the row the rack stands in, and its bay within it. Both
   * `0..1`: a rack recorded before its closet stop existed has said
   * something true, and neither is invented for it. */
  row?: string;
  bay?: number;
}

export function readRackFields(node: GraphNode): RackFields {
  return {
    label: asString(fieldValue(node.fields, 'Rack.label')),
    heightU: asNumber(fieldValue(node.fields, 'Rack.height_u')),
    unitNumbering: asString(fieldValue(node.fields, 'Rack.unit_numbering')),
    row: asString(fieldValue(node.fields, 'Rack.row')),
    bay: asNumber(fieldValue(node.fields, 'Rack.bay')),
  };
}

/** ADR-0050 §4 — a field-replaceable power supply seated in a Chassis slot
 * (`FittedIn`). `slot` is the vendor's own word for the bay ("PSU 0",
 * "PEM A"), the same string the catalogue's `CataloguePsuSlot.name` gives. */
export interface PowerSupplyFields {
  slot?: string;
  serial?: string;
  model?: string;
}

export function readPowerSupplyFields(node: GraphNode): PowerSupplyFields {
  return {
    slot: asString(fieldValue(node.fields, 'PowerSupply.slot')),
    serial: asString(fieldValue(node.fields, 'PowerSupply.serial')),
    model: asString(fieldValue(node.fields, 'PowerSupply.model')),
  };
}

export interface DeviceFields {
  hostname?: string;
}

export function readDeviceFields(node: GraphNode): DeviceFields {
  return { hostname: asString(fieldValue(node.fields, 'Device.hostname')) };
}

export interface ChassisFields {
  model?: string;
  serial?: string;
  /** #444: a unit of an HA pair names its own chassis. */
  hostname?: string;
}

export function readChassisFields(node: GraphNode): ChassisFields {
  return {
    model: asString(fieldValue(node.fields, 'Chassis.model')),
    serial: asString(fieldValue(node.fields, 'Chassis.serial')),
    hostname: asString(fieldValue(node.fields, 'Chassis.hostname')),
  };
}

export interface PhysicalPortFields {
  label?: string;
  connector?: string;
  /** ADR-0051 §1 — the faceplate this port sits on. Absent means: fall back
   * to the catalogue's own faceplate, or `'front'` — `view.ts`'s own rule. */
  face?: string;
  service?: string;
  /** Schema 0.19 — where a hand-typed port was dragged to, in thousandths of
   * the plate's width and height to its centre. Absent: the computed layout. */
  plateX?: number;
  plateY?: number;
  /** Schema 0.21 — the hardware address seen on this port, canonical `aa:bb:cc:dd:ee:ff`. */
  mac?: string;
  /** Schema 0.43 (ADR-0095 decision 8): what kind of connection point this port is, its circuit and carrier. */
  connectionPoint?: string;
  circuit?: string;
  carrier?: string;
  /** Schema 0.33 — a console port's speed in bits per second (ADR-0080 decision 10). */
  consoleBaud?: number;
}

export function readPhysicalPortFields(node: GraphNode): PhysicalPortFields {
  return {
    label: asString(fieldValue(node.fields, 'PhysicalPort.label')),
    connector: asString(fieldValue(node.fields, 'PhysicalPort.connector')),
    face: asString(fieldValue(node.fields, 'PhysicalPort.face')),
    service: asString(fieldValue(node.fields, 'PhysicalPort.service')),
    plateX: asNumber(fieldValue(node.fields, 'PhysicalPort.plate_x')),
    plateY: asNumber(fieldValue(node.fields, 'PhysicalPort.plate_y')),
    mac: asString(fieldValue(node.fields, 'PhysicalPort.mac')),
    consoleBaud: asNumber(fieldValue(node.fields, 'PhysicalPort.console_baud')),
    connectionPoint: asString(fieldValue(node.fields, 'PhysicalPort.connection_point')),
    circuit: asString(fieldValue(node.fields, 'PhysicalPort.circuit')),
    carrier: asString(fieldValue(node.fields, 'PhysicalPort.carrier')),
  };
}

/** ADR-0051 §1 — a splitter, ODF, patch panel, shelf, outlet, board or other
 * passive (`PassiveNode.form`'s own enum). */
export interface PassiveNodeFields {
  label?: string;
  form?: string;
  model?: string;
  serial?: string;
  slots?: number;
}

export function readPassiveNodeFields(node: GraphNode): PassiveNodeFields {
  return {
    label: asString(fieldValue(node.fields, 'PassiveNode.label')),
    form: asString(fieldValue(node.fields, 'PassiveNode.form')),
    model: asString(fieldValue(node.fields, 'PassiveNode.model')),
    serial: asString(fieldValue(node.fields, 'PassiveNode.serial')),
    slots: asNumber(fieldValue(node.fields, 'PassiveNode.slots')),
  };
}

/** ADR-0051 §1 — a wall, floor, desk or ceiling. */
export interface SurfaceFields {
  label?: string;
  form?: string;
  widthMm?: number;
  heightMm?: number;
}

export function readSurfaceFields(node: GraphNode): SurfaceFields {
  return {
    label: asString(fieldValue(node.fields, 'Surface.label')),
    form: asString(fieldValue(node.fields, 'Surface.form')),
    widthMm: asNumber(fieldValue(node.fields, 'Surface.width_mm')),
    heightMm: asNumber(fieldValue(node.fields, 'Surface.height_mm')),
  };
}

/** ADR-0051 §1 — `SitsOn.slot`: the place on a shelf, left to right, 1 first. */
export interface SitsOnFields {
  slot?: number;
  /** Schema 0.40 — millimetres from the shelf's inside left edge; absent when not yet placed by hand. */
  xMm?: number;
  /** Schema 0.40 — millimetres back from the shelf's front lip; absent when pushed to the front. */
  yMm?: number;
}

export function readSitsOnFields(edge: GraphEdge): SitsOnFields {
  const xMm = asNumber(fieldValue(edge.fields, 'SitsOn.x_mm'));
  const yMm = asNumber(fieldValue(edge.fields, 'SitsOn.y_mm'));
  return {
    slot: asNumber(fieldValue(edge.fields, 'SitsOn.slot')),
    ...(xMm !== undefined ? { xMm } : {}),
    ...(yMm !== undefined ? { yMm } : {}),
  };
}

/** ADR-0051 §1 — `FixedTo.x_mm`/`.y_mm`, both `0..1` (absent means fixed with
 * the position not yet measured — `schema/schema.yaml`'s own doc on why). */
export interface FixedToFields {
  xMm?: number;
  yMm?: number;
}

export function readFixedToFields(edge: GraphEdge): FixedToFields {
  return {
    xMm: asNumber(fieldValue(edge.fields, 'FixedTo.x_mm')),
    yMm: asNumber(fieldValue(edge.fields, 'FixedTo.y_mm')),
  };
}

export interface LayoutPinFields {
  x?: number;
  y?: number;
}

export function readLayoutPinFields(node: GraphNode): LayoutPinFields {
  return { x: asNumber(fieldValue(node.fields, 'LayoutPin.x')), y: asNumber(fieldValue(node.fields, 'LayoutPin.y')) };
}

export interface LabelFields {
  text?: string;
  form?: string;
  w?: number;
  h?: number;
}

export function readLabelFields(node: GraphNode): LabelFields {
  return {
    text: asString(fieldValue(node.fields, 'Label.text')),
    form: asString(fieldValue(node.fields, 'Label.form')),
    w: asNumber(fieldValue(node.fields, 'Label.w')),
    h: asNumber(fieldValue(node.fields, 'Label.h')),
  };
}

export function readLineLabel(node: GraphNode): string | undefined {
  return asString(fieldValue(node.fields, 'Line.label'));
}

export function readLineEndSide(edge: GraphEdge): string | undefined {
  return asString(fieldValue(edge.fields, 'LineEnd.end'));
}

export interface PremisesFields {
  label?: string;
}

export function readPremisesFields(node: GraphNode): PremisesFields {
  return { label: asString(fieldValue(node.fields, 'Premises.label')) };
}

export interface MountedInFields {
  positionU?: number;
  heightU?: number;
  face?: string;
}

export function readMountedInFields(edge: GraphEdge): MountedInFields {
  return {
    positionU: asNumber(fieldValue(edge.fields, 'MountedIn.position_u')),
    heightU: asNumber(fieldValue(edge.fields, 'MountedIn.height_u')),
    face: asString(fieldValue(edge.fields, 'MountedIn.face')),
  };
}

export { NODE_KINDS, EDGE_KINDS };
export type { NodeKind, EdgeKind };
