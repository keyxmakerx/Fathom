// What one save changed, and what restoring would change, read off two versions of a
// document in the browser (the server runs no checks). Used by the History panel.

import type { NodeKind } from '../../../schema/generated/ir_types';
import { elementName, NO_NAME } from './liveDoc';
import { emptyDocument, isNodeOfKind, readDeviceFields, type Batch, type Document, type GraphEdge, type GraphNode, type Op } from './model';

export interface SaveChange {
  /** One line: the labels of the changes this save carried. */
  summary: string;
  /** Element ids (nodes and cables) to outline on the canvas. */
  changed: string[];
}

function opElements(op: Op): string[] {
  switch (op.type) {
    case 'add_node':
      return [op.node];
    case 'add_edge':
      return [op.edge, op.from];
    case 'set_field':
    case 'tombstone':
    case 'revive':
      return [op.element];
  }
}

const isLive = (n: GraphNode) => n.absentSince === undefined;

const fmtNames = (names: string[]) => (names.length > 2 ? `${names.slice(0, 2).join(', ')} +${names.length - 2}` : names.join(', '));
const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "added nas-01, 1 cable": what changed between two versions, read off the live nodes. */
function summaryOf(before: Document, after: Document): string {
  const live = (d: Document) => new Map(d.nodes.filter(isLive).map((n) => [n.id, n]));
  const was = live(before);
  const now = live(after);
  const kindIds = (m: Map<string, GraphNode>, kind: NodeKind, other: Map<string, GraphNode>, inOther: boolean) =>
    [...m.keys()].filter((id) => isNodeOfKind(id, kind) && other.has(id) === inOther);
  const name = (d: Map<string, GraphNode>, id: string) => readDeviceFields(d.get(id)!).hostname || 'unnamed';
  const parts: string[] = [];

  const nouns: [NodeKind, string, string?][] = [['Cable', 'cable'], ['Rack', 'rack'], ['Surface', 'board']];
  for (const [verb, from, to] of [['added', was, now], ['removed', now, was]] as const) {
    const items = kindIds(to, 'Device', from, false).map((id) => name(to, id));
    for (const [kind, noun, plural] of nouns) {
      const n = kindIds(to, kind, from, false).length;
      if (n > 0) items.push(count(n, noun, plural));
    }
    if (items.length > 0) parts.push(`${verb} ${fmtNames(items)}`);
  }
  const renamedIds = new Set([...now.keys()].filter((id) => isNodeOfKind(id, 'Device') && was.has(id) && name(was, id) !== name(now, id)));
  const renamed = [...renamedIds].map((id) => `${name(was, id)} \u2192 ${name(now, id)}`);
  if (renamed.length > 0) parts.push(`renamed ${fmtNames(renamed)}`);
  const edited = [...now.keys()].filter((id) => was.has(id) && !renamedIds.has(id) && fieldKey(was.get(id)!) !== fieldKey(now.get(id)!));
  const edgeKey = (e: GraphEdge) => `${e.from}>${e.to}|${fieldKeyOf(e.fields)}`;
  const mounts = (d: Document) => new Map(d.edges.filter((e) => e.absentSince === undefined && e.id.startsWith('mounted-in:')).map((e) => [e.id, edgeKey(e)]));
  const mountsWas = mounts(before);
  const moved = [...mounts(after)].filter(([id, k]) => mountsWas.has(id) && mountsWas.get(id) !== k).length;
  if (moved > 0) parts.push(`moved ${count(moved, 'device')}`);
  if (edited.length > 0) parts.push(`edited ${edited.length === 1 ? editedOne(after, edited[0]!) : count(edited.length, 'item')}`);
  return parts.join(', ');
}

/** The one thing a save edited, by name: its device's hostname or its own name. A cable has neither and would be
 * named for the device at one end, so it is counted instead, as anything with no name is. */
function editedOne(doc: Document, id: string): string {
  if (isNodeOfKind(id, 'Cable')) return count(1, 'cable');
  const name = elementName(doc, id);
  return name === NO_NAME ? count(1, 'item') : name;
}

/** The batches `after` has that `before` lacks. `before` is `null` for the first save. `wordsOf` says a change
 * whose save drew nothing different; left out, that is its label as recorded. */
export function describeSave(before: Document | null, after: Document, wordsOf: (batch: Batch) => string = (batch) => batch.label): SaveChange {
  const known = new Set((before?.batches ?? []).map((b) => b.id));
  const fresh = after.batches.filter((b) => !known.has(b.id));
  const changed = [...new Set(fresh.flatMap((b) => b.ops.flatMap(opElements)))];
  const restored = fresh.find((b) => b.label.startsWith('Restored the save'));
  if (restored) return { summary: restored.label, changed };
  const drawn = summaryOf(before ?? emptyDocument(), after);
  if (drawn !== '') return { summary: drawn, changed };
  if (fresh.length === 0) return { summary: before === null ? 'Design created' : 'Saved with no drawn change', changed: [] };
  const labels = fresh.map(wordsOf);
  const shown = labels.slice(0, 2).join('; ');
  return { summary: labels.length > 2 ? `${shown}; +${labels.length - 2} more` : shown, changed };
}

/** The batches one save added, read off `doc`'s own log (#140): those after the save before's last batch
 * (`fromTail`, `null` for the first save) up to and including this save's (`toTail`). `null` when the log
 * cannot say (a tail it does not hold, or out of order), and History reads the two versions instead. */
export function batchesBetween(doc: Document, fromTail: string | null, toTail: string): Batch[] | null {
  const to = doc.batches.findIndex((b) => b.id === toTail);
  if (to < 0) return null;
  const from = fromTail === null ? -1 : doc.batches.findIndex((b) => b.id === fromTail);
  if (fromTail !== null && (from < 0 || from > to)) return null;
  return doc.batches.slice(from + 1, to + 1);
}

/** `describeSave`'s answer from a save's own batches and the design open now, which keeps every element and
 * every field's past values (#140): no version is downloaded. */
export function describeBatches(doc: Document, batches: readonly Batch[], wordsOf: (batch: Batch) => string = (batch) => batch.label): SaveChange {
  const changed = [...new Set(batches.flatMap((b) => b.ops.flatMap(opElements)))];
  const restored = batches.find((b) => b.label.startsWith('Restored the save'));
  if (restored) return { summary: restored.label, changed };
  const drawn = summaryOfOps(doc, batches);
  if (drawn !== '') return { summary: drawn, changed };
  if (batches.length === 0) return { summary: 'Saved with no drawn change', changed: [] };
  const labels = batches.map(wordsOf);
  const shown = labels.slice(0, 2).join('; ');
  return { summary: labels.length > 2 ? `${shown}; +${labels.length - 2} more` : shown, changed };
}

/** `summaryOf`'s sentence, read off the ops instead of two versions. */
function summaryOfOps(doc: Document, batches: readonly Batch[]): string {
  const nodes = new Map(doc.nodes.map((n) => [n.id, n]));
  const edges = new Map(doc.edges.map((e) => [e.id, e]));
  const ops = batches.flatMap((b) => b.ops);
  const added = new Set<string>();
  const removed = new Set<string>();
  for (const op of ops) {
    if (op.type === 'add_node' || (op.type === 'revive' && nodes.has(op.element))) {
      const id = op.type === 'add_node' ? op.node : op.element;
      if (removed.has(id)) removed.delete(id);
      else added.add(id);
    } else if (op.type === 'tombstone' && nodes.has(op.element)) {
      if (added.has(op.element)) added.delete(op.element);
      else removed.add(op.element);
    }
  }
  // A name as this save left it: its own last write of the hostname, else the name now.
  const name = (id: string) => {
    const write = ops.findLast((op) => op.type === 'set_field' && op.element === id && op.key === 'Device.hostname');
    const named = write?.type === 'set_field' ? valuesAround(doc, id, 'Device.hostname', write.prov)[1] : readDeviceFields(nodes.get(id)!).hostname;
    return named || 'unnamed';
  };
  const parts: string[] = [];
  const nouns: [NodeKind, string, string?][] = [['Cable', 'cable'], ['Rack', 'rack'], ['Surface', 'board']];
  for (const [verb, ids] of [['added', added], ['removed', removed]] as const) {
    const items = [...ids].filter((id) => isNodeOfKind(id, 'Device')).map(name);
    for (const [kind, noun, plural] of nouns) {
      const n = [...ids].filter((id) => isNodeOfKind(id, kind)).length;
      if (n > 0) items.push(count(n, noun, plural));
    }
    if (items.length > 0) parts.push(`${verb} ${fmtNames(items)}`);
  }
  const settled = (id: string) => nodes.has(id) && !added.has(id) && !removed.has(id);
  const renames = new Map<string, string>();
  const movedItems = new Set<string>();
  const edited = new Set<string>();
  for (const op of ops) {
    if (op.type === 'add_edge' && op.edge.startsWith('mounted-in:') && settled(op.from)) movedItems.add(op.from);
    if (op.type !== 'set_field') continue;
    if (op.element.startsWith('mounted-in:')) {
      const from = edges.get(op.element)?.from;
      if (from !== undefined && settled(from)) movedItems.add(from);
    } else if (settled(op.element)) {
      if (op.key === 'Device.hostname' && isNodeOfKind(op.element, 'Device')) {
        const [was, now] = valuesAround(doc, op.element, op.key, op.prov);
        if (!renames.has(op.element)) renames.set(op.element, `${was || 'unnamed'} \u2192 ${now || 'unnamed'}`);
        else renames.set(op.element, `${renames.get(op.element)!.split(' \u2192 ')[0]} \u2192 ${now || 'unnamed'}`);
      } else {
        edited.add(op.element);
      }
    }
  }
  if (renames.size > 0) parts.push(`renamed ${fmtNames([...renames.values()])}`);
  for (const id of renames.keys()) edited.delete(id);
  if (movedItems.size > 0) parts.push(`moved ${count(movedItems.size, 'device')}`);
  if (edited.size > 0) parts.push(`edited ${edited.size === 1 ? editedOne(doc, [...edited][0]!) : count(edited.size, 'item')}`);
  return parts.join(', ');
}

/** A text field's value just before and just after the write `prov` made, from its past values and its own. */
function valuesAround(doc: Document, element: string, key: string, prov: string): [string, string] {
  const past = doc.history.find((h) => h.element === element && h.field === key)?.entries ?? [];
  const current = doc.nodes.find((n) => n.id === element)?.fields[key];
  const all = current ? [...past, current] : [...past];
  const at = all.findIndex((e) => e.prov === prov);
  const text = (i: number) => {
    const v = i >= 0 ? all[i]?.value : undefined;
    return typeof v === 'string' ? v : '';
  };
  return [text(at - 1), text(at)];
}

function fieldKey(n: GraphNode): string {
  return fieldKeyOf(n.fields);
}

function fieldKeyOf(fields: GraphNode['fields']): string {
  return Object.keys(fields)
    .sort()
    .map((k) => {
      const f = fields[k]!;
      return `${k}=${f.presence}:${JSON.stringify(f.value, (_k, v) => (typeof v === 'bigint' ? `${v}n` : v))}`;
    })
    .join('|');
}

/** The sentence for the Restore confirm: what restoring `past` over `current` would change. */
export function describeRestore(current: Document, past: Document): string {
  const changes = summaryOf(current, past);
  return changes === '' ? 'Nothing drawn differs from now.' : `Compared with now: ${changes}.`;
}
/** The canvas elements an outline for `changed` lands on: a port or device change outlines the
 * chassis it belongs to (one hop along the document's edges). */
export function outlineIds(doc: Document, changed: readonly string[]): string[] {
  const out = new Set<string>();
  for (const id of changed) {
    out.add(id);
    if (isNodeOfKind(id, 'Device') || isNodeOfKind(id, 'PhysicalPort') || isNodeOfKind(id, 'LayoutPin')) {
      for (const e of doc.edges) {
        if (e.from === id) out.add(e.to);
        else if (e.to === id) out.add(e.from);
      }
    }
  }
  return [...out];
}

/** Selectors for the React Flow elements drawing `ids`. */
export function outlineSelectors(ids: readonly string[]): string[] {
  const attr = (v: string) => `"${v.replace(/["\\]/g, '\\$&')}"`;
  return ids.flatMap((id) => [
    `[data-id=${attr(`chassis:${id}`)}]`,
    `[data-id=${attr(`rack:${id}`)}]`,
    `[data-id=${attr(`surface:${id}`)}]`,
    `[data-id=${attr(`shelf:${id}`)}]`,
    `[data-id=${attr(`free:${id}`)}]`,
    `[data-id=${attr(`label:${id}`)}]`,
    `[data-testid=${attr(`rf__edge-${id}`)}]`,
    `[data-testid=${attr(`rf__edge-line:${id}`)}]`,
  ]);
}
