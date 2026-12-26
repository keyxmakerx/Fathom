// A design write the server refused because of items it may not add (ADR-0111 7.3, 7.4). What of
// the change can be sent again, and what the person is told. Pure: no network, no React.

import { CONTAINMENT_EDGE_KINDS } from './cascade';
import type { Change } from './change';
import { elementName, nodeKindOf } from './liveDoc';
import { edgeKindOf, edgesIn, edgesOut, findEdge, findNode, type Document, type Op } from './model';
import { itemTitle, stockItem } from './stock';

export interface Split {
  /** The change only adds or brings back: it removes nothing and alters nothing that was already there. */
  addsOnly: boolean;
  /** The change without what is left out, under the same batch id. `null` when nothing would be left, or a
   * refused item is not one this change brings, so there is no telling what to leave out. */
  rest: Change | null;
  /** The refused items and the nodes tied to them. */
  leftOut: string[];
}

/** Splits `change`. `doc` is the design with the change made.
 *
 * What goes with a left-out node: what it holds (ports, cards, a device's own parts), a device left with no
 * chassis, a cable or line that ends on it, a stack member's interfaces, and every edge that touches any of
 * those. A rack, shelf, store or tag the change also brings stays: other items may be in it, and keeping an
 * empty one loses nothing. */
export function splitRefused(doc: Document, change: Change, refused: readonly string[]): Split {
  const { ops } = change.batch;
  const nodes = new Set<string>();
  const edges = new Map<string, { from: string; to: string }>();
  for (const op of ops) {
    if (op.type === 'add_node') nodes.add(op.node);
    else if (op.type === 'add_edge') edges.set(op.edge, op);
    else if (op.type === 'revive') {
      const edge = findEdge(doc, op.element);
      if (edge) edges.set(op.element, edge);
      else nodes.add(op.element);
    }
  }
  const addsOnly = ops.every((op) => op.type !== 'tombstone' && (op.type !== 'set_field' || nodes.has(op.element) || edges.has(op.element)));
  if (refused.length === 0 || !refused.every((id) => nodes.has(id))) return { addsOnly, rest: null, leftOut: [...refused] };

  const gone = new Set(refused);
  let more = true;
  const drop = (id: string) => {
    if (!nodes.has(id) || gone.has(id)) return;
    gone.add(id);
    more = true;
  };
  while (more) {
    more = false;
    for (const [id, { from, to }] of edges) {
      const kind = edgeKindOf(id);
      if (kind === 'Terminates' || kind === 'LineEnd' || kind === 'OfUnit') {
        if (gone.has(to)) drop(from);
      } else if (CONTAINMENT_EDGE_KINDS.has(kind)) {
        if (gone.has(from)) drop(to);
        if (kind === 'HasChassis' && gone.has(to) && edgesOut(doc, from, 'HasChassis').every((e) => gone.has(e.to))) drop(from);
      }
    }
  }

  const cut = new Set([...edges].filter(([, e]) => gone.has(e.from) || gone.has(e.to)).map(([id]) => id));
  const out = (id: string) => gone.has(id) || cut.has(id);
  const kept: Op[] = [];
  const values: Change['values'] = [];
  let next = 0;
  for (const op of ops) {
    // One value for each field set, in the order of the ops.
    const value = op.type === 'set_field' && op.presence === 'set' ? { v: change.values[next++]! } : null;
    const element = op.type === 'add_node' ? op.node : op.type === 'add_edge' ? op.edge : op.element;
    if (out(element)) continue;
    kept.push(op);
    if (value) values.push(value.v);
  }
  const named = new Set(kept.flatMap((op) => ('prov' in op ? [op.prov] : [])));
  const rest = kept.length === 0 ? null : { batch: { ...change.batch, ops: kept }, provenance: change.provenance.filter((p) => named.has(p.id)), values };
  return { addsOnly, rest, leftOut: [...gone] };
}

// ---------------------------------------------------------------------------
// What the person is told

export interface NamedRefusal {
  name: string;
  why: string;
}

function textOf(doc: Document, id: string, key: string): string | null {
  const entry = findNode(doc, id)?.fields[key];
  return entry?.presence === 'set' && typeof entry.value === 'string' && entry.value !== '' ? entry.value : null;
}

const withSerial = (title: string, serial: string | null): string => (serial === null ? title : `${title} (serial ${serial})`);

/** What a refused item is called: a spare by its name or model, a chassis by its device's name or its model,
 * each with its serial. */
export function refusedName(doc: Document, id: string): string {
  const item = stockItem(doc, id);
  if (item) return withSerial(itemTitle(item), item.serial);
  if (nodeKindOf(id) !== 'Chassis') return elementName(doc, id);
  const device = edgesIn(doc, id, 'HasChassis')[0]?.from;
  const name = (device === undefined ? null : textOf(doc, device, 'Device.hostname')) ?? textOf(doc, id, 'Chassis.model') ?? 'a device';
  return withSerial(name, textOf(doc, id, 'Chassis.serial'));
}

export function namedRefusals(doc: Document, refused: readonly { node: string; why: string }[]): NamedRefusal[] {
  return refused.map((r) => ({ name: refusedName(doc, r.node), why: r.why }));
}

/** The cables and lines left out because they end on a refused item. */
export function tiedNames(doc: Document, split: Split, refused: readonly { node: string }[]): string[] {
  const asked = new Set(refused.map((r) => r.node));
  return split.leftOut.filter((id) => !asked.has(id) && (nodeKindOf(id) === 'Cable' || nodeKindOf(id) === 'Line')).map((id) => elementName(doc, id));
}

const SHOWN = 8;

function listed(words: readonly string[]): string {
  if (words.length > SHOWN) return `${words.slice(0, SHOWN).join(', ')} and ${words.length - SHOWN} more`;
  return words.length <= 1 ? words.join('') : `${words.slice(0, -1).join(', ')} and ${words[words.length - 1]}`;
}

/** "A and B (why); C (why)": the items under each reason. */
function byReason(items: readonly NamedRefusal[]): string {
  const reasons = new Map<string, string[]>();
  for (const i of items) reasons.set(i.why, [...(reasons.get(i.why) ?? []), i.name]);
  return [...reasons].map(([why, names]) => `${listed(names)} (${why})`).join('; ');
}

export function resentSentence(items: readonly NamedRefusal[], tied: readonly string[]): string {
  const also = tied.length > 0 ? ` Also left out, being joined to it: ${listed(tied)}.` : '';
  return `Left out: ${byReason(items)}.${also} The rest was sent again.`;
}

/** The whole change was left out. `alters`: it also removes or changes what was there, so none of it is sent. */
export function leftWholeSentence(items: readonly NamedRefusal[], alters: boolean): string {
  const said = `Nothing was changed. Could not add ${byReason(items)}.`;
  return alters ? `${said} The same change also removes or alters other things, so none of it was sent.` : said;
}

export function refusedAgainSentence(why: string): string {
  return `Nothing was changed. It was sent again with items left out, and refused again, so it was dropped. ${why}`;
}

export function notSavedSentence(items: readonly NamedRefusal[]): string {
  return `Not saved. Could not add ${byReason(items)}. Nothing changed since the last save is stored. Reload to go back to the saved design.`;
}

export function restoreQuestion(items: readonly NamedRefusal[]): string {
  const them = items.length > 1 ? 'them' : 'it';
  return `Cannot come back: ${byReason(items)}. Restore the rest without ${them}? Whatever else the restore removes is still removed. Nothing is sent until you choose.`;
}
