// ADR-0053 §1/§3 — undo as a new batch of reversing operations, recorded and
// saved like any other change; redo is the undo of that. `model.ts`'s
// `archiveField` (mirroring `fathom-graph`'s own `archive_replaced`) is what
// makes a field's reversal possible at all: without it, the prior value was
// gone the moment it was edited.

import type { CanonValue } from './canon';
import {
  LOCAL_ACTOR,
  UnknownReferenceError,
  appendHistory,
  archiveField,
  asString,
  assertHand,
  edgesIn,
  findEdge,
  fieldValue,
  findNode,
  parseEdgeId,
  parseNodeId,
  readMountedInFields,
  replaceEdge,
  replaceNode,
  withBatch,
  type Batch,
  type Document,
  type FieldEntry,
  type FieldPresence,
  type GraphEdge,
  type Op,
} from './model';
import { decodeUlid, newUlid } from './ulid';

// ---------------------------------------------------------------------------
// Whose batch is this?

/** The op's own actor: a provenance-carrying op names it through
 * `doc.provenance`; `tombstone`/`revive` carry `by` directly (a removal or a
 * revival is exactly as authored an act as a field set, `op.rs`'s own
 * reason for `Tombstone`/`Revive` both carrying `by`). `undefined` only for
 * a dangling `prov` this client's own writers never produce. */
const ACTOR_BY_PROV = new WeakMap<object, Map<string, string>>();

/** Provenance id -> who asserted it, built once per provenance list: a large import is one batch of
 * thousands of ops, and a linear `find` per op made `undoable` quadratic on every render. */
function actorByProv(doc: Document): Map<string, string> {
  let m = ACTOR_BY_PROV.get(doc.provenance);
  if (!m) {
    m = new Map();
    for (const p of doc.provenance) if (!m.has(p.id)) m.set(p.id, p.assertedBy);
    ACTOR_BY_PROV.set(doc.provenance, m);
  }
  return m;
}

function actorOfOp(doc: Document, op: Op): string | undefined {
  switch (op.type) {
    case 'add_node':
    case 'add_edge':
    case 'set_field':
      return actorByProv(doc).get(op.prov);
    case 'tombstone':
    case 'revive':
      return op.by;
  }
}

/** The one actor every op in `batch` shares — batches are single-actor by
 * construction (every command in `commands.ts`/`edit.ts` stamps one actor on
 * the whole batch it builds). `undefined` for an empty batch, or one whose
 * ops disagree (a mixed batch — never produced by this client's own
 * writers, but not assumed away here either). */
export function batchActor(doc: Document, batch: Batch): string | undefined {
  let actor: string | undefined;
  for (const op of batch.ops) {
    const a = actorOfOp(doc, op);
    if (a === undefined) return undefined;
    if (actor === undefined) actor = a;
    else if (actor !== a) return undefined;
  }
  return actor;
}

/** `accountId`'s steps back and forward, each newest first, read off the batches in the order they were made.
 *
 * `undo` holds every change of theirs that is in effect, as the batch to reverse to take it back: the change
 * itself, or the redo that brought it back. `redo` holds every undo of theirs that can still be taken back. An
 * undo moves its change from the first list to the second and a redo moves it back. A new change empties
 * `redo`, as in any editor: what was undone before it stays in the trail and is no longer a step forward.
 *
 * A batch stamped `LOCAL_ACTOR`, or one with no single actor, is nobody's step, for any `accountId`,
 * `LOCAL_ACTOR` included: nobody is signed in as the sentinel. A reversal of a batch that is in neither list
 * (an older client could redo an undo from behind newer changes) counts as a change like any other.
 */
export function undoSteps(doc: Document, accountId: string): { undo: Batch[]; redo: Batch[] } {
  const done: Batch[] = [];
  const undone: Batch[] = [];
  // Nearly always the newest, so looked for from that end.
  const take = (list: Batch[], id: string): boolean => {
    for (let i = list.length - 1; i >= 0; i -= 1) {
      if (list[i]!.id !== id) continue;
      list.splice(i, 1);
      return true;
    }
    return false;
  };
  for (const batch of doc.batches) {
    const actor = batchActor(doc, batch);
    if (actor === undefined || actor === LOCAL_ACTOR || actor !== accountId) continue;
    if (batch.reverses !== undefined) {
      if (take(done, batch.reverses)) {
        undone.push(batch);
        continue;
      }
      if (take(undone, batch.reverses)) {
        done.push(batch);
        continue;
      }
    }
    done.push(batch);
    undone.length = 0;
  }
  return { undo: done.reverse(), redo: undone.reverse() };
}

/** `steps` without those in `setAside`. A step is set aside once Undo or Redo has tried it and could take none of
 * it back: every part of it was someone else's by then, or it was refused. Left as the next step it would be
 * tried again at every press, and nothing made before it could be reached. Nothing in the design records this:
 * whoever is undoing keeps the set, for as long as the design is open. */
export function stepsWithout(steps: { undo: Batch[]; redo: Batch[] }, setAside: ReadonlySet<string>): { undo: Batch[]; redo: Batch[] } {
  if (setAside.size === 0) return steps;
  return { undo: steps.undo.filter((b) => !setAside.has(b.id)), redo: steps.redo.filter((b) => !setAside.has(b.id)) };
}

/** What Undo takes back for `accountId`, the next one first (`undoSteps`). An undo is not in it: the list once
 * held every batch nothing had reversed, an undo among them, so a second Undo took back the first and the
 * design went back and forth between its last two states, never further. */
export function undoable(doc: Document, accountId: string): Batch[] {
  return undoSteps(doc, accountId).undo;
}

// ---------------------------------------------------------------------------
// Conflict

export type UndoConflict =
  /** The batch has no single, real actor to attribute it to — a
   * `LOCAL_ACTOR`-stamped batch (pre-account data) or a mixed one — so there
   * is nobody's undo this could be. */
  | { kind: 'unattributed' }
  /** A later batch by a DIFFERENT actor changed what this undo would remove, removed or brought back what it
   * would change, or wrote a field it would put back (ADR-0053 §3, narrowed 2026-11-27) — undo refuses rather
   * than silently overwriting a colleague's change. `element` is the thing they changed. */
  | { kind: 'later-change'; batchId: string; label: string; actor: string; at: number; element: string }
  /** ADR-0053 §3 — "You undo your own changes": the batch is somebody else's,
   * checked against the account asking to undo (or redo) it. */
  | { kind: 'not-yours'; actor: string }
  /** ADR-0053 §1 — reviving this batch's tombstoned element would land it
   * where something else now stands (the same check `check_edge_l0` runs for
   * an ordinary add, re-run here for the edge kinds this client revives).
   * `taken` is the rack unit it would go back to and what stands there now;
   * absent when an end of the edge is gone. */
  | { kind: 'revive-refused'; element: string; reason: string; taken?: { rack: string; positionU: number; by: string } }
  /** The batch set a field on a recorded plan or one of its steps: a recorded plan is
   * history as written and is never reversed. */
  | { kind: 'recorded-plan'; element: string };

/** Every element `batch` touched: each op's own element, plus — when that
 * element is (or was) an edge — its two endpoints. Read for a colleague's later batch, so that attaching
 * something to a thing this undo would remove is seen as touching it. */
function touchedElements(doc: Document, batch: Batch, withoutFieldWrites = false): Set<string> {
  const out = new Set<string>();
  const addEdgeAndEndpoints = (edgeId: string, from?: string, to?: string): void => {
    out.add(edgeId);
    if (from !== undefined && to !== undefined) {
      out.add(from);
      out.add(to);
      return;
    }
    const edge = findEdge(doc, edgeId);
    if (edge) {
      out.add(edge.from);
      out.add(edge.to);
    }
  };
  for (const op of batch.ops) {
    switch (op.type) {
      case 'add_node':
        out.add(op.node);
        break;
      case 'add_edge':
        addEdgeAndEndpoints(op.edge, op.from, op.to);
        break;
      case 'set_field':
        if (!withoutFieldWrites) addEdgeAndEndpoints(op.element);
        break;
      case 'tombstone':
      case 'revive':
        addEdgeAndEndpoints(op.element);
        break;
    }
  }
  return out;
}

/** What reversing `batch` removes: everything it added or brought back. */
function removedByReversing(batch: Batch): Set<string> {
  const out = new Set<string>();
  for (const op of batch.ops) {
    if (op.type === 'add_node') out.add(op.node);
    else if (op.type === 'add_edge') out.add(op.edge);
    else if (op.type === 'revive') out.add(op.element);
  }
  return out;
}

/** The first element `batch` sets a field on that is a recorded plan, or a step of one. */
function recordedPlanTouched(doc: Document, batch: Batch): string | undefined {
  for (const op of batch.ops) {
    if (op.type !== 'set_field') continue;
    const node = findNode(doc, op.element);
    if (!node) continue;
    const kind = parseNodeId(node.id).kind;
    let plan = kind === 'MaintenancePlan' ? node : undefined;
    if (kind === 'PlanStep') {
      const from = edgesIn(doc, node.id, 'HasStep')[0]?.from;
      plan = from === undefined ? undefined : findNode(doc, from);
    }
    if (plan && asString(fieldValue(plan.fields, 'MaintenancePlan.stage')) === 'recorded') return op.element;
  }
  return undefined;
}

/** The wall-clock millisecond a ulid was minted at — its top 48 bits
 * (`ulid.ts`'s own layout doc), used here to give a conflicting batch a time
 * without `Batch` carrying one of its own. */
function ulidTimestampMs(id: string): number {
  return Number(decodeUlid(id) >> 80n);
}

/** The elements `batch`'s own ops name, an edge's ends not included. */
function directElements(batch: Batch): Set<string> {
  const out = new Set<string>();
  for (const op of batch.ops) {
    if (op.type === 'add_node') out.add(op.node);
    else if (op.type === 'add_edge') out.add(op.edge);
    else out.add(op.element);
  }
  return out;
}

/** The fields `batch` wrote, as `element` and `key` joined: "the same property of the same object". */
function fieldWrites(batch: Batch): Set<string> {
  const out = new Set<string>();
  for (const op of batch.ops) if (op.type === 'set_field') out.add(`${op.element}\u0000${op.key}`);
  return out;
}

/** The first thing in `later`, a colleague's change, that this undo cannot go past, or `undefined`.
 *  - It changed, moved, removed or attached something to a thing this undo would remove.
 *  - It removed or brought back a thing this undo changes or brings back.
 *  - It wrote a field this undo would put back, unless a live session leaves that field alone and says so. */
function laterHit(
  doc: Document,
  later: Batch,
  removed: ReadonlySet<string>,
  direct: ReadonlySet<string>,
  written: ReadonlySet<string>,
  skipFields: boolean,
): string | undefined {
  for (const op of later.ops) {
    if (op.type === 'set_field') {
      if (removed.has(op.element)) return op.element;
      if (!skipFields && written.has(`${op.element}\u0000${op.key}`)) return op.element;
    } else if (op.type === 'tombstone' || op.type === 'revive') {
      if (direct.has(op.element)) return op.element;
    }
  }
  // Anything attached to a thing this undo would remove, however it is joined.
  for (const el of touchedElements(doc, later, true)) if (removed.has(el)) return el;
  return undefined;
}

/** Would undoing (or redoing) `batchId` conflict? `undefined` when it would
 * not. `requestingActor`, when given, is the account asking to undo (or
 * redo) the batch — ADR-0053 §3's "you undo your own changes", checked here
 * rather than only in `undoable`'s list-building so a direct call (not just
 * the chip's own candidate list) is refused too. Omitted, the check is
 * skipped — a caller that has not settled who is asking (or is checking a
 * batch's OWN standing, not a specific request to reverse it) gets the
 * older, ownership-blind answer. */
export function conflict(
  doc: Document,
  batchId: string,
  requestingActor?: string,
  /** Live sessions: another person's later field write does not refuse the undo; that field is skipped instead.
   * A field written on something the undo would remove still refuses. */
  opts?: { skipChangedFields?: boolean; anyLater?: boolean },
): UndoConflict | undefined {
  const batch = doc.batches.find((b) => b.id === batchId);
  if (!batch) throw new UnknownReferenceError(batchId, 'a batch');

  const actor = batchActor(doc, batch);
  if (actor === undefined || actor === LOCAL_ACTOR) {
    return { kind: 'unattributed' };
  }

  if (requestingActor !== undefined && requestingActor !== actor) {
    return { kind: 'not-yours', actor };
  }

  const recorded = recordedPlanTouched(doc, batch);
  if (recorded !== undefined) return { kind: 'recorded-plan', element: recorded };

  // ADR-0053 §3 (the narrower rule, 2026-11-27): a colleague's later change refuses this undo only when taking the
  // change back would take their work with it or write over it. What they did to the things around yours does not
  // count: the rack a device of yours stands in, the port a cable of yours plugs into.
  const removed = removedByReversing(batch);
  const direct = directElements(batch);
  const written = fieldWrites(batch);
  const skipFields = opts?.skipChangedFields === true;
  const index = doc.batches.indexOf(batch);
  for (const later of doc.batches.slice(index + 1)) {
    const laterActor = batchActor(doc, later);
    // Undo passes over its author's own later work, which is theirs to lose. Putting back a colleague's change
    // (sign-off d49) does not: their later work depends on it as much as anyone's does.
    if (laterActor === undefined || (laterActor === actor && opts?.anyLater !== true)) continue;
    const hit = laterHit(doc, later, removed, direct, written, skipFields);
    if (hit !== undefined) {
      return {
        kind: 'later-change',
        batchId: later.id,
        label: later.label,
        actor: laterActor,
        at: ulidTimestampMs(later.id),
        element: hit,
      };
    }
  }
  return undefined;
}

function conflictMessage(c: UndoConflict): string {
  switch (c.kind) {
    case 'unattributed':
      return 'this change has no single account to attribute it to and cannot be undone';
    case 'later-change':
      return `"${c.label}" (by ${c.actor}) touched the same element afterwards — undo refuses rather than overwrite it`;
    case 'not-yours':
      return `this change is ${c.actor}'s, not yours to undo`;
    case 'revive-refused':
      return `undo refused: ${c.reason}`;
    case 'recorded-plan':
      return 'a recorded plan is history as written and cannot be undone';
  }
}

export class UndoConflictError extends Error {
  readonly conflict: UndoConflict;
  constructor(conflict: UndoConflict) {
    super(conflictMessage(conflict));
    this.name = 'UndoConflictError';
    this.conflict = conflict;
  }
}

// ---------------------------------------------------------------------------
// Reversal

/** `crates/fathom-graph/src/op.rs`'s `LABEL_MAX_BYTES`, mirrored rather than
 * imported (it is `pub(crate)`, not part of the schema or the wire): the
 * bound a batch label is refused past, so "undo of <label>"/"redo of
 * <label>" never mints a label the engine would refuse. */
export const LABEL_MAX_BYTES = 60;

/** Cut `s` at `maxBytes` UTF-8 bytes, on a character boundary — never
 * mid-codepoint. */
export function truncateUtf8(s: string, maxBytes: number = LABEL_MAX_BYTES): string {
  const encoder = new TextEncoder();
  // Every UTF-16 unit is at least one byte, so nothing past `maxBytes` units can fit.
  let end = Math.min(s.length, maxBytes);
  while (end > 0 && encoder.encode(s.slice(0, end)).length > maxBytes) {
    end -= 1;
  }
  // Never leave half of a surrogate pair.
  const last = end > 0 ? s.charCodeAt(end - 1) : 0;
  if (last >= 0xd800 && last <= 0xdbff) end -= 1;
  return s.slice(0, end);
}

function markAbsent(doc: Document, elementId: string, at: number): Document {
  if (findNode(doc, elementId)) {
    return { ...doc, nodes: doc.nodes.map((n) => (n.id === elementId ? { ...n, absentSince: at } : n)) };
  }
  return { ...doc, edges: doc.edges.map((e) => (e.id === elementId ? { ...e, absentSince: at } : e)) };
}

function markLive(doc: Document, elementId: string): Document {
  if (findNode(doc, elementId)) {
    return { ...doc, nodes: doc.nodes.map((n) => (n.id === elementId ? { ...n, absentSince: undefined } : n)) };
  }
  return { ...doc, edges: doc.edges.map((e) => (e.id === elementId ? { ...e, absentSince: undefined } : e)) };
}

/** `set_field` -> `set_field`, restoring the prior presence and value from
 * `doc.history`: `op`'s own provenance record names what it superseded, and
 * that entry — archived by the very write this is undoing — is what comes
 * back. The reversal is itself an ordinary field write: a fresh provenance
 * record, `supersedes` chained onto whatever is CURRENTLY live, and the
 * entry it replaces archived in turn (`archiveField`), so a redo of this
 * undo has its own prior value to find later. No prior entry (the field's
 * very first assertion) reverses to `'unknown'` — the slot removed
 * entirely, matching `fathom-graph::clear_field`'s own result when nothing
 * was there to restore. */
function reverseSetField(
  doc: Document,
  actor: string,
  now: number,
  op: Extract<Op, { type: 'set_field' }>,
): { doc: Document; op: Op } {
  const supersedes = doc.provenance.find((p) => p.id === op.prov)?.supersedes;
  let restoredPresence: FieldPresence | 'unknown' = 'unknown';
  let restoredValue: CanonValue | undefined;
  if (supersedes !== undefined) {
    const record = doc.history.find((h) => h.element === op.element && h.field === op.key);
    const entry = record?.entries.find((e) => e.prov === supersedes);
    if (entry) {
      restoredPresence = entry.presence;
      restoredValue = entry.value;
    }
  }

  const node = findNode(doc, op.element);
  const edge = node ? undefined : findEdge(doc, op.element);
  const fields = node?.fields ?? edge?.fields;
  if (!fields) throw new UnknownReferenceError(op.element, 'a node or edge');
  const existing = fields[op.key];

  const prov = assertHand(doc, { assertedAt: now, assertedBy: actor, supersedes: existing?.prov });
  let working = existing !== undefined ? archiveField(prov.doc, op.element, op.key, existing) : prov.doc;

  let newFields: Record<string, FieldEntry>;
  if (restoredPresence === 'unknown') {
    const rest: Record<string, FieldEntry> = { ...fields };
    delete rest[op.key];
    newFields = rest;
    working = appendHistory(working, op.element, op.key, { presence: 'unknown', prov: prov.id });
  } else {
    const entry: FieldEntry =
      restoredPresence === 'set'
        ? { presence: 'set', prov: prov.id, value: restoredValue }
        : { presence: 'absent', prov: prov.id };
    newFields = { ...fields, [op.key]: entry };
  }

  working = node
    ? replaceNode(working, op.element, (n) => ({ ...n, fields: newFields }))
    : replaceEdge(working, op.element, (e) => ({ ...e, fields: newFields }));

  return {
    doc: working,
    op: { type: 'set_field', element: op.element, key: op.key, presence: restoredPresence, prov: prov.id },
  };
}

const isAbsent = (doc: Document, id: string): boolean => (findNode(doc, id) ?? findEdge(doc, id))?.absentSince !== undefined;

/** `undefined` op: nothing to reverse (an add already tombstoned by a later batch of the same actor). */
function reverseOp(doc: Document, actor: string, now: number, op: Op): { doc: Document; op?: Op } {
  switch (op.type) {
    case 'add_node':
      if (isAbsent(doc, op.node)) return { doc };
      return { doc: markAbsent(doc, op.node, now), op: { type: 'tombstone', element: op.node, at: now, by: actor } };
    case 'add_edge':
      if (isAbsent(doc, op.edge)) return { doc };
      return { doc: markAbsent(doc, op.edge, now), op: { type: 'tombstone', element: op.edge, at: now, by: actor } };
    case 'set_field':
      return reverseSetField(doc, actor, now, op);
    case 'tombstone':
      // ADR-0053 §1 — revive re-runs the same containment check an add does.
      // The client, not a live `fathom-graph::Graph`, is what writes the
      // saved document on this path, so that check has to be run here too —
      // `refuseIfReviveConflicts`, called once `reverseBatch` has the whole
      // batch's final state to check against.
      return { doc: markLive(doc, op.element), op: { type: 'revive', element: op.element, at: now, by: actor } };
    case 'revive':
      return { doc: markAbsent(doc, op.element, now), op: { type: 'tombstone', element: op.element, at: now, by: actor } };
  }
}

/** `MountedIn`'s own `position_u`/`height_u` run, live edges into `rackId`
 * only (`edgesIn` already excludes a tombstoned edge). Mirrors
 * `commands.ts`'s own `occupiedRanges`, which is private to that module —
 * duplicated rather than exported for one caller, the same tradeoff this
 * file's header already makes for `archiveField`'s siblings. */
function overlappingMountedIn(doc: Document, rackId: string, edgeId: string, positionU: number, heightU: number): GraphEdge | undefined {
  const top = positionU + heightU - 1;
  return edgesIn(doc, rackId, 'MountedIn').find((other) => {
    if (other.id === edgeId) return false;
    const otherFields = readMountedInFields(other);
    if (otherFields.positionU === undefined) return false;
    const otherTop = otherFields.positionU + (otherFields.heightU ?? 1) - 1;
    return positionU <= otherTop && otherFields.positionU <= top;
  });
}

/** ADR-0053 §1 — the containment/cardinality check a revived edge must pass
 * "so a revived edge passes only if nothing replaced it", checked against
 * `doc` AFTER the whole batch's reversal has been built (so an edge and the
 * node it depends on, tombstoned and revived together by the same batch —
 * `removeChassis`'s own shape — see each other as live, not as they stood
 * mid-reversal).
 *
 * Two checks, not the general one `fathom-graph::check_edge_l0` runs,
 * because the client has no generated cardinality/class table for edge kinds
 * to check against generically (`schema/generated/ir_types.ts` carries the
 * kind lists, not the bounds) — narrowed to what this client's own writers
 * can revive:
 *   1. Both endpoints must currently stand. An edge cannot be live over a
 *      dead node — `notes.ts`'s own `addNote` already refuses to draw
 *      `HasNote` from a tombstoned owner; a revive is the one write that can
 *      otherwise land one anyway.
 *   2. `MountedIn` re-runs `placeChassis`'s own no-overlap rule: a revived
 *      slot is refused if the rack unit run it names has since been retaken.
 */
function refuseIfReviveConflicts(doc: Document, edgeId: string): UndoConflict | undefined {
  const edge = findEdge(doc, edgeId);
  if (!edge) return undefined; // a revived NODE, not an edge — nothing to check here
  const from = findNode(doc, edge.from);
  const to = findNode(doc, edge.to);
  if (!from || from.absentSince !== undefined || !to || to.absentSince !== undefined) {
    return { kind: 'revive-refused', element: edgeId, reason: `"${edgeId}" would stand over an element that is gone` };
  }

  if (parseEdgeId(edgeId).kind === 'MountedIn') {
    const fields = readMountedInFields(edge);
    if (fields.positionU !== undefined) {
      const collision = overlappingMountedIn(doc, edge.to, edgeId, fields.positionU, fields.heightU ?? 1);
      if (collision) {
        return {
          kind: 'revive-refused',
          element: edgeId,
          reason: `U${fields.positionU} in rack "${edge.to}" is occupied by "${collision.from}"`,
          taken: { rack: edge.to, positionU: fields.positionU, by: collision.from },
        };
      }
    }
  }
  return undefined;
}

/** Who else wrote this field in a later batch, the last of them; `undefined` when nobody else has. */
function changedByOther(doc: Document, target: Batch, actor: string, op: Extract<Op, { type: 'set_field' }>): string | undefined {
  const from = doc.batches.indexOf(target);
  for (let i = doc.batches.length - 1; i > from; i -= 1) {
    const later = doc.batches[i]!;
    const by = batchActor(doc, later);
    if (by === undefined || by === actor) continue;
    if (later.ops.some((o) => o.type === 'set_field' && o.element === op.element && o.key === op.key)) return by;
  }
  return undefined;
}

export interface SkippedField {
  element: string;
  key: string;
  /** The account that last wrote it since. */
  by: string;
}

function reverseBatch(
  doc: Document,
  batchId: string,
  opts: { actor: string; now: number },
  prefix: 'undo' | 'redo' | 'put back',
  skipped?: SkippedField[],
): Document {
  const target = doc.batches.find((b) => b.id === batchId);
  if (!target) throw new UnknownReferenceError(batchId, 'a batch');

  const { actor, now } = opts;

  // A put back is anyone's change, so whose it is is not asked; every later change to the same things refuses it.
  const c =
    prefix === 'put back'
      ? conflict(doc, batchId, undefined, { anyLater: true })
      : conflict(doc, batchId, actor, { skipChangedFields: skipped !== undefined });
  if (c) throw new UndoConflictError(c);

  let working = doc;
  const ops: Op[] = [];
  const revivedEdgeIds: string[] = [];
  for (const op of [...target.ops].reverse()) {
    if (skipped && op.type === 'set_field') {
      const by = changedByOther(doc, target, actor, op);
      if (by !== undefined) {
        skipped.push({ element: op.element, key: op.key, by });
        continue;
      }
    }
    const r = reverseOp(working, actor, now, op);
    working = r.doc;
    if (!r.op) continue;
    ops.push(r.op);
    if (r.op.type === 'revive') revivedEdgeIds.push(r.op.element);
  }

  // ADR-0053 §1 — checked once, against the batch's FULL final state: an
  // element this same batch both revives (a node) and re-attaches (an edge
  // onto it) must see the node as already live, not as it stood mid-reversal.
  for (const edgeId of revivedEdgeIds) {
    const revived = refuseIfReviveConflicts(working, edgeId);
    if (revived) throw new UndoConflictError(revived);
  }

  if (skipped && ops.length === 0) return doc; // every part was someone else's now
  const label = truncateUtf8(`${prefix} of ${target.label}`, LABEL_MAX_BYTES);
  const batch: Batch = { id: newUlid(now), label, ops, reverses: target.id };
  return withBatch(working, batch);
}

/** A new batch of reversing ops, in reverse order — add becomes tombstone,
 * set_field becomes set_field to the prior presence and value, tombstone
 * becomes revive — labelled "undo of <label>", `reverses` set to the batch
 * it reverses. Refuses (`UndoConflictError`): per `conflict`'s rules (`opts.actor`
 * checked against the batch's own — ADR-0053 §3), or per
 * `refuseIfReviveConflicts` for a revived edge that would land somewhere
 * something else now stands. */
export function undo(doc: Document, batchId: string, opts: { actor: string; now: number }): Document {
  return reverseBatch(doc, batchId, opts, 'undo');
}

/** Redo: the undo of the undo — same mechanism, labelled "redo of <label>". */
export function redo(doc: Document, undoBatchId: string, opts: { actor: string; now: number }): Document {
  return reverseBatch(doc, undoBatchId, opts, 'redo');
}

/** Sign-off d49: a Steward puts back a colleague's change, as a new change naming whose it reverses
 * ("put back of <label>", `reverses` set). Refused, by name, where any later change touches the same things, and
 * as Undo is for a recorded plan or a change no single account made. The server lets only a Steward of the
 * design's folder save it. */
export function putBack(doc: Document, batchId: string, opts: { actor: string; now: number }): Document {
  return reverseBatch(doc, batchId, opts, 'put back');
}

/** `undo` for a live design: a field another person has written since is left
 * as it is and named in `skipped`. `doc` comes back unchanged when nothing was
 * left to undo. */
export function undoSkipping(
  doc: Document,
  batchId: string,
  opts: { actor: string; now: number },
): { doc: Document; skipped: SkippedField[] } {
  const skipped: SkippedField[] = [];
  return { doc: reverseBatch(doc, batchId, opts, 'undo', skipped), skipped };
}

export function redoSkipping(
  doc: Document,
  undoBatchId: string,
  opts: { actor: string; now: number },
): { doc: Document; skipped: SkippedField[] } {
  const skipped: SkippedField[] = [];
  return { doc: reverseBatch(doc, undoBatchId, opts, 'redo', skipped), skipped };
}
