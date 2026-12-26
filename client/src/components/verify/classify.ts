// Verify: which of four places a scan lands in (ADR-0094 decisions 3 and 8). Pure.
//
// The phone matches each read against the design and tells the server the bucket; the server only
// checks shape. The order is fixed: a Fathom label for this origin first (`parseScannedText`), then a
// serial the design holds on a Chassis, Card, PowerSupply, PassiveNode or StockItem, otherwise Not in
// Fathom. Where a thing is comes from the place index and the stock helpers, so a count says what
// Inventory says.

import type { ScanBucket, ScopeKind } from '../../api/counts';
import { chassisOfCard } from '../../document/cards';
import {
  asString,
  edgesIn,
  edgesOut,
  fieldValue,
  findNode,
  isNodeOfKind,
  readPremisesFields,
  readRackFields,
  type Document,
  type GraphNode,
} from '../../document/model';
import { isMarkable, itemTitle, listStock, missingSinceOf, storeById, type StockItemView } from '../../document/stock';
import { rackDevices, viewOfAll, type ClosetView, type FixtureView } from '../../document/view';
import { buildPlaceIndex, placeText, siteLabel, type Place, type PlaceIndex } from '../inventory/placeIndex';
import { parseScannedText } from '../phone/scan';

/** The scopes this build counts. A room waits for the building's floor plan to be reachable from the closet's design. */
export type CountScopeKind = Exclude<ScopeKind, 'room'>;

export interface CountScope {
  kind: CountScopeKind;
  /** `rack:`, `store:` or, for a site, its `premises:` node. */
  id: string;
}

export const BUCKET_WORDS: Record<ScanBucket, string> = {
  found: 'Found',
  elsewhere: 'Somewhere else',
  unknown: 'Not in Fathom',
  repeat: 'Already counted',
};

export interface Classified {
  bucket: ScanBucket;
  /** The node the read matched, as `<kind>:<ULID>`; null exactly when nothing matched. */
  node: string | null;
  /** One short sentence for the row. */
  words: string;
  /** What `alreadySeen` holds for this read: the node's id, or the read text for something unmatched. */
  key: string;
}

export type ExpectedKind = 'rack' | 'device' | 'passive' | 'stock';

/** Something the records say should be in the scope, so Finish can list it if it was not seen. */
export interface Expected {
  id: string;
  kind: ExpectedKind;
  title: string;
  serial: string | null;
}

export interface CounterContext {
  /** `window.location.origin`: a label from another origin is never followed. */
  origin: string;
  /** The design being counted: a label for a thing in another design is not this design's. */
  designId: string;
}

export interface Counter {
  scope: CountScope;
  /** What the person calls this scope: the rack's label, the store's name, the site's name. */
  label: string;
  expected: readonly Expected[];
  classify(text: string, alreadySeen: ReadonlySet<string>): Classified;
  /** Where the records put a node, in words: "LON1 › Row A › A03 › U12", "Spares store · bin 3", "not placed". */
  where(id: string): string;
  /** What a node is called. */
  title(id: string): string;
  inScope(id: string): boolean;
}

const norm = (s: string): string => s.trim().toLowerCase();

/** Kinds a count can match: physical things with a place. A note or an issue label is not one. */
const COUNTABLE = ['Rack', 'Chassis', 'PassiveNode', 'Card', 'PowerSupply', 'StockItem', 'Store', 'PhysicalPort', 'Cable'] as const;
/** Whether a label for this node is something a count can match. */
export const isCountable = (id: string): boolean => isNodeOfKind(id, 'Device') || COUNTABLE.some((k) => isNodeOfKind(id, k));

const SERIAL_KEYS: ReadonlyArray<[Parameters<typeof isNodeOfKind>[1], string]> = [
  ['Chassis', 'Chassis.serial'],
  ['Card', 'Card.serial'],
  ['PowerSupply', 'PowerSupply.serial'],
  ['PassiveNode', 'PassiveNode.serial'],
  ['StockItem', 'StockItem.serial'],
];

const live = (doc: Document, id: string): GraphNode | undefined => {
  const n = findNode(doc, id);
  return n && n.absentSince === undefined ? n : undefined;
};

/** A device label names the Device; the thing that is counted is its chassis. */
function physical(doc: Document, id: string): string {
  if (isNodeOfKind(id, 'Device')) return edgesOut(doc, id, 'HasChassis').find((e) => live(doc, e.to) !== undefined)?.to ?? id;
  return id;
}

function collectFixtures(fixtures: readonly FixtureView[], visit: (f: FixtureView) => void): void {
  for (const f of fixtures) {
    visit(f);
    collectFixtures(f.fixtures, visit);
  }
}

/** The scope as a `CountScope`, or null for a scope kind this build does not count (a room). */
export function scopeOf(count: { scope: string; scopeKind: ScopeKind }): CountScope | null {
  return count.scopeKind === 'rack' || count.scopeKind === 'store' || count.scopeKind === 'site' ? { kind: count.scopeKind, id: count.scope } : null;
}

/** What a person calls the scope: the rack's label, the store's name, the site's (premises') name. */
export function scopeLabel(doc: Document, scope: CountScope): string {
  if (scope.kind === 'rack') {
    const n = live(doc, scope.id);
    return (n ? readRackFields(n).label : undefined) || 'this rack';
  }
  if (scope.kind === 'store') return storeById(doc, scope.id)?.name || 'this store';
  const n = live(doc, scope.id);
  return (n ? readPremisesFields(n).label : undefined) || siteLabel(doc, scope.id) || 'this site';
}

/** The count's scope, as a counter over `doc` as it is now. */
export function makeCounter(doc: Document, scope: CountScope, ctx: CounterContext, prebuilt?: { view: ClosetView; idx: PlaceIndex }): Counter {
  const view = prebuilt?.view ?? viewOfAll(doc, []);
  const idx = prebuilt?.idx ?? buildPlaceIndex(doc, view);

  // Names and places, read once off the view the Inventory itself reads.
  const names = new Map<string, string>();
  const shelfPlaces = new Map<string, Place>();
  for (const row of view.rows) {
    for (const rack of row.racks) {
      names.set(rack.id, rack.label || 'unnamed rack');
      const rackPlace = idx.racks.get(rack.id);
      for (const c of rackDevices(rack)) names.set(c.id, c.hostname || 'unnamed device');
      for (const shelf of rack.shelves) {
        names.set(shelf.id, shelf.label || 'shelf');
        if (rackPlace) shelfPlaces.set(shelf.id, { ...rackPlace, u: shelf.positionU });
        for (const o of shelf.occupants) names.set(o.id, o.label || (o.kind === 'chassis' ? 'unnamed device' : 'unnamed'));
      }
    }
  }
  for (const s of view.surfaces) collectFixtures(s.fixtures, (f) => names.set(f.id, f.label || 'unnamed'));
  for (const c of view.unplaced) names.set(c.id, c.hostname || 'unnamed device');

  const stock = new Map<string, StockItemView>();
  for (const i of listStock(doc)) stock.set(i.id, i);

  const title = (id: string): string => {
    const known = names.get(id);
    if (known) return known;
    const item = stock.get(id);
    if (item) return itemTitle(item);
    const n = live(doc, id);
    if (!n) return 'something removed';
    if (isNodeOfKind(id, 'Store')) return storeById(doc, id)?.name || 'store';
    if (isNodeOfKind(id, 'PassiveNode')) return asString(fieldValue(n.fields, 'PassiveNode.label')) || 'unnamed';
    if (isNodeOfKind(id, 'Card')) return asString(fieldValue(n.fields, 'Card.name')) || asString(fieldValue(n.fields, 'Card.model')) || 'card';
    if (isNodeOfKind(id, 'PowerSupply')) return asString(fieldValue(n.fields, 'PowerSupply.model')) || 'power supply';
    if (isNodeOfKind(id, 'PhysicalPort')) {
      const p = idx.portById.get(id);
      return p ? `${p.hostName} ${p.label}` : 'a port';
    }
    if (isNodeOfKind(id, 'Cable')) return view.cables.find((c) => c.id === id)?.label || 'a cable';
    return 'this';
  };

  const cablePorts = new Map<string, string[]>();
  for (const p of idx.ports) if (p.cableId) cablePorts.set(p.cableId, [...(cablePorts.get(p.cableId) ?? []), p.id]);

  interface Loc {
    places: Place[];
    store: string | null;
    text: string;
  }
  const locate = (rawId: string): Loc => {
    const id = physical(doc, rawId);
    const here = (p: Place | undefined | null): Loc => (p ? { places: [p], store: null, text: placeText(p) } : { places: [], store: null, text: 'not placed' });
    if (isNodeOfKind(id, 'Rack')) return here(idx.racks.get(id));
    if (isNodeOfKind(id, 'Chassis')) return here(idx.hosts.get(id));
    if (isNodeOfKind(id, 'PassiveNode')) return here(shelfPlaces.get(id) ?? idx.hosts.get(id));
    if (isNodeOfKind(id, 'Card')) {
      const host = chassisOfCard(doc, id);
      const l = host ? locate(host) : here(null);
      return { ...l, text: host ? `in ${title(host)}, ${l.text}` : 'not placed' };
    }
    if (isNodeOfKind(id, 'PowerSupply')) {
      const host = edgesIn(doc, id, 'FittedIn')[0]?.from;
      const l = host ? locate(host) : here(null);
      return { ...l, text: host ? `in ${title(host)}, ${l.text}` : 'not placed' };
    }
    if (isNodeOfKind(id, 'PhysicalPort')) return here(idx.portById.get(id)?.place);
    if (isNodeOfKind(id, 'Cable')) {
      const places = (cablePorts.get(id) ?? []).map((p) => idx.portById.get(p)?.place).filter((p): p is Place => !!p);
      return { places, store: null, text: places.length ? places.map(placeText).join(' to ') : 'not placed' };
    }
    if (isNodeOfKind(id, 'StockItem')) {
      const item = stock.get(id);
      const store = item?.storeId ? storeById(doc, item.storeId) : null;
      return { places: [], store: item?.storeId ?? null, text: store ? `in ${store.name}${item?.bin ? `, ${item.bin}` : ''}` : 'not in a store' };
    }
    if (isNodeOfKind(id, 'Store')) return { places: [], store: id, text: storeById(doc, id)?.name ?? 'a store' };
    return here(null);
  };

  // A site in a design with several premises is only that premises' racks and walls.
  const siteName = scope.kind === 'site' ? [...idx.premisesOfSite].find(([, id]) => id === scope.id)?.[0] : undefined;
  const restrictSite = scope.kind === 'site' && siteName !== undefined && idx.premisesOfSite.size > 1;

  const inScopeLoc = (id: string, l: Loc): boolean => {
    if (scope.kind === 'rack') return l.places.some((p) => p.rackId === scope.id);
    if (scope.kind === 'store') return id === scope.id || l.store === scope.id;
    if (!restrictSite) return true;
    return l.places.length === 0 || l.places.some((p) => p.site === siteName);
  };
  const inScope = (rawId: string): boolean => {
    const id = physical(doc, rawId);
    return live(doc, id) !== undefined && inScopeLoc(id, locate(id));
  };

  // What the records say should be here.
  const expected: Expected[] = [];
  const addExpected = (id: string, kind: ExpectedKind, serial: string | null) => {
    if (inScopeLoc(id, locate(id))) expected.push({ id, kind, title: title(id), serial });
  };
  if (scope.kind === 'store') {
    // Sign-off r30 q2: only what a scan can meet is expected. A counted pack with no serial ("37 blue
    // leads") cannot be scanned, so it would always read as Not seen.
    for (const i of stock.values()) {
      if (i.storeId === scope.id && i.state !== 'retired' && (i.serial ?? '').trim() !== '') expected.push({ id: i.id, kind: 'stock', title: itemTitle(i), serial: i.serial });
    }
  } else {
    for (const n of doc.nodes) {
      if (n.absentSince !== undefined) continue;
      if (isNodeOfKind(n.id, 'Chassis')) addExpected(n.id, 'device', asString(fieldValue(n.fields, 'Chassis.serial')) ?? null);
      else if (isNodeOfKind(n.id, 'PassiveNode')) addExpected(n.id, 'passive', asString(fieldValue(n.fields, 'PassiveNode.serial')) ?? null);
      else if (scope.kind === 'site' && isNodeOfKind(n.id, 'Rack')) addExpected(n.id, 'rack', null);
    }
  }
  expected.sort((a, b) => a.title.localeCompare(b.title, undefined, { numeric: true }) || (a.id < b.id ? -1 : 1));

  // Serials the design holds, so a manufacturer barcode finds its thing.
  const serials = new Map<string, string[]>();
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined) continue;
    for (const [kind, key] of SERIAL_KEYS) {
      if (!isNodeOfKind(n.id, kind)) continue;
      const s = asString(fieldValue(n.fields, key));
      if (s && norm(s) !== '') serials.set(norm(s), [...(serials.get(norm(s)) ?? []), n.id]);
    }
  }

  const unknownWords = (text: string, why: string): Classified => ({ bucket: 'unknown', node: null, words: why, key: `read:${norm(text)}` });

  const classify = (raw: string, alreadySeen: ReadonlySet<string>): Classified => {
    const text = raw.trim();
    let node: string | null = null;
    const target = parseScannedText(text, ctx.origin);
    if (target) {
      if (target.designId !== ctx.designId) return settle(unknownWords(text, 'That label is from another design.'), alreadySeen);
      const id = physical(doc, target.nodeId);
      if (live(doc, id) === undefined) return settle(unknownWords(text, 'That label is for something no longer in this design.'), alreadySeen);
      if (!COUNTABLE.some((k) => isNodeOfKind(id, k))) return settle(unknownWords(text, 'That label is not for something that can be counted.'), alreadySeen);
      node = id;
    } else {
      const hits = serials.get(norm(text));
      if (hits && hits.length > 0) node = hits.find((h) => inScope(h)) ?? hits[0]!;
    }
    if (node === null) return settle(unknownWords(text, 'Nothing here has that label or serial.'), alreadySeen);
    if (alreadySeen.has(node)) return { bucket: 'repeat', node, words: `${title(node)} was already counted.`, key: node };
    const loc = locate(node);
    // ADR-0110: a scan of something written off or missing says so.
    const state = stock.get(node)?.state;
    const note = state === 'retired' ? ' It is written off.' : state === 'missing' || (isMarkable(node) && missingSinceOf(doc, node) !== null) ? ' It was marked missing.' : '';
    if (inScopeLoc(node, loc)) return { bucket: 'found', node, words: `${title(node)} is here.${note}`, key: node };
    return { bucket: 'elsewhere', node, words: `${title(node)} is down as ${loc.text}.`, key: node };
  };
  // The same unmatched text twice is said once: the server takes `repeat` only with a node, so the caller keeps it off the wire.
  const settle = (c: Classified, seen: ReadonlySet<string>): Classified =>
    seen.has(c.key) ? { bucket: 'repeat', node: null, words: 'Already counted.', key: c.key } : c;

  const label = scopeLabel(doc, scope);

  return { scope, label, expected, classify, where: (id) => locate(id).text, title, inScope };
}

/** One read, classified. For one-off use; a count classifies many reads, so it keeps `makeCounter`. */
export function classifyScan(doc: Document, scope: CountScope, text: string, alreadySeen: ReadonlySet<string>, ctx: CounterContext): Classified {
  return makeCounter(doc, scope, ctx).classify(text, alreadySeen);
}

/** "9 of 12 seen": the expected things a count has met, and how many there are. */
export function tally(expected: readonly Expected[], seen: ReadonlySet<string>): { seen: number; of: number } {
  return { seen: expected.filter((e) => seen.has(e.id)).length, of: expected.length };
}

/** What a count is called to a person: "this closet" for a site (a door label opens the closet's own design). */
export const scopeNoun = (kind: ScopeKind): string => (kind === 'rack' ? 'rack' : kind === 'store' ? 'store' : kind === 'room' ? 'room' : 'site');
