// Sign-off d49 — the Trail's filters, its plan view and what "Show on canvas" draws. Pure: the
// panel (`Trail.tsx`) only draws what these return.
//
// Filters: who made a change, when, what kind of thing it touched, what it was on (a device and
// its ports, or a rack) and the plan whose window it fell in. The plan view groups a plan's
// changes under the step that was live when each was made, with the outcome the person wrote;
// Fathom never infers one.

import { LOCAL_ACTOR, edgesIn, findEdge, findNode, parseNodeId, type Batch, type Document, type Op } from '../../document/model';
import { listPlans, type Plan, type PlanStep } from '../../document/plans';
import { elementName } from '../../document/liveDoc';
import { batchActor } from '../../document/undo';
import { batchWhenMs } from './trail';

/** What kind of thing a change touched. Logins are not here: they live in the vault, never in a design's trail. */
export type TrailKind = 'devices' | 'cables' | 'addresses' | 'docs' | 'plans' | 'other';

export const KIND_WORDS: Record<TrailKind, string> = {
  devices: 'Devices and racks',
  cables: 'Cables',
  addresses: 'Addresses and VLANs',
  docs: 'Docs and notes',
  plans: 'Plans and issues',
  other: 'Everything else',
};

export type TrailWhen = 'today' | 'week';

export const WHEN_WORDS: Record<TrailWhen, string> = { today: 'Today', week: 'Last 7 days' };

export interface TrailFilter {
  /** An account id, or `'local'` for changes no single account made. */
  who: string | null;
  when: TrailWhen | null;
  what: TrailKind | null;
  /** A device or rack id: changes to it and to what is on it. */
  on: string | null;
  /** A plan id: changes made in its window. */
  plan: string | null;
}

export const NO_FILTER: TrailFilter = { who: null, when: null, what: null, on: null, plan: null };

export function isFiltered(f: TrailFilter): boolean {
  return f.who !== null || f.when !== null || f.what !== null || f.on !== null || f.plan !== null;
}

const KIND_OF: Record<string, TrailKind> = {};
for (const k of ['Device', 'Chassis', 'Card', 'PhysicalPort', 'PowerSupply', 'Interface', 'AggregateInterface', 'LogicalUnit', 'RethInterface', 'TunnelInterface', 'PassiveNode', 'Rack', 'Container', 'PublishedPort', 'StockItem', 'Store', 'StockLevel', 'Room', 'Surface', 'Premises', 'Site'])
  KIND_OF[k] = 'devices';
for (const k of ['Cable', 'CableRun', 'CableTie', 'Line', 'PathSegment']) KIND_OF[k] = 'cables';
for (const k of ['Address', 'AddressObject', 'AddressSet', 'Vlan', 'IpamAddress', 'IpamAggregate', 'IpamPrefix', 'IpamRange', 'IpamReservation', 'IpamVlan', 'IpamVlanGroup', 'IpamVrf', 'IpamAsn', 'IpamAsnRange', 'IpamRouteTarget'])
  KIND_OF[k] = 'addresses';
for (const k of ['Doc', 'DocFile', 'DocLink', 'Note', 'Capture', 'Label']) KIND_OF[k] = 'docs';
for (const k of ['MaintenancePlan', 'PlanStep', 'Issue', 'IssueStep']) KIND_OF[k] = 'plans';

function opElement(op: Op): string {
  return op.type === 'add_node' ? op.node : op.type === 'add_edge' ? op.edge : op.element;
}

/** The places everything stands in: an edge to or from one says where a thing is, not that the place changed. */
const PLACES = new Set(['Premises', 'Site']);

/** The nodes an element stands for: itself, or both ends of an edge, leaving out the premises and site around them. */
function nodesOf(doc: Document, id: string): string[] {
  const edge = findEdge(doc, id);
  if (edge) return [edge.from, edge.to].filter((n) => !PLACES.has(kindName(n) ?? ''));
  return findNode(doc, id) ? [id] : [];
}

function kindName(id: string): string | null {
  try {
    return parseNodeId(id).kind;
  } catch {
    return null;
  }
}

/** The kinds of thing a batch touched, by its ops. */
export function kindsOf(doc: Document, batch: Batch): Set<TrailKind> {
  const out = new Set<TrailKind>();
  for (const op of batch.ops) {
    for (const node of nodesOf(doc, opElement(op))) {
      const kind = kindName(node);
      out.add(kind === null ? 'other' : (KIND_OF[kind] ?? 'other'));
    }
  }
  if (out.size === 0) out.add('other');
  return out;
}

/** The device or rack an element is on: a port's device, a chassis's device, a rack itself. Removed things count. */
export function anchorOf(doc: Document, id: string): string | null {
  for (const node of nodesOf(doc, id)) {
    const a = anchorOfNode(doc, node);
    if (a !== null) return a;
  }
  return null;
}

function anchorOfNode(doc: Document, node: string): string | null {
  let cur: string | null = node;
  for (let hop = 0; cur !== null && hop < 5; hop += 1) {
    const kind = kindName(cur);
    if (kind === 'Device' || kind === 'Rack') return cur;
    if (kind === 'Chassis') return edgesIn(doc, cur, 'HasChassis')[0]?.from ?? null;
    if (kind === 'PhysicalPort') cur = edgesIn(doc, cur, 'HasPort')[0]?.from ?? null;
    else if (kind === 'PowerSupply') cur = edgesIn(doc, cur, 'FittedIn')[0]?.from ?? null;
    else if (kind === 'Card') cur = edgesIn(doc, cur, 'HasCard')[0]?.from ?? null;
    else return null;
  }
  return null;
}

export function anchorsOf(doc: Document, batch: Batch): Set<string> {
  const out = new Set<string>();
  for (const op of batch.ops) {
    const a = anchorOf(doc, opElement(op));
    if (a !== null) out.add(a);
  }
  return out;
}

function startOfToday(now: number): number {
  const d = new Date(now);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** A plan's window as milliseconds; a side that does not read as a time is open. */
export function planWindow(plan: Pick<Plan, 'windowStart' | 'windowEnd'>): { start: number; end: number } | null {
  const at = (s: string) => {
    if (s.trim() === '') return null;
    const t = new Date(s).getTime();
    return Number.isFinite(t) ? t : null;
  };
  const start = at(plan.windowStart);
  const end = at(plan.windowEnd);
  if (start === null && end === null) return null;
  return { start: start ?? -Infinity, end: end ?? Infinity };
}

function inWindow(ms: number, w: { start: number; end: number } | null): boolean {
  return w !== null && ms >= w.start && ms <= w.end;
}

/** A batch that only keeps a plan's own record (a step marked done, the outcome written) is the plan, not a change it made. */
function planBookkeeping(doc: Document, batch: Batch): boolean {
  const kinds = kindsOf(doc, batch);
  return kinds.size === 1 && kinds.has('plans');
}

/** The batches the filter keeps, oldest first as the document holds them. `now` is a parameter so a test can fix it. */
export function filterBatches(doc: Document, f: TrailFilter, now: number = Date.now()): Batch[] {
  const plan = f.plan === null ? null : (listPlans(doc).find((p) => p.id === f.plan) ?? null);
  const window = plan === null ? null : planWindow(plan);
  const from = f.when === 'today' ? startOfToday(now) : f.when === 'week' ? now - 7 * 86_400_000 : -Infinity;
  return doc.batches.filter((batch) => {
    const ms = batchWhenMs(batch.id);
    if (ms < from) return false;
    if (f.who !== null) {
      const actor = batchActor(doc, batch);
      const who = actor === undefined || actor === LOCAL_ACTOR ? 'local' : actor;
      if (who !== f.who) return false;
    }
    if (f.what !== null && !kindsOf(doc, batch).has(f.what)) return false;
    if (f.on !== null && !anchorsOf(doc, batch).has(f.on)) return false;
    if (f.plan !== null && (!inWindow(ms, window) || planBookkeeping(doc, batch))) return false;
    return true;
  });
}

/** The choices each filter offers, read off the whole trail. */
export interface FilterChoices {
  who: { value: string; account: string | null }[];
  on: { value: string; name: string }[];
  plans: { value: string; title: string }[];
}

export function filterChoices(doc: Document): FilterChoices {
  const who = new Map<string, string | null>();
  const on = new Map<string, string>();
  for (const batch of doc.batches) {
    const actor = batchActor(doc, batch);
    const key = actor === undefined || actor === LOCAL_ACTOR ? 'local' : actor;
    if (!who.has(key)) who.set(key, key === 'local' ? null : key);
    for (const a of anchorsOf(doc, batch)) if (!on.has(a)) on.set(a, elementName(doc, a, false));
  }
  return {
    who: [...who].map(([value, account]) => ({ value, account })),
    on: [...on].map(([value, name]) => ({ value, name })).sort((a, b) => a.name.localeCompare(b.name)),
    plans: listPlans(doc)
      .filter((p) => planWindow(p) !== null)
      .map((p) => ({ value: p.id, title: p.title.trim() === '' ? 'An untitled plan' : p.title })),
  };
}

// ---------------------------------------------------------------------------
// The plan view

export interface PlanGroup {
  /** The step's label ("1", "3a"), or null for changes made in the window when no step was live. */
  step: string | null;
  /** What the step says it changes. */
  change: string;
  batches: Batch[];
}

/** Which step was live at `ms`: from the moment the step before it was marked done until it was marked done itself.
 * A step not marked done is live until the window ends. Null when every step was already done. */
export function liveStepAt(steps: readonly PlanStep[], ms: number): PlanStep | null {
  let after = -Infinity;
  for (const step of steps) {
    const done = step.doneAt.trim() === '' ? NaN : new Date(step.doneAt).getTime();
    const until = Number.isFinite(done) ? done : Infinity;
    if (ms > after && ms <= until) return step;
    if (!Number.isFinite(done)) return null;
    after = done;
  }
  return null;
}

/** A plan's changes, each under the step that was live when it was made, steps in order, then "Outside any step". */
export function planGroups(plan: Plan, batches: readonly Batch[]): PlanGroup[] {
  const groups = new Map<string, PlanGroup>();
  for (const s of plan.steps) groups.set(s.id, { step: s.label, change: s.change, batches: [] });
  const outside: PlanGroup = { step: null, change: '', batches: [] };
  for (const batch of batches) {
    const step = liveStepAt(plan.steps, batchWhenMs(batch.id));
    (step === null ? outside : groups.get(step.id)!).batches.push(batch);
  }
  return [...groups.values(), outside].filter((g) => g.batches.length > 0 || g.step !== null);
}

// ---------------------------------------------------------------------------
// Show on canvas

/** One change, as the canvas draws it: the things it touched that still stand, and the word on its tag. */
export interface TrailShowItem {
  batchId: string;
  elements: string[];
  word: string;
}

/** What "Show on canvas" hands the drawing, plus how many changes touched only things that are gone. */
export interface TrailShow {
  items: TrailShowItem[];
  gone: number;
}

const alive = (doc: Document, id: string) => {
  const n = findNode(doc, id);
  return n !== undefined && n.absentSince === undefined;
};

/** The filtered changes as tracked changes: added things solid, changed things marked, everything else faded. A thing a
 * change removed is not drawn any more; the count of such changes is said beside the drawing instead. */
export function trailShow(doc: Document, batches: readonly Batch[], whoOf: (batch: Batch) => string, clock: (ms: number) => string): TrailShow {
  const items: TrailShowItem[] = [];
  let gone = 0;
  for (const batch of batches) {
    const added = batch.ops.some((op) => op.type === 'add_node');
    const elements = [...new Set(batch.ops.flatMap((op) => nodesOf(doc, opElement(op))).filter((id) => alive(doc, id)))];
    if (elements.length === 0) {
      gone += 1;
      continue;
    }
    items.push({ batchId: batch.id, elements, word: `${added ? 'ADDED' : 'CHANGED'} · ${whoOf(batch)} ${clock(batchWhenMs(batch.id))}` });
  }
  return { items, gone };
}
