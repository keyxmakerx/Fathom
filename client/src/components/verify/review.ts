// A finished count, read against the design as it is now (ADR-0094 decisions 3 to 5), and what
// accepting it does to the design. Pure.
//
// The server holds only what was scanned, bucketed on the phone. At the desk the buckets are read
// again from the design as it stands: "Somewhere else" says where the records put the thing today,
// and "Not seen" is what the scope expects minus what the count met (the server has no "missing"
// bucket). Accepting adds notes through the ordinary document functions, folded into ONE undo
// step, as accepting a cable correction does (`inventory/corrections.ts`).

import { batchLabel } from '../../document/batchLabel';
import type { CountView, ScanView } from '../../api/counts';
import { foldFrom } from '../../document/freeform';
import { chassisOfCard } from '../../document/cards';
import { edgesIn, edgesOut, findNode, isNodeOfKind, type Document } from '../../document/model';
import { addNote } from '../../document/notes';
import { makeCounter, scopeOf, type CountScope, type CounterContext, type Expected } from './classify';

type Actor = { actor?: string };

export interface FoundRow {
  node: string;
  title: string;
  where: string;
  by: string;
  at: number;
}

export interface ElsewhereRow extends FoundRow {
  /** Where the records put it now. */
  recordsSay: string;
  /** The node a note can hang off, or null for a kind that takes none. */
  noteOn: string | null;
}

export interface UnknownRow {
  id: string;
  read: string;
  by: string;
  at: number;
}

export interface NotSeenRow {
  node: string;
  title: string;
  kind: Expected['kind'];
  serial: string | null;
  recordsSay: string;
  noteOn: string | null;
}

export interface Review {
  scope: CountScope;
  /** What the scope is called: the rack's label, the store's name, the site's name. */
  label: string;
  /** False when the scope node has gone from the design. */
  scopeExists: boolean;
  found: FoundRow[];
  elsewhere: ElsewhereRow[];
  unknown: UnknownRow[];
  notSeen: NotSeenRow[];
  /** Reads of something already counted, said once. */
  repeats: number;
}

export const SCOPE_NODE_KIND = { rack: 'Rack', store: 'Store', site: 'Premises' } as const;

/** The node a note about `id` can hang off. Notes belong to a Device, Rack, Cable, Port or stock item
 * (`Notable`): a chassis is noted on its Device, a card or supply on its chassis's Device, and a shelf
 * or panel on the rack it is in. Null where nothing can take one (a store, a thing on a wall). */
export function noteOwner(doc: Document, id: string): string | null {
  const alive = (x: string | undefined): x is string => x !== undefined && findNode(doc, x)?.absentSince === undefined && findNode(doc, x) !== undefined;
  const deviceOf = (chassis: string): string | null => {
    const d = edgesIn(doc, chassis, 'HasChassis')[0]?.from;
    return alive(d) ? d : null;
  };
  if (!alive(id)) return null;
  if (isNodeOfKind(id, 'Device') || isNodeOfKind(id, 'Rack') || isNodeOfKind(id, 'Cable') || isNodeOfKind(id, 'PhysicalPort') || isNodeOfKind(id, 'StockItem')) return id;
  if (isNodeOfKind(id, 'Chassis')) return deviceOf(id);
  if (isNodeOfKind(id, 'Card')) {
    const c = chassisOfCard(doc, id);
    return c ? deviceOf(c) : null;
  }
  if (isNodeOfKind(id, 'PowerSupply')) {
    const c = edgesIn(doc, id, 'FittedIn')[0]?.from;
    return c ? deviceOf(c) : null;
  }
  if (isNodeOfKind(id, 'PassiveNode')) {
    const shelf = edgesOut(doc, id, 'SitsOn')[0]?.to;
    const mounted = edgesOut(doc, shelf ?? id, 'MountedIn')[0]?.to;
    return alive(mounted) ? mounted : null;
  }
  return null;
}

/** The count's scans as buckets, read against `doc` now. Repeats collapse; a thing scanned twice is listed once. */
export function reviewCount(doc: Document, count: CountView, ctx: CounterContext): Review | null {
  const scope = scopeOf(count);
  if (scope === null) return null;
  const counter = makeCounter(doc, scope, ctx);
  const scans: ScanView[] = count.scans ?? [];
  const found = new Map<string, FoundRow>();
  const elsewhere = new Map<string, ElsewhereRow>();
  const unknown: UnknownRow[] = [];
  let repeats = 0;
  for (const s of scans) {
    if (s.bucket === 'repeat') {
      repeats += 1;
      continue;
    }
    // Gone from the design since it was scanned: nothing to compare, so it stays with what Fathom does not know.
    const gone = s.node !== null && (findNode(doc, s.node) === undefined || findNode(doc, s.node)?.absentSince !== undefined);
    if (s.bucket === 'unknown' || s.node === null || gone) {
      unknown.push({ id: s.id, read: s.read, by: s.scannedByName, at: s.createdAt });
      continue;
    }
    const base: FoundRow = { node: s.node, title: counter.title(s.node), where: counter.where(s.node), by: s.scannedByName, at: s.createdAt };
    if (found.has(s.node) || elsewhere.has(s.node)) {
      repeats += 1;
      continue;
    }
    // The bucket is what the phone saw; if the records have moved since, the desk says what they say now.
    if (counter.inScope(s.node)) found.set(s.node, base);
    else elsewhere.set(s.node, { ...base, recordsSay: counter.where(s.node), noteOn: noteOwner(doc, s.node) });
  }
  const met = new Set([...found.keys(), ...elsewhere.keys()]);
  const notSeen: NotSeenRow[] = counter.expected
    .filter((e) => !met.has(e.id))
    .map((e) => ({ node: e.id, title: e.title, kind: e.kind, serial: e.serial, recordsSay: counter.where(e.id), noteOn: noteOwner(doc, e.id) }));
  const scopeExists = findNode(doc, scope.id) !== undefined && findNode(doc, scope.id)?.absentSince === undefined;
  return { scope, label: counter.label, scopeExists, found: [...found.values()], elsewhere: [...elsewhere.values()], unknown, notSeen, repeats };
}

/** The key a row is ticked by. */
export const elsewhereKey = (node: string): string => `elsewhere:${node}`;
export const missingKey = (node: string): string => `missing:${node}`;

/** The history line an acceptance leaves. */
export const acceptedCountLabel = (label: string): string => batchLabel(`accepted the count of ${label}`);

/** "2026-11-30", the day (UTC) a scan was made. */
const dayOf = (ms: number): string => new Date(ms).toISOString().slice(0, 10);

const cap = (s: string, max: number): string => (s.length > max ? `${s.slice(0, max - 1)}…` : s);

/** The note "Somewhere else" leaves on the item. */
export const elsewhereNote = (label: string, row: Pick<ElsewhereRow, 'at' | 'by'>): string => `Seen in ${cap(label, 80)} on ${dayOf(row.at)} by ${cap(row.by, 60)}`;

/** The note a "missing" mark leaves, until "queued for removal" exists (ADR-0094 decision 4). */
export const missingNote = (label: string, count: Pick<CountView, 'createdAt' | 'startedByName'>): string =>
  `Not seen in the count of ${cap(label, 80)} on ${dayOf(count.createdAt)}, counted by ${cap(count.startedByName, 60)}`;

export interface Picks {
  /** `elsewhereKey(node)` and `missingKey(node)` for each row ticked. */
  ticked: ReadonlySet<string>;
}

/** The rows `picks` would act on that no note can be hung on (nothing is written for them). */
export function untakable(review: Review, picks: Picks): string[] {
  return [
    ...review.elsewhere.filter((r) => picks.ticked.has(elsewhereKey(r.node)) && r.noteOn === null).map((r) => r.title),
    ...review.notSeen.filter((r) => picks.ticked.has(missingKey(r.node)) && r.noteOn === null).map((r) => r.title),
  ];
}

/**
 * `doc` with the ticked rows applied as notes, as ONE undo step called "accepted the count of <scope>".
 * Throws what the document commands throw. With nothing to write it returns `doc` itself.
 */
export function applyCount(doc: Document, count: Pick<CountView, 'createdAt' | 'startedByName'>, review: Review, picks: Picks, opts?: Actor): Document {
  const before = doc.batches.length;
  let working = doc;
  const written = new Set<string>();
  const write = (owner: string | null, lead: string, text: string) => {
    if (owner === null) return;
    const key = `${owner}|${lead}${text}`;
    if (written.has(key)) return;
    written.add(key);
    working = addNote(working, owner, { text: `${lead}${text}`, how: 'typed', actor: opts?.actor });
  };
  // A card, supply or shelf is noted on the thing that holds it, so the note names it.
  const lead = (node: string, owner: string | null, title: string): string => (owner === null || owner === node || isNodeOfKind(node, 'Chassis') ? '' : `${title}: `);
  for (const r of review.elsewhere) {
    if (picks.ticked.has(elsewhereKey(r.node))) write(r.noteOn, lead(r.node, r.noteOn, r.title), elsewhereNote(review.label, r));
  }
  for (const r of review.notSeen) {
    if (picks.ticked.has(missingKey(r.node))) write(r.noteOn, lead(r.node, r.noteOn, r.title), missingNote(review.label, count));
  }
  if (working.batches.length === before) return doc;
  const folded = foldFrom(working, before);
  const last = folded.batches[folded.batches.length - 1];
  if (!last || folded.batches.length === before) return folded;
  return { ...folded, batches: [...folded.batches.slice(0, -1), { ...last, label: acceptedCountLabel(review.label) }] };
}
