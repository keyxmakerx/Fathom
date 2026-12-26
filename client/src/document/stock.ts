// Spares and stores (ADR-0076, schema 0.30, sign-offs r36-stock and r38-stock-how). A `StockItem` is
// something on hand but not fitted: a spare card, optic, power supply, device or lead, or one on order,
// away for repair, lent out, missing or written off (stored as `retired`, ADR-0110). A `Store` is where spares are kept that is not a rack; an item
// names its store (`InStore`) and its bin in words. A `StockLevel` is the fewest spares of one model to
// keep. All three hang off the root with no edge, as a Tag does.
//
// Fitting a spare is the existing swap (`plans.ts` `swapPart`): the fitted Card, PowerSupply or optic
// takes the spare's model and serial, the spare's item ends, and the part that came out becomes an
// item with where it was fitted frozen in `came_from`. So the serial's history reads on from the
// design's own change history, and nothing new learns how to fit a card.
//
// A serial is inventory and never leaves the workspace (Chassis.serial's rule). Prices and suppliers
// are custom fields on the item (r38: "A custom fields"), not fields here. All pure, one undoable
// batch per call, `Origin::Hand`.

import { batchLabel } from './batchLabel';
import { fieldValue as customValue, listFieldDefs, type FieldDefView } from './fields';
import { encodeOptic, opticOf, removeCard, setCardField, setOptic, chassisOfCard, slotPath, type Optic } from './cards';
import { addEdge, addNode, begin, createFreeBox, finish, foldFrom, setNodeField, tombstone, type Build } from './freeform';
import { removeChassis, removeUnit } from './commands';
import { hasUnsafe, oneLine } from '../import/text';
import { cleanVersion, schemeOfModel } from './firmware';
import {
  archiveField,
  assertHand,
  asNumber,
  asString,
  edgesIn,
  edgesOut,
  fieldValue,
  findNode,
  identifier,
  kebab,
  parseNodeId,
  readPhysicalPortFields,
  readPowerSupplyFields,
  replaceNode,
  requireFieldName,
  text,
  token,
  uint,
  type Document,
  type FieldEntry,
  type GraphNode,
} from './model';
import type { DeviceFacts } from './facts';
import { removeSupply, setSupplyField } from './supplies';

interface Actor {
  actor?: string;
  now?: number;
}

export class StockRefusal extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'StockRefusal';
  }
}

export const STOCK_PARTS = ['card', 'optic', 'power_supply', 'device', 'cable', 'other'] as const;
export type StockPart = (typeof STOCK_PARTS)[number];

export const PART_LABEL: Record<StockPart, string> = {
  card: 'Card',
  optic: 'Optic',
  power_supply: 'Power supply',
  device: 'Device',
  cable: 'Cable or lead',
  other: 'Other',
};

export const STOCK_STATES = ['spare', 'reserved', 'on_order', 'in_transit', 'in_repair', 'lent', 'missing', 'retired'] as const;
export type StockState = (typeof STOCK_STATES)[number];

export const STATE_LABEL: Record<StockState, string> = {
  spare: 'Spare',
  reserved: 'Reserved',
  on_order: 'On order',
  in_transit: 'In transit',
  in_repair: 'Away for repair',
  lent: 'Lent out',
  missing: 'Missing',
  retired: 'Written off',
};

/** Why something was written off (ADR-0110). */
export const OFF_REASONS = ['broken', 'lost', 'stolen', 'sold', 'recycled', 'sent_back'] as const;
export type OffReason = (typeof OFF_REASONS)[number];
export const OFF_REASON_LABEL: Record<OffReason, string> = {
  broken: 'Broken',
  lost: 'Lost',
  stolen: 'Stolen',
  sold: 'Sold',
  recycled: 'Recycled',
  sent_back: 'Sent back',
};

/** Whether its data was wiped before it left. */
export const WIPED = ['yes', 'no', 'nothing_on_it'] as const;
export type Wiped = (typeof WIPED)[number];
export const WIPED_LABEL: Record<Wiped, string> = { yes: 'Yes', no: 'No', nothing_on_it: 'Nothing on it' };

export const CONDITIONS = ['new', 'refurbished', 'used'] as const;
export type Condition = (typeof CONDITIONS)[number];
export const CONDITION_LABEL: Record<Condition, string> = { new: 'New', refurbished: 'Refurbished', used: 'Used' };

/** A condition as a person writes it, or undefined. */
export function readCondition(word: string): Condition | undefined {
  const w = word.trim().toLowerCase();
  if (w === 'refurb') return 'refurbished';
  return (CONDITIONS as readonly string[]).includes(w) ? (w as Condition) : undefined;
}

const oneOf = <T extends string>(values: readonly T[], raw: string | null | undefined): T | null =>
  (values as readonly string[]).includes(raw ?? '') ? (raw as T) : null;

/** What a written-off item says about why, for a list or its page. */
export function offReasonWords(item: Pick<StockItemView, 'offReason'>): string {
  return item.offReason === null ? 'Written off, no reason recorded' : `Written off: ${OFF_REASON_LABEL[item.offReason].toLowerCase()}`;
}

export const MAX_NAME = 120;
export const MAX_NOTE = 500;
export const MAX_WORDS = 120;
/** One paste or file adds at most this many rows; a bigger list is a sign the wrong thing was pasted. */
export const MAX_ROWS = 2000;

const STORE_PREFIX = `${kebab('Store')}:`;
const ITEM_PREFIX = `${kebab('StockItem')}:`;
const LEVEL_PREFIX = `${kebab('StockLevel')}:`;
const DEVICE_PREFIX = `${kebab('Device')}:`;

const live = (doc: Document, id: string): GraphNode | undefined => {
  const n = findNode(doc, id);
  return n && n.absentSince === undefined ? n : undefined;
};

const pick = <T extends string>(values: readonly T[], raw: string | undefined, fallback: T): T =>
  (values as readonly string[]).includes(raw ?? '') ? (raw as T) : fallback;

// ---------------------------------------------------------------------------
// Reading

export interface StoreView {
  id: string;
  name: string;
  place: string | null;
  note: string | null;
}

export interface StockItemView {
  id: string;
  part: StockPart;
  model: string | null;
  name: string | null;
  serial: string | null;
  /** How many; 1 when the item does not say. */
  count: number;
  state: StockState;
  storeId: string | null;
  bin: string | null;
  optic: Optic | null;
  due: string | null;
  rma: string | null;
  lentTo: string | null;
  cameFrom: string | null;
  note: string | null;
  /** Who is bringing it and their tracking number, while it is in transit (ADR-0096). Typed only. */
  carrier: string | null;
  tracking: string | null;
  /** The firmware it carries, and the version scheme it is read in (INV-4). */
  version: string | null;
  platform: string | null;
  /** The plan step it is kept for, while reserved. */
  reservedFor: string | null;
  /** The issue it went away for, while in repair. */
  forIssue: string | null;
  /** Why it was written off, and whether its data was wiped first (ADR-0110). */
  offReason: OffReason | null;
  wiped: Wiped | null;
  condition: Condition | null;
  /** The day it was marked missing, while it is missing. */
  missingSince: string | null;
  /** The last day of its warranty (ADR-0110). */
  warrantyEnd: string | null;
}

export interface StockLevelView {
  id: string;
  model: string;
  atLeast: number;
  /** Spares of that model on hand now: state spare, counts added up. */
  have: number;
  /** How many of them are on order. */
  onOrder: number;
  /** How many of them are shipped and on their way (ADR-0096). */
  inTransit: number;
}

function readStore(n: GraphNode): StoreView {
  const s = (key: string) => asString(fieldValue(n.fields, key)) ?? null;
  return { id: n.id, name: s('Store.name') ?? '', place: s('Store.place'), note: s('Store.note') };
}

const target = (doc: Document, id: string, kind: 'InStore' | 'ReservedFor' | 'ForIssue'): string | null =>
  edgesOut(doc, id, kind).find((e) => live(doc, e.to) !== undefined)?.to ?? null;

function readItem(doc: Document, n: GraphNode): StockItemView {
  const s = (key: string) => asString(fieldValue(n.fields, `StockItem.${key}`)) ?? null;
  const optic = fieldValue(n.fields, 'StockItem.optic');
  return {
    id: n.id,
    part: pick(STOCK_PARTS, s('part') ?? undefined, 'other'),
    model: s('model'),
    name: s('name'),
    serial: s('serial'),
    count: asNumber(fieldValue(n.fields, 'StockItem.count')) ?? 1,
    state: pick(STOCK_STATES, s('state') ?? undefined, 'spare'),
    storeId: target(doc, n.id, 'InStore'),
    bin: s('bin'),
    optic: optic === undefined ? null : (opticOf({ ...n, fields: { 'PhysicalPort.transceiver': n.fields['StockItem.optic']! } }) ?? null),
    due: s('due'),
    rma: s('rma'),
    lentTo: s('lent_to'),
    cameFrom: s('came_from'),
    note: s('note'),
    carrier: s('carrier'),
    tracking: s('tracking'),
    version: s('version'),
    platform: s('platform'),
    reservedFor: target(doc, n.id, 'ReservedFor'),
    forIssue: target(doc, n.id, 'ForIssue'),
    offReason: oneOf(OFF_REASONS, s('off_reason')),
    wiped: oneOf(WIPED, s('wiped')),
    condition: oneOf(CONDITIONS, s('condition')),
    missingSince: s('missing_since'),
    warrantyEnd: s('warranty_end'),
  };
}

const byText = (a: string, b: string): number => a.localeCompare(b, undefined, { numeric: true });

/** What an item is called in a list: its name, else its model, else its sort. */
export function itemTitle(item: Pick<StockItemView, 'name' | 'model' | 'part'>): string {
  return item.name ?? item.model ?? PART_LABEL[item.part];
}

/** Every live store, by name. */
export function listStores(doc: Document): StoreView[] {
  return doc.nodes
    .filter((n) => n.absentSince === undefined && n.id.startsWith(STORE_PREFIX))
    .map(readStore)
    .sort((a, b) => byText(a.name, b.name) || (a.id < b.id ? -1 : 1));
}

export function storeById(doc: Document, id: string): StoreView | null {
  const n = live(doc, id);
  return n && id.startsWith(STORE_PREFIX) ? readStore(n) : null;
}

/** True when `id` names a store; a scanned label is read by its id prefix. */
export const isStoreId = (id: string): boolean => id.startsWith(STORE_PREFIX);

export interface StockFilter {
  states?: readonly StockState[];
  parts?: readonly StockPart[];
  /** `null` is the items in no store. */
  storeId?: string | null;
  model?: string;
}

/** Every live item, by sort, then title, then serial. */
export function listStock(doc: Document, filter: StockFilter = {}): StockItemView[] {
  const out: StockItemView[] = [];
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || !n.id.startsWith(ITEM_PREFIX)) continue;
    const item = readItem(doc, n);
    if (filter.states && !filter.states.includes(item.state)) continue;
    if (filter.parts && !filter.parts.includes(item.part)) continue;
    if (filter.storeId !== undefined && item.storeId !== filter.storeId) continue;
    if (filter.model !== undefined && item.model !== filter.model) continue;
    out.push(item);
  }
  return out.sort(
    (a, b) =>
      STOCK_PARTS.indexOf(a.part) - STOCK_PARTS.indexOf(b.part) ||
      byText(itemTitle(a), itemTitle(b)) ||
      byText(a.serial ?? '', b.serial ?? '') ||
      (a.id < b.id ? -1 : 1),
  );
}

export function stockItem(doc: Document, id: string): StockItemView | null {
  const n = live(doc, id);
  return n && id.startsWith(ITEM_PREFIX) ? readItem(doc, n) : null;
}

/** A store and what is in it, bin by bin (no bin first), for the store page a bin label opens. */
export interface StorePage {
  store: StoreView;
  bins: { bin: string | null; items: StockItemView[] }[];
  /** Items in it that count as on hand: spare or reserved. */
  onHand: number;
}

export function storeView(doc: Document, storeId: string): StorePage | null {
  const store = storeById(doc, storeId);
  if (!store) return null;
  const items = listStock(doc, { storeId }).filter((i) => i.state !== 'retired');
  const bins = new Map<string | null, StockItemView[]>();
  for (const i of items) bins.set(i.bin, [...(bins.get(i.bin) ?? []), i]);
  const order = [...bins.keys()].sort((a, b) => (a === null ? -1 : b === null ? 1 : byText(a, b)));
  return {
    store,
    bins: order.map((bin) => ({ bin, items: bins.get(bin)! })),
    onHand: items.filter((i) => i.state === 'spare' || i.state === 'reserved').reduce((n, i) => n + i.count, 0),
  };
}

/** Every stock level, by model, with what is on hand against it. */
export function stockLevels(doc: Document): StockLevelView[] {
  const spare = new Map<string, number>();
  const ordered = new Map<string, number>();
  const shipped = new Map<string, number>();
  for (const i of listStock(doc, { states: ['spare', 'on_order', 'in_transit'] })) {
    if (i.model === null) continue;
    const m = i.state === 'spare' ? spare : i.state === 'on_order' ? ordered : shipped;
    m.set(i.model, (m.get(i.model) ?? 0) + i.count);
  }
  return doc.nodes
    .filter((n) => n.absentSince === undefined && n.id.startsWith(LEVEL_PREFIX))
    .map((n) => {
      const model = asString(fieldValue(n.fields, 'StockLevel.model')) ?? '';
      return {
        id: n.id,
        model,
        atLeast: asNumber(fieldValue(n.fields, 'StockLevel.at_least')) ?? 0,
        have: spare.get(model) ?? 0,
        onOrder: ordered.get(model) ?? 0,
        inTransit: shipped.get(model) ?? 0,
      };
    })
    .sort((a, b) => byText(a.model, b.model) || (a.id < b.id ? -1 : 1));
}

/** The levels a design is short of, for Gaps and the `stock.below-minimum` check. */
export const belowMinimum = (doc: Document): StockLevelView[] => stockLevels(doc).filter((l) => l.have < l.atLeast);

/** What an order would have to bring to reach each level, counting what is on order and in transit. */
export const shortToOrder = (doc: Document): { model: string; quantity: number }[] =>
  belowMinimum(doc)
    .map((l) => ({ model: l.model, quantity: l.atLeast - l.have - l.onOrder - l.inTransit }))
    .filter((l) => l.quantity > 0);

/** The part a fitted Card, PowerSupply or optic port is: what a spare for it must be. */
export function partOf(doc: Document, partId: string): { part: StockPart; model: string | null; serial: string | null; warrantyEnd: string | null } | null {
  const n = live(doc, partId);
  if (!n) return null;
  switch (parseNodeId(partId).kind) {
    case 'Card':
      return { part: 'card', model: asString(fieldValue(n.fields, 'Card.model')) ?? null, serial: asString(fieldValue(n.fields, 'Card.serial')) ?? null, warrantyEnd: asString(fieldValue(n.fields, 'Card.warranty_end')) ?? null };
    case 'PowerSupply': {
      const f = readPowerSupplyFields(n);
      return { part: 'power_supply', model: f.model ?? null, serial: f.serial ?? null, warrantyEnd: asString(fieldValue(n.fields, 'PowerSupply.warranty_end')) ?? null };
    }
    case 'PhysicalPort': {
      const o = opticOf(n);
      return o ? { part: 'optic', model: o.part ?? null, serial: o.serial ?? null, warrantyEnd: null } : null;
    }
    default:
      return null;
  }
}

/** The spares that could go in for a part: the same sort, spare or reserved for `stepId`, its model first. */
export function sparesFor(doc: Document, partId: string, stepId?: string): StockItemView[] {
  const p = partOf(doc, partId);
  if (!p) return [];
  const fits = listStock(doc, { parts: [p.part], states: ['spare', 'reserved'] }).filter(
    (i) => i.state === 'spare' || (stepId !== undefined && i.reservedFor === stepId),
  );
  const same = (i: StockItemView): number => (p.model !== null && i.model === p.model ? 0 : 1);
  return fits.sort((a, b) => same(a) - same(b));
}

/** Where a fitted part is, in words, frozen into `came_from` when it comes out: "core-sw1 · slot 1". */
export function whereFitted(doc: Document, partId: string): string {
  const host = (chassisId: string | null): string => {
    if (chassisId === null) return '';
    const device = edgesIn(doc, chassisId, 'HasChassis')[0]?.from;
    const d = device ? findNode(doc, device) : undefined;
    return (d && asString(fieldValue(d.fields, 'Device.hostname'))) ?? '';
  };
  const join = (...parts: string[]): string => parts.filter((p) => p !== '').join(' · ');
  const n = findNode(doc, partId);
  if (!n) return '';
  switch (parseNodeId(partId).kind) {
    case 'Card':
      return join(host(chassisOfCard(doc, partId)), slotPath(doc, partId));
    case 'PowerSupply': {
      const chassis = edgesIn(doc, partId, 'FittedIn')[0]?.from ?? null;
      const slot = readPowerSupplyFields(n).slot;
      return join(host(chassis), slot ? `power ${slot}` : '');
    }
    case 'PhysicalPort': {
      const chassis = edgesIn(doc, partId, 'HasPort').find((e) => parseNodeId(e.from).kind === 'Chassis')?.from ?? null;
      return join(host(chassis), readPhysicalPortFields(n).label ?? '');
    }
    default:
      return '';
  }
}

// ---------------------------------------------------------------------------
// What a person types

function words(raw: string | null | undefined, what: string, max = MAX_WORDS): string | undefined {
  const v = (raw ?? '').trim().replace(/\s+/g, ' ');
  if (v === '') return undefined;
  if (v.length > max) throw new StockRefusal(`${what} is at most ${max} characters.`);
  return v;
}

/** Words a person typed about a shipment (ADR-0096): as `words`, and refused when they hold a character the
 * server refuses (import/text.ts's list, the server's `is_unsafe_char`), since nothing pasted is cleaned here. */
function shipWords(raw: string | null | undefined, what: string): string | undefined {
  const v = words(raw, what);
  if (v !== undefined && hasUnsafe(v)) throw new StockRefusal(`${what} has a hidden or control character in it. Type it again.`);
  return v;
}

function oneWord(raw: string | null | undefined, what: string): string | undefined {
  const v = (raw ?? '').trim();
  if (v === '') return undefined;
  if (!/^[\x21-\x7e]+$/.test(v)) throw new StockRefusal(`${what} is one word with no spaces: "${v}".`);
  if (v.length > MAX_WORDS) throw new StockRefusal(`${what} is at most ${MAX_WORDS} characters.`);
  return v;
}

/** An ISO date, "2026-11-04"; nothing else is stored, so a due date always sorts. */
export function cleanDue(raw: string | null | undefined): string | undefined {
  const v = (raw ?? '').trim();
  if (v === '') return undefined;
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(v);
  const d = m ? new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]))) : null;
  if (!m || !d || d.getUTCMonth() !== Number(m[2]) - 1 || d.getUTCDate() !== Number(m[3])) {
    throw new StockRefusal(`"${v}" is not a date. Write it as year-month-day, like 2026-11-04.`);
  }
  return v;
}

function cleanCount(n: number | null | undefined): number | undefined {
  if (n === null || n === undefined || n === 1) return undefined;
  if (!Number.isInteger(n) || n < 1 || n > 1_000_000) throw new StockRefusal('A count is a whole number, 1 or more.');
  return n;
}

/** Writes one field on a node, or clears it when `value` is undefined; nothing when nothing changes. */
function putField(b: Build, id: string, key: string, value: FieldEntry['value'] | undefined): void {
  requireFieldName(key);
  const node = findNode(b.doc, id);
  if (!node) throw new StockRefusal('That is not in the design any more.');
  const existing = node.fields[key];
  const had = existing !== undefined && existing.presence === 'set' ? existing.value : undefined;
  if (JSON.stringify(had) === JSON.stringify(value)) return;
  const prov = assertHand(b.doc, { assertedAt: b.now, assertedBy: b.actor, supersedes: existing?.prov });
  b.doc = existing !== undefined ? archiveField(prov.doc, id, key, existing) : prov.doc;
  const next: FieldEntry = value === undefined ? { presence: 'absent', prov: prov.id } : { presence: 'set', prov: prov.id, value };
  b.ops.push({ type: 'set_field', element: id, key, presence: next.presence, prov: prov.id });
  b.doc = replaceNode(b.doc, id, (n) => ({ ...n, fields: { ...n.fields, [key]: next } }));
}

/** Points `id`'s one edge of `kind` at `to`, or takes it away when `to` is null. */
function putEdge(b: Build, id: string, kind: 'InStore' | 'ReservedFor' | 'ForIssue', to: string | null): void {
  const had = edgesOut(b.doc, id, kind);
  if (to !== null && had.length === 1 && had[0]!.to === to) return;
  if (had.length > 0) tombstone(b, new Set(), new Set(had.map((e) => e.id)));
  if (to !== null) addEdge(b, kind, id, to);
}

function requireStore(doc: Document, id: string): StoreView {
  const s = storeById(doc, id);
  if (!s) throw new StockRefusal('That store is not in the design any more.');
  return s;
}

function requireItem(doc: Document, id: string): StockItemView {
  const i = stockItem(doc, id);
  if (!i) throw new StockRefusal('That item is not in stock any more.');
  return i;
}

function requireKind(doc: Document, id: string, kind: 'PlanStep' | 'Issue'): void {
  if (!live(doc, id) || parseNodeId(id).kind !== kind) {
    throw new StockRefusal(kind === 'PlanStep' ? 'That plan step is not in the design any more.' : 'That issue is not in the design any more.');
  }
}

// ---------------------------------------------------------------------------
// Stores

export interface StorePatch {
  name?: string;
  /** `null` or '' clears it. */
  place?: string | null;
  note?: string | null;
}

function writeStore(b: Build, id: string, patch: StorePatch): void {
  if (patch.name !== undefined) {
    const name = words(patch.name, 'A name', MAX_NAME);
    if (name === undefined) throw new StockRefusal('Give the store a name.');
    putField(b, id, 'Store.name', text(name));
  }
  if (patch.place !== undefined) {
    const v = words(patch.place, 'A place');
    putField(b, id, 'Store.place', v === undefined ? undefined : text(v));
  }
  if (patch.note !== undefined) {
    const v = words(patch.note, 'A note', MAX_NOTE);
    putField(b, id, 'Store.note', v === undefined ? undefined : text(v));
  }
}

/** Makes a store. One undo step. */
export function addStore(doc: Document, input: { name: string; place?: string; note?: string }, opts?: Actor): { doc: Document; id: string } {
  const name = words(input.name, 'A name', MAX_NAME);
  if (name === undefined) throw new StockRefusal('Give the store a name.');
  const b = begin(doc, opts);
  const id = addNode(b, 'Store', { 'Store.name': text(name) });
  writeStore(b, id, { place: input.place, note: input.note });
  return { doc: finish(b, 'add store'), id };
}

export function setStore(doc: Document, id: string, patch: StorePatch, opts?: Actor): Document {
  requireStore(doc, id);
  const b = begin(doc, opts);
  writeStore(b, id, patch);
  return finish(b, 'change store');
}

/** Removes a store. What was in it stays in stock, in no store. */
export function removeStore(doc: Document, id: string, opts?: Actor): Document {
  requireStore(doc, id);
  const b = begin(doc, opts);
  tombstone(b, new Set([id]), new Set(edgesIn(doc, id, 'InStore').map((e) => e.id)));
  return finish(b, 'remove store');
}

// ---------------------------------------------------------------------------
// Items

export interface NewStock {
  /** The id Purchases made for it (ADR-0111 7.1). Left out, the item gets one here. */
  id?: string;
  part: StockPart;
  model?: string;
  name?: string;
  serial?: string;
  /** For things without a serial. Left out, or 1, is one. */
  count?: number;
  /** Left out is `spare`. */
  state?: StockState;
  storeId?: string | null;
  bin?: string;
  optic?: Optic;
  due?: string;
  rma?: string;
  lentTo?: string;
  cameFrom?: string;
  note?: string;
  carrier?: string;
  tracking?: string;
  /** The firmware it carries (INV-4). Its scheme is filled from the model's chosen version or a device of the model
   * when `platform` is left out. */
  version?: string;
  platform?: string;
  offReason?: OffReason;
  wiped?: Wiped;
  condition?: Condition;
  missingSince?: string;
  warrantyEnd?: string;
}

export type StockPatch = { [K in Exclude<keyof NewStock, 'id' | 'part' | 'state'>]?: NewStock[K] | null } & { part?: StockPart };

/** A spare's version, held to the same rules as a device's running version. */
function spareVersion(raw: string): string {
  try {
    return cleanVersion(raw);
  } catch (e) {
    throw new StockRefusal(e instanceof Error ? e.message : 'That is not a version.');
  }
}

function writeItem(b: Build, id: string, patch: StockPatch): void {
  const f = (key: string, value: FieldEntry['value'] | undefined) => putField(b, id, `StockItem.${key}`, value);
  if (patch.part !== undefined) f('part', token(pick(STOCK_PARTS, patch.part, 'other')));
  if (patch.model !== undefined) {
    const v = oneWord(patch.model, 'A model');
    f('model', v === undefined ? undefined : identifier(v));
  }
  if (patch.serial !== undefined) {
    const v = oneWord(patch.serial, 'A serial');
    f('serial', v === undefined ? undefined : identifier(v));
  }
  for (const [key, field, what, max] of [
    ['name', 'name', 'A name', MAX_NAME],
    ['bin', 'bin', 'A bin', MAX_WORDS],
    ['rma', 'rma', 'An RMA number', MAX_WORDS],
    ['lentTo', 'lent_to', 'Who has it', MAX_WORDS],
    ['cameFrom', 'came_from', 'Where it came from', MAX_WORDS],
    ['note', 'note', 'A note', MAX_NOTE],
  ] as const) {
    const raw = patch[key];
    if (raw === undefined) continue;
    const v = words(raw, what, max);
    f(field, v === undefined ? undefined : text(v));
  }
  for (const [key, field, what] of [
    ['carrier', 'carrier', 'A carrier'],
    ['tracking', 'tracking', 'A tracking number'],
  ] as const) {
    const raw = patch[key];
    if (raw === undefined) continue;
    const v = shipWords(raw, what);
    f(field, v === undefined ? undefined : text(v));
  }
  if (patch.version !== undefined) {
    const v = patch.version === null || patch.version.trim() === '' ? undefined : spareVersion(patch.version);
    f('version', v === undefined ? undefined : text(v));
    // INV-4: the scheme goes with the version, so the check and the firmware page order it the same way.
    const node = findNode(b.doc, id);
    const model = patch.model !== undefined ? (patch.model ?? '').trim() : node ? (asString(fieldValue(node.fields, 'StockItem.model')) ?? '') : '';
    const platform = v === undefined ? undefined : patch.platform?.trim() || schemeOfModel(b.doc, model) || undefined;
    f('platform', platform === undefined ? undefined : text(platform));
  }
  if (patch.count !== undefined) {
    const v = cleanCount(patch.count);
    f('count', v === undefined ? undefined : uint(v, 32));
  }
  if (patch.due !== undefined) {
    const v = cleanDue(patch.due);
    f('due', v === undefined ? undefined : text(v));
  }
  for (const [key, field, values] of [
    ['offReason', 'off_reason', OFF_REASONS],
    ['wiped', 'wiped', WIPED],
    ['condition', 'condition', CONDITIONS],
  ] as const) {
    const raw = patch[key];
    if (raw === undefined) continue;
    const v = oneOf<string>(values, raw);
    f(field, v === null ? undefined : token(v));
  }
  if (patch.missingSince !== undefined) {
    const v = cleanDue(patch.missingSince);
    f('missing_since', v === undefined ? undefined : text(v));
  }
  if (patch.warrantyEnd !== undefined) {
    const v = cleanDue(patch.warrantyEnd);
    f('warranty_end', v === undefined ? undefined : text(v));
  }
  if (patch.optic !== undefined) f('optic', patch.optic === null ? undefined : encodeOptic(patch.optic));
  if (patch.storeId !== undefined) {
    if (patch.storeId !== null) requireStore(b.doc, patch.storeId);
    putEdge(b, id, 'InStore', patch.storeId);
  }
}

function addOne(b: Build, input: NewStock): string {
  const id = addNode(
    b,
    'StockItem',
    {
      'StockItem.part': token(pick(STOCK_PARTS, input.part, 'other')),
      'StockItem.state': token(pick(STOCK_STATES, input.state, 'spare')),
    },
    input.id,
  );
  if (input.serial && input.count !== undefined && input.count !== 1) throw new StockRefusal('A thing with a serial is one item; give a count only to things without one.');
  const { id: _id, part: _part, state: _state, ...rest } = input;
  writeItem(b, id, rest);
  return id;
}

/** Why a serial cannot be added again: what the item that holds it is now. */
function heldWords(serial: string, state: StockState): string {
  if (state === 'retired') return `${serial} is written off already. Bring it back instead of adding it again.`;
  if (state === 'missing') return `${serial} is marked missing already. Mark it found instead.`;
  return `${serial} is in stock already.`;
}

/** Adds one item, or many (a paste, a file, a box of optics): one undo step either way. A serial already in
 * stock is refused, so a second paste of the same list adds nothing twice. */
export function addStock(doc: Document, input: NewStock | readonly NewStock[], opts?: Actor): { doc: Document; ids: string[] } {
  const rows = Array.isArray(input) ? (input as readonly NewStock[]) : [input as NewStock];
  if (rows.length === 0) return { doc, ids: [] };
  if (rows.length > MAX_ROWS) throw new StockRefusal(`At most ${MAX_ROWS} rows at once.`);
  const serials = new Map(listStock(doc).flatMap((i): [string, StockState][] => (i.serial === null ? [] : [[i.serial, i.state]])));
  const b = begin(doc, opts);
  const ids: string[] = [];
  for (const row of rows) {
    const serial = row.serial?.trim();
    if (serial) {
      const held = serials.get(serial);
      if (held !== undefined) throw new StockRefusal(heldWords(serial, held));
      serials.set(serial, row.state ?? 'spare');
    }
    ids.push(addOne(b, row));
  }
  return { doc: finish(b, rows.length === 1 ? 'add to stock' : `add ${rows.length} to stock`), ids };
}

/** Changes what an item says; what is left out is left as it is. Its state moves through the verbs below. */
export function setStockItem(doc: Document, id: string, patch: StockPatch, opts?: Actor): Document {
  requireItem(doc, id);
  const b = begin(doc, opts);
  writeItem(b, id, patch);
  return finish(b, 'change stock');
}

/** Moves an item to another state, clearing what only the old one needed. */
function moveTo(b: Build, item: StockItemView, state: StockState): void {
  putField(b, item.id, 'StockItem.state', token(state));
  if (state !== 'reserved') putEdge(b, item.id, 'ReservedFor', null);
  if (state !== 'lent') putField(b, item.id, 'StockItem.lent_to', undefined);
  if (state !== 'in_repair') {
    putField(b, item.id, 'StockItem.rma', undefined);
    putEdge(b, item.id, 'ForIssue', null);
  }
  if (state === 'spare' || state === 'retired' || state === 'reserved' || state === 'missing') putField(b, item.id, 'StockItem.due', undefined);
  // ADR-0110: why it was written off and since when it was missing go when it leaves that state.
  if (state !== 'retired') {
    putField(b, item.id, 'StockItem.off_reason', undefined);
    putField(b, item.id, 'StockItem.wiped', undefined);
  }
  if (state !== 'missing') putField(b, item.id, 'StockItem.missing_since', undefined);
  // ADR-0096: carrier and tracking are for the trip; the design's history keeps them once it is over.
  if (state !== 'in_transit') {
    putField(b, item.id, 'StockItem.carrier', undefined);
    putField(b, item.id, 'StockItem.tracking', undefined);
  }
}

/** Splits `n` off a counted item when only some of it moves; the rest stays where it was. Returns the id that moves. */
function split(b: Build, item: StockItemView, n: number | undefined): string {
  if (n === undefined || n >= item.count) return item.id;
  if (!Number.isInteger(n) || n < 1) throw new StockRefusal('Take a whole number, 1 or more.');
  putField(b, item.id, 'StockItem.count', item.count - n === 1 ? undefined : uint(item.count - n, 32));
  const { id: _id, part, state, reservedFor: _r, forIssue: _f, count: _c, optic, ...rest } = item;
  const copy: NewStock = { part, state };
  for (const [k, v] of Object.entries(rest)) if (v !== null) (copy as unknown as Record<string, unknown>)[k] = v;
  if (optic) copy.optic = optic;
  copy.count = n;
  return addOne(b, copy);
}

function verb(doc: Document, id: string, label: string, opts: Actor | undefined, body: (b: Build, item: StockItemView) => void): Document {
  const item = requireItem(doc, id);
  const b = begin(doc, opts);
  body(b, item);
  return finish(b, label);
}

/** It arrived, came back from repair, or was given back: a spare again. */
export function backToSpare(doc: Document, id: string, opts?: Actor & { storeId?: string | null; bin?: string | null }): Document {
  return verb(doc, id, 'back in stock', opts, (b, item) => {
    moveTo(b, item, 'spare');
    writeItem(b, item.id, { storeId: opts?.storeId, bin: opts?.bin });
  });
}

/** Keeps an item for a plan step, so nobody else takes it. `count` splits that many off a counted item. */
export function reserve(doc: Document, id: string, stepId: string, opts?: Actor & { count?: number }): Document {
  requireKind(doc, stepId, 'PlanStep');
  return verb(doc, id, 'reserve spare', opts, (b, item) => {
    if (item.state !== 'spare' && item.state !== 'reserved') throw new StockRefusal(`Only a spare can be reserved; this one is ${STATE_LABEL[item.state].toLowerCase()}.`);
    const movingId = split(b, item, opts?.count);
    const moving = requireItem(b.doc, movingId);
    moveTo(b, moving, 'reserved');
    putEdge(b, moving.id, 'ReservedFor', stepId);
  });
}

/** Sends an item away for repair, with the vendor's RMA number, when it is due back, and the issue it is for. */
export function sendToRepair(doc: Document, id: string, input: { rma?: string; due?: string; issueId?: string | null } = {}, opts?: Actor): Document {
  if (input.issueId) requireKind(doc, input.issueId, 'Issue');
  return verb(doc, id, 'send for repair', opts, (b, item) => {
    moveTo(b, item, 'in_repair');
    writeItem(b, item.id, { rma: input.rma, due: input.due });
    if (input.issueId !== undefined) putEdge(b, item.id, 'ForIssue', input.issueId);
  });
}

/** Lends an item out: who has it and when it is due back. `count` splits that many off a counted item. */
export function lend(doc: Document, id: string, input: { to: string; due?: string; count?: number }, opts?: Actor): Document {
  const to = words(input.to, 'Who has it');
  if (to === undefined) throw new StockRefusal('Say who has it.');
  return verb(doc, id, 'lend', opts, (b, item) => {
    const movingId = split(b, item, input.count);
    const moving = requireItem(b.doc, movingId);
    moveTo(b, moving, 'lent');
    writeItem(b, moving.id, { lentTo: to, due: input.due });
  });
}

/** Marks an item ordered, with when it is due. */
export function markOnOrder(doc: Document, id: string, input: { due?: string } = {}, opts?: Actor): Document {
  return verb(doc, id, 'on order', opts, (b, item) => {
    moveTo(b, item, 'on_order');
    writeItem(b, item.id, { due: input.due });
  });
}

const ORDERED: readonly StockState[] = ['on_order', 'in_transit'];

function requireOrdered(item: StockItemView, what: string): void {
  if (!ORDERED.includes(item.state)) throw new StockRefusal(`Only something on order or in transit ${what}; this one is ${STATE_LABEL[item.state].toLowerCase()}.`);
}

/** ADR-0096: it has been shipped. Who is bringing it, their tracking number and when it is expected, all optional and
 * typed (nothing is looked up). One undo step. */
export function shipStock(doc: Document, id: string, input: { carrier?: string; tracking?: string; due?: string } = {}, opts?: Actor): Document {
  return verb(doc, id, 'shipped', opts, (b, item) => {
    if (item.state !== 'on_order') throw new StockRefusal(`Only something on order can be shipped; this one is ${STATE_LABEL[item.state].toLowerCase()}.`);
    moveTo(b, item, 'in_transit');
    writeItem(b, item.id, { carrier: input.carrier, tracking: input.tracking, due: input.due });
  });
}

/** ADR-0096: it arrived, into a store and bin: a spare. Carrier and tracking go with the trip. One undo step.
 * `count` takes that many off a counted order and leaves the rest on order (as reserve and lend split); `serial`
 * names the one that arrived, as a box is scanned off the truck (VER-6), so it needs a count of one, and a serial
 * already in stock is refused as `addStock` refuses it. */
export function receiveStock(
  doc: Document,
  id: string,
  input: { storeId?: string | null; bin?: string | null; count?: number; serial?: string } = {},
  opts?: Actor,
): Document {
  const serial = input.serial?.trim() || undefined;
  if (serial !== undefined) {
    const item = requireItem(doc, id);
    if ((input.count ?? item.count) !== 1) throw new StockRefusal('A thing with a serial is one item; receive one at a time.');
    const held = listStock(doc).find((i) => i.serial === serial && i.id !== id);
    if (held) throw new StockRefusal(heldWords(serial, held.state));
  }
  return verb(doc, id, 'arrived', opts, (b, item) => {
    requireOrdered(item, 'can arrive');
    const movingId = split(b, item, input.count);
    const moving = requireItem(b.doc, movingId);
    moveTo(b, moving, 'spare');
    writeItem(b, moving.id, { storeId: input.storeId, bin: input.bin, ...(serial !== undefined ? { serial } : {}) });
  });
}

/** The model, condition and warranty end of a box just made for something that arrived; empty ones are left unsaid. */
export function describeBox(doc: Document, chassisId: string, said: { model?: string; condition?: Condition | null; warrantyEnd?: string | null }, opts?: Actor): Document {
  const b = begin(doc, opts);
  if (said.model) putField(b, chassisId, 'Chassis.model', identifier(said.model));
  if (said.condition) putField(b, chassisId, 'Chassis.condition', token(said.condition));
  if (said.warrantyEnd) putField(b, chassisId, 'Chassis.warranty_end', text(said.warrantyEnd));
  return b.ops.length === 0 ? doc : finish(b, 'set the box');
}

/** ADR-0096 decision 5: an ordered device arrives as a device to place: a sketch device pinned at `spot` on the canvas
 * with the item's model and serial. The item ends, or its count drops by one. One undo step. */
export function arriveAsDevice(doc: Document, id: string, spot: { x: number; y: number }, opts?: Actor): { doc: Document; deviceId: string; chassisId: string } {
  const item = requireItem(doc, id);
  if (item.part !== 'device') throw new StockRefusal('Only a device can arrive as a device to place.');
  requireOrdered(item, 'can arrive');
  const from = doc.batches.length;
  const box = createFreeBox(doc, { x: spot.x, y: spot.y, actor: opts?.actor, now: opts?.now });
  const b = begin(box.doc, opts);
  if (item.model !== null) putField(b, box.chassisId, 'Chassis.model', identifier(item.model));
  if (item.serial !== null) putField(b, box.chassisId, 'Chassis.serial', identifier(item.serial));
  if (item.condition !== null) putField(b, box.chassisId, 'Chassis.condition', token(item.condition));
  if (item.warrantyEnd !== null) putField(b, box.chassisId, 'Chassis.warranty_end', text(item.warrantyEnd));
  if (item.count > 1) putField(b, item.id, 'StockItem.count', item.count - 1 === 1 ? undefined : uint(item.count - 1, 32));
  else removeItem(b, item.id);
  return { doc: foldFrom(finish(b, 'arrived as a device'), from, 'arrived as a device'), deviceId: box.deviceId, chassisId: box.chassisId };
}

export interface WriteOff {
  /** Required: nobody writes something off for a reason they did not pick. */
  reason: OffReason;
  /** The item's note; left out it stays as it is, `null` or '' clears it. */
  note?: string | null;
  wiped?: Wiped;
  /** For a counted item: how many of it. Left out, all of it. */
  count?: number;
}

function requireReason(reason: OffReason | undefined): OffReason {
  const r = oneOf(OFF_REASONS, reason);
  if (r === null) throw new StockRefusal('Say why it is being written off.');
  return r;
}

/** Writes an item off (ADR-0110): broken, lost, sold and so on. It stays listed under Written off, with its serial
 * and history. One undo step. */
export function writeOff(doc: Document, id: string, input: WriteOff, opts?: Actor): Document {
  const reason = requireReason(input.reason);
  return verb(doc, id, 'write off', opts, (b, item) => {
    const movingId = split(b, item, input.count);
    const moving = requireItem(b.doc, movingId);
    moveTo(b, moving, 'retired');
    writeItem(b, moving.id, { offReason: reason, note: input.note });
    putField(b, moving.id, 'StockItem.wiped', oneOf(WIPED, input.wiped) === null ? undefined : token(input.wiped!));
  });
}

/** The day a mark is made, as the other dates are written. */
const dayOf = (ms: number): string => new Date(ms).toISOString().slice(0, 10);

/** Marks an item missing: it should be here and is not. `since` is today unless said; a day already recorded
 * stays. It counts as a spare nowhere until it is found (`backToSpare`). */
export function markMissing(doc: Document, id: string, opts?: Actor & { count?: number; since?: string }): Document {
  return verb(doc, id, 'mark missing', opts, (b, item) => {
    if (item.state === 'retired') throw new StockRefusal('It is written off. Bring it back first.');
    const movingId = split(b, item, opts?.count);
    const moving = requireItem(b.doc, movingId);
    moveTo(b, moving, 'missing');
    writeItem(b, moving.id, { missingSince: opts?.since ?? moving.missingSince ?? dayOf(b.now) });
  });
}

/** Takes `count` of an item out of stock (a lead used, an optic fitted by hand): the item ends, or its count drops. */
export function takeFromStock(doc: Document, id: string, count?: number, opts?: Actor): Document {
  return verb(doc, id, 'take from stock', opts, (b, item) => {
    const n = count ?? 1;
    if (!Number.isInteger(n) || n < 1) throw new StockRefusal('Take a whole number, 1 or more.');
    if (n > item.count) throw new StockRefusal(`There ${item.count === 1 ? 'is' : 'are'} only ${item.count}.`);
    if (n === item.count) removeItem(b, item.id);
    else putField(b, item.id, 'StockItem.count', item.count - n === 1 ? undefined : uint(item.count - n, 32));
  });
}

function removeItem(b: Build, id: string): void {
  const edges = (['InStore', 'ReservedFor', 'ForIssue'] as const).flatMap((k) => edgesOut(b.doc, id, k).map((e) => e.id));
  tombstone(b, new Set([id]), new Set(edges));
}

/** `count` of an order or a delivery on its way have arrived by another road (ADR-0111 7.9): the drawn item
 * ends, or its count drops by that many. */
export function endOrdered(doc: Document, id: string, count: number, opts?: Actor): Document {
  return verb(doc, id, 'arrived', opts, (b, item) => {
    requireOrdered(item, 'can arrive');
    if (!Number.isInteger(count) || count < 1 || count > item.count) throw new StockRefusal(`Only ${item.count} of those are still to come.`);
    if (count === item.count) removeItem(b, item.id);
    else putField(b, item.id, 'StockItem.count', item.count - count === 1 ? undefined : uint(item.count - count, 32));
  });
}

/** Removes an item typed by mistake. Something used or fitted goes through `takeFromStock` or a swap instead. */
export function removeStock(doc: Document, id: string, opts?: Actor): Document {
  return verb(doc, id, 'remove from stock', opts, (b, item) => removeItem(b, item.id));
}

// ---------------------------------------------------------------------------
// Stock levels

/** Keeps at least `atLeast` spares of `model`; 0 removes the level. One level per model: setting one again changes it. */
export function setStockLevel(doc: Document, model: string, atLeast: number, opts?: Actor): Document {
  const m = oneWord(model, 'A model');
  if (m === undefined) throw new StockRefusal('Name the model.');
  if (!Number.isInteger(atLeast) || atLeast < 0 || atLeast > 1_000_000) throw new StockRefusal('Keep a whole number, 0 or more.');
  const had = stockLevels(doc).filter((l) => l.model === m);
  const b = begin(doc, opts);
  if (atLeast === 0) {
    tombstone(b, new Set(had.map((l) => l.id)), new Set());
  } else if (had.length === 0) {
    addNode(b, 'StockLevel', { 'StockLevel.model': identifier(m), 'StockLevel.at_least': uint(atLeast, 32) });
  } else {
    setNodeFieldIfChanged(b, had[0]!.id, 'StockLevel.at_least', atLeast);
    if (had.length > 1) tombstone(b, new Set(had.slice(1).map((l) => l.id)), new Set());
  }
  return finish(b, atLeast === 0 ? 'remove stock level' : 'set stock level');
}

function setNodeFieldIfChanged(b: Build, id: string, key: string, n: number): void {
  if (asNumber(fieldValue(findNode(b.doc, id)!.fields, key)) === n) return;
  setNodeField(b, id, key, uint(n, 32));
}

// ---------------------------------------------------------------------------
// Fitting from stock, and what comes out

/** What happens to the part that comes out: back on the shelf, away for repair, retired, or not kept at all. */
export type OldPartTo = 'spare' | 'in_repair' | 'retired' | 'gone';

export interface SwapFromStock extends Actor {
  oldTo: OldPartTo;
  /** For `in_repair`: the RMA number, when it is due back, and the issue it is for. */
  rma?: string;
  due?: string;
  issueId?: string | null;
  /** Where the old part goes, when it stays. */
  storeId?: string | null;
  bin?: string;
  /** For `retired`: why it is written off, and whether its data was wiped. */
  reason?: OffReason;
  wiped?: Wiped;
  note?: string;
}

/** Fits a spare in place of a fitted Card, PowerSupply or optic: the part takes the spare's model and serial
 * (an optic its whole description), the spare leaves stock, and the old part becomes an item that remembers
 * where it was. One undo step. */
export function swapFromStock(doc: Document, partId: string, itemId: string, opts: SwapFromStock): Document {
  const old = partOf(doc, partId);
  if (!old) throw new StockRefusal('That part is not in the design any more.');
  const spare = requireItem(doc, itemId);
  if (spare.state !== 'spare' && spare.state !== 'reserved') throw new StockRefusal(`That item is ${STATE_LABEL[spare.state].toLowerCase()}, not on hand.`);
  if (spare.part !== old.part) throw new StockRefusal(`That is a ${PART_LABEL[spare.part].toLowerCase()}, and this is a ${PART_LABEL[old.part].toLowerCase()}.`);
  if (opts.oldTo === 'retired') requireReason(opts.reason);
  const from = doc.batches.length;
  const now = opts.now ?? Date.now();
  const at = { actor: opts.actor, now };
  const where = whereFitted(doc, partId);
  const port = parseNodeId(partId).kind === 'PhysicalPort' ? findNode(doc, partId) : undefined;
  const oldOptic = port ? opticOf(port) : undefined;

  let working = fitSpare(doc, partId, spare, at);
  working = takeFromStock(working, spare.id, 1, at);
  if (opts.oldTo !== 'gone') {
    const kept: NewStock = {
      part: old.part,
      state: opts.oldTo,
      model: old.model ?? undefined,
      serial: old.serial ?? undefined,
      warrantyEnd: old.warrantyEnd ?? undefined,
      cameFrom: where || undefined,
      storeId: (opts.storeId !== undefined ? opts.storeId : spare.storeId) ?? undefined,
      bin: opts.bin,
      optic: oldOptic ?? undefined,
      rma: opts.oldTo === 'in_repair' ? opts.rma : undefined,
      due: opts.oldTo === 'in_repair' ? opts.due : undefined,
      offReason: opts.oldTo === 'retired' ? opts.reason : undefined,
      wiped: opts.oldTo === 'retired' ? opts.wiped : undefined,
      note: opts.note,
    };
    const added = addStockAllowingDuplicate(working, kept, at);
    working = added.doc;
    if (opts.oldTo === 'in_repair' && opts.issueId) {
      requireKind(working, opts.issueId, 'Issue');
      const b = begin(working, at);
      putEdge(b, added.id, 'ForIssue', opts.issueId);
      working = finish(b, 'for issue');
    }
  }
  return relabel(foldFrom(working, from), from, 'swap part from stock');
}

/** The old part's own serial was never in stock, but a design typed twice could hold it: it is kept anyway. */
function addStockAllowingDuplicate(doc: Document, input: NewStock, opts: Actor): { doc: Document; id: string } {
  const b = begin(doc, opts);
  const id = addOne(b, input);
  return { doc: finish(b, 'into stock'), id };
}

function fitSpare(doc: Document, partId: string, spare: StockItemView, opts: Actor): Document {
  // The new part is here: a "not found" mark on the old one does not carry to it.
  if (missingSinceOf(doc, partId) !== null) doc = setMissing(doc, partId, null, opts);
  switch (parseNodeId(partId).kind) {
    case 'Card': {
      const w = setCardField(setWarrantyEnd(doc, partId, spare.warrantyEnd, opts), partId, 'serial', spare.serial, opts);
      return spare.model === null ? w : setCardField(w, partId, 'model', spare.model, opts);
    }
    case 'PowerSupply': {
      const w = setSupplyField(setWarrantyEnd(doc, partId, spare.warrantyEnd, opts), partId, 'serial', spare.serial, opts);
      return spare.model === null ? w : setSupplyField(w, partId, 'model', spare.model, opts);
    }
    default: {
      const optic: Optic = { ...(spare.optic ?? {}) };
      if (spare.model !== null) optic.part = spare.model;
      if (spare.serial !== null) optic.serial = spare.serial;
      else delete optic.serial;
      return setOptic(doc, partId, optic, opts);
    }
  }
}

export interface FromFitted extends Actor {
  storeId?: string | null;
  bin?: string;
  /** For `retired`: why, and whether its data was wiped. */
  reason?: OffReason;
  wiped?: Wiped;
  note?: string | null;
}

/** Takes a fitted part's details into stock without changing the drawing: for a part about to come out by hand.
 * `partId` is the Card, PowerSupply or optic port. */
export function stockFromFitted(doc: Document, partId: string, state: StockState, opts?: FromFitted): { doc: Document; id: string } {
  const p = partOf(doc, partId);
  if (!p) throw new StockRefusal('That part is not in the design any more.');
  const port = parseNodeId(partId).kind === 'PhysicalPort' ? findNode(doc, partId) : undefined;
  const b = begin(doc, opts);
  const id = addOne(b, {
    part: p.part,
    state,
    model: p.model ?? undefined,
    serial: p.serial ?? undefined,
    warrantyEnd: p.warrantyEnd ?? undefined,
    cameFrom: whereFitted(doc, partId) || undefined,
    storeId: opts?.storeId ?? undefined,
    bin: opts?.bin,
    optic: (port && opticOf(port)) || undefined,
    offReason: state === 'retired' ? opts?.reason : undefined,
    wiped: state === 'retired' ? opts?.wiped : undefined,
    note: opts?.note ?? undefined,
  });
  return { doc: finish(b, 'into stock'), id };
}

/** Takes a fitted part out of the drawing and into stock in one undo step: the card (and its ports) or power supply
 * comes out, an optic's cage is marked empty, and the part becomes an item that remembers where it was. */
export function takeOutToStock(doc: Document, partId: string, state: StockState, opts?: FromFitted): { doc: Document; id: string } {
  const from = doc.batches.length;
  const now = opts?.now ?? Date.now();
  const at = { ...opts, now };
  const kept = stockFromFitted(doc, partId, state, at);
  const kind = parseNodeId(partId).kind;
  const out = kind === 'Card' ? removeCard(kept.doc, partId, at) : kind === 'PowerSupply' ? removeSupply(kept.doc, partId, at) : setOptic(kept.doc, partId, null, at);
  return { doc: relabel(foldFrom(out, from), from, state === 'retired' ? 'write off' : 'take out into stock'), id: kept.id };
}

// ---------------------------------------------------------------------------
// A whole device out of the drawing (ADR-0110)

/** A card, power supply or optic in a device that has a model, a serial or a warranty date to keep. */
export interface DevicePart {
  id: string;
  part: StockPart;
  model: string | null;
  serial: string | null;
  warrantyEnd: string | null;
  /** Where it is in the device: "slot 1", "power 0", a port's label. */
  where: string;
}

const fieldText = (doc: Document, id: string, key: string): string | null => {
  const n = findNode(doc, id);
  return n ? (asString(fieldValue(n.fields, key)) ?? null) : null;
};

/** The device a chassis belongs to, and every chassis of it (an HA pair or a stack has more than one). */
export function unitsOf(doc: Document, chassisId: string): { deviceId: string; chassisIds: string[] } {
  const deviceId = edgesIn(doc, chassisId, 'HasChassis')[0]?.from;
  if (!deviceId || !live(doc, chassisId)) throw new StockRefusal('That device is not in the design any more.');
  const others = edgesOut(doc, deviceId, 'HasChassis')
    .map((e) => e.to)
    .filter((id) => id !== chassisId && live(doc, id) !== undefined);
  return { deviceId, chassisIds: [chassisId, ...others] };
}

/** The fitted parts of one chassis that are worth their own row: the ones with a model, a serial or a warranty date. */
function partsIn(doc: Document, chassisId: string): DevicePart[] {
  const cards: string[] = [];
  const walk = (host: string) => {
    for (const e of edgesOut(doc, host, 'HasCard')) {
      if (live(doc, e.to) === undefined) continue;
      cards.push(e.to);
      walk(e.to);
    }
  };
  walk(chassisId);
  const supplies = edgesOut(doc, chassisId, 'FittedIn').map((e) => e.to);
  const ports = new Set([
    ...edgesOut(doc, chassisId, 'HasPort').map((e) => e.to),
    ...cards.flatMap((c) => edgesIn(doc, c, 'OnCard').map((e) => e.from)),
  ]);
  const out: DevicePart[] = [];
  for (const id of [...cards, ...supplies, ...ports]) {
    const p = partOf(doc, id);
    if (!p || (p.model === null && p.serial === null && p.warrantyEnd === null)) continue;
    const kind = parseNodeId(id).kind;
    const where =
      kind === 'Card'
        ? slotPath(doc, id)
        : kind === 'PowerSupply'
          ? `power ${fieldText(doc, id, 'PowerSupply.slot') ?? ''}`.trim()
          : (fieldText(doc, id, 'PhysicalPort.label') ?? 'a port');
    out.push({ id, ...p, where });
  }
  return out;
}

/** The parts of the whole device, or of the one unit named. */
export const deviceParts = (doc: Document, chassisId: string, onlyThisUnit = false): DevicePart[] =>
  (onlyThisUnit ? [chassisId] : unitsOf(doc, chassisId).chassisIds).flatMap((c) => partsIn(doc, c));

/** Where a chassis or a passive thing is, in words: "Rack 2 · U12". '' when it is not placed. */
export function placedWhere(doc: Document, id: string): string {
  const mounted = edgesOut(doc, id, 'MountedIn')[0];
  if (mounted) {
    const u = asNumber(fieldValue(mounted.fields, 'MountedIn.position_u'));
    return [fieldText(doc, mounted.to, 'Rack.label') ?? 'a rack', u === undefined ? null : `U${u}`].filter((x) => x !== null).join(' · ');
  }
  const sits = edgesOut(doc, id, 'SitsOn')[0];
  if (sits) return fieldText(doc, sits.to, 'PassiveNode.label') ?? 'a shelf';
  const fixed = edgesOut(doc, id, 'FixedTo')[0];
  if (fixed) return fieldText(doc, fixed.to, 'PassiveNode.label') ?? fieldText(doc, fixed.to, 'Surface.label') ?? 'a wall';
  return '';
}

export interface TakeDeviceOut extends Actor {
  /** `retired` writes it off; `spare` keeps it on the shelf. */
  state: 'retired' | 'spare';
  /** For a device with several units (a pair, a stack): only the one named, and the rest stay. */
  onlyThisUnit?: boolean;
  /** Required when writing off. */
  reason?: OffReason;
  /** The note on the device's item. */
  note?: string | null;
  wiped?: Wiped;
  /** When writing off: what happens to each listed part. Left out, `with`: written off with the device.
   * Keeping the device as a spare keeps every part as a spare. */
  parts?: Readonly<Record<string, 'with' | 'keep'>>;
}

/** Takes a whole device out of the drawing and into stock, as one undo step: its cables go with it
 * (`removeChassis`), and it becomes an item that keeps its model, serial, name, firmware, condition and where
 * it was. Each unit of a pair or stack becomes its own item, or only the one named goes (`onlyThisUnit`). When the
 * whole device goes, its pages and photo and its custom field values go to the first item; while a unit stays, they
 * stay with the device. Returns the device items, the one for `chassisId` first. */
export function takeDeviceOutToStock(doc: Document, chassisId: string, input: TakeDeviceOut): { doc: Document; ids: string[] } {
  const reason = input.state === 'retired' ? requireReason(input.reason) : undefined;
  const { deviceId, chassisIds: units } = unitsOf(doc, chassisId);
  const one = input.onlyThisUnit === true && units.length > 1;
  const chassisIds = one ? [chassisId] : units;
  const from = doc.batches.length;
  const at = { actor: input.actor, now: input.now ?? Date.now() };
  const b = begin(doc, at);
  const hostname = fieldText(doc, deviceId, 'Device.hostname');
  const version = fieldText(doc, deviceId, 'Device.os_version');
  const platform = fieldText(doc, deviceId, 'Device.platform');
  const words120 = (v: string | null): string | undefined => v?.trim().slice(0, MAX_WORDS) || undefined;

  const ids = chassisIds.map((c) => {
    const id = addOne(b, {
      part: 'device',
      state: input.state,
      name: words120(fieldText(doc, c, 'Chassis.hostname') ?? hostname),
      condition: oneOf(CONDITIONS, fieldText(doc, c, 'Chassis.condition')) ?? undefined,
      cameFrom: words120(placedWhere(doc, c)),
      offReason: reason,
      wiped: input.state === 'retired' ? input.wiped : undefined,
      note: input.note ?? undefined,
    });
    // Copied as the design holds them: a value the drawing already has is never refused on the way out.
    for (const [key, value] of [
      ['StockItem.model', fieldText(doc, c, 'Chassis.model')],
      ['StockItem.serial', fieldText(doc, c, 'Chassis.serial')],
    ] as const) {
      if (value !== null) putField(b, id, key, identifier(value));
    }
    const warranty = fieldText(doc, c, 'Chassis.warranty_end');
    if (warranty !== null) putField(b, id, 'StockItem.warranty_end', text(warranty));
    if (version !== null) {
      putField(b, id, 'StockItem.version', text(version));
      if (platform !== null) putField(b, id, 'StockItem.platform', text(platform));
    }
    return id;
  });

  for (const p of chassisIds.flatMap((c) => partsIn(doc, c))) {
    const keep = input.state === 'spare' || input.parts?.[p.id] === 'keep';
    const port = parseNodeId(p.id).kind === 'PhysicalPort' ? findNode(doc, p.id) : undefined;
    const id = addOne(b, {
      part: p.part,
      state: keep ? 'spare' : 'retired',
      cameFrom: words120(whereFitted(doc, p.id)),
      optic: (port && opticOf(port)) || undefined,
      offReason: keep ? undefined : reason,
    });
    if (p.model !== null) putField(b, id, 'StockItem.model', identifier(p.model));
    if (p.serial !== null) putField(b, id, 'StockItem.serial', identifier(p.serial));
    if (p.warrantyEnd !== null) putField(b, id, 'StockItem.warranty_end', text(p.warrantyEnd));
  }

  if (!one) carryToItem(b, deviceId, ids[0]!);
  const out = (one ? removeUnit : removeChassis)(finish(b, 'into stock'), chassisId, at);
  const label = input.state === 'retired' ? 'write off' : 'take out into stock';
  return { doc: foldFrom(out, from, label), ids };
}

/** A removed device's pages (the photo is one) and custom field values move to the item it became. */
function carryToItem(b: Build, deviceId: string, itemId: string): void {
  for (const e of edgesIn(b.doc, deviceId, 'DocOn')) {
    tombstone(b, new Set(), new Set([e.id]));
    addEdge(b, 'DocOn', e.from, itemId);
  }
  for (const e of edgesOut(b.doc, deviceId, 'HasFieldValue')) {
    const value = live(b.doc, e.to);
    const v = value && asString(fieldValue(value.fields, 'FieldValue.value'));
    const def = value && asString(fieldValue(value.fields, 'FieldValue.definition'));
    if (v === undefined || def === undefined) continue;
    const copy = addNode(b, 'FieldValue', { 'FieldValue.value': text(v), 'FieldValue.definition': text(def) });
    addEdge(b, 'HasFieldValue', itemId, copy);
  }
}

// ---------------------------------------------------------------------------
// Fitted and not found (ADR-0110): the mark stays on the drawing until someone finds it or takes it out

export const MARKABLE_KINDS = ['Chassis', 'Card', 'PowerSupply', 'PassiveNode'] as const;
export type MarkableKind = (typeof MARKABLE_KINDS)[number];

export const isMarkable = (id: string): boolean => (MARKABLE_KINDS as readonly string[]).includes(parseNodeId(id).kind);

/** The day a fitted thing was marked "not found since", or null. */
export function missingSinceOf(doc: Document, id: string): string | null {
  const n = live(doc, id);
  if (!n || !isMarkable(id)) return null;
  return asString(fieldValue(n.fields, `${parseNodeId(id).kind}.missing_since`)) ?? null;
}

/** Marks a fitted chassis, card, power supply or passive thing not found since `since`, or clears the mark when
 * `since` is null ("Found it"). One undo step; nothing when nothing changes. */
export function setMissing(doc: Document, id: string, since: string | null, opts?: Actor): Document {
  if (!live(doc, id) || !isMarkable(id)) throw new StockRefusal('That is not in the design any more.');
  const v = since === null ? undefined : cleanDue(since);
  const b = begin(doc, opts);
  putField(b, id, `${parseNodeId(id).kind}.missing_since`, v === undefined ? undefined : text(v));
  return b.ops.length === 0 ? doc : finish(b, v === undefined ? 'found it' : 'mark not found');
}

/** The condition recorded on a chassis, or null. */
export const conditionOf = (doc: Document, chassisId: string): Condition | null => oneOf(CONDITIONS, fieldText(doc, chassisId, 'Chassis.condition'));

/** Sets or clears a fitted device's condition. One undo step; nothing when nothing changes. */
export function setCondition(doc: Document, chassisId: string, condition: Condition | null, opts?: Actor): Document {
  if (!live(doc, chassisId) || parseNodeId(chassisId).kind !== 'Chassis') throw new StockRefusal('That device is not in the design any more.');
  const b = begin(doc, opts);
  putField(b, chassisId, 'Chassis.condition', condition === null ? undefined : token(condition));
  return b.ops.length === 0 ? doc : finish(b, 'set Chassis.condition');
}

// ---------------------------------------------------------------------------
// Warranty end (ADR-0110)

export const WARRANTY_KINDS = ['Chassis', 'Card', 'PowerSupply'] as const;

/** The last day of a fitted chassis's, card's or power supply's warranty, or null. */
export function warrantyEndOf(doc: Document, id: string): string | null {
  return fieldText(doc, id, `${parseNodeId(id).kind}.warranty_end`);
}

/** Sets or clears it on a fitted thing; a spare's goes through `setStockItem`. One undo step; nothing when nothing
 * changes. */
export function setWarrantyEnd(doc: Document, id: string, end: string | null, opts?: Actor): Document {
  const kind = parseNodeId(id).kind;
  if (!live(doc, id) || !(WARRANTY_KINDS as readonly string[]).includes(kind)) throw new StockRefusal('That is not in the design any more.');
  const v = cleanDue(end);
  const b = begin(doc, opts);
  putField(b, id, `${kind}.warranty_end`, v === undefined ? undefined : text(v));
  return b.ops.length === 0 ? doc : finish(b, `set ${kind}.warranty_end`);
}

/** A custom date field a person made for this before it was built in. */
const OWN_WARRANTY_FIELD = /^warranty ends?$/i;

/** The blank warranty ends that a custom "Warranty end" date field has a day for. A device's value goes to each of
 * its chassis. */
export function warrantyCopies(doc: Document, defs: readonly FieldDefView[]): { id: string; end: string }[] {
  const fields = listFieldDefs(defs).filter((d) => d.type === 'date' && (d.appliesTo === 'part' || d.appliesTo === 'device') && OWN_WARRANTY_FIELD.test(d.name.trim()));
  if (fields.length === 0) return [];
  const out = new Map<string, string>();
  const offer = (owner: string, targets: readonly string[]) => {
    const end = fields.map((d) => customValue(doc, owner, d.id)).find((v) => v !== undefined && /^\d{4}-\d{2}-\d{2}$/.test(v));
    if (end === undefined) return;
    for (const id of targets) if (warrantyEndOf(doc, id) === null) out.set(id, end);
  };
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined) continue;
    if (n.id.startsWith(ITEM_PREFIX)) offer(n.id, [n.id]);
    else if (n.id.startsWith(DEVICE_PREFIX))
      offer(
        n.id,
        edgesOut(doc, n.id, 'HasChassis')
          .map((e) => e.to)
          .filter((c) => live(doc, c) !== undefined),
      );
  }
  return [...out].map(([id, end]) => ({ id, end }));
}

/** Fills those blanks in one undo step. The custom field and its values stay. */
export function copyWarrantyDates(doc: Document, defs: readonly FieldDefView[], opts?: Actor): Document {
  const copies = warrantyCopies(doc, defs);
  if (copies.length === 0) return doc;
  const b = begin(doc, opts);
  for (const c of copies) putField(b, c.id, `${parseNodeId(c.id).kind}.warranty_end`, text(c.end));
  return finish(b, 'copy warranty ends');
}

/** Today, as the mark is written. */
export const todayDay = (now = Date.now()): string => dayOf(now);

export interface FittedMissing {
  id: string;
  kind: MarkableKind;
  title: string;
  model: string | null;
  serial: string | null;
  /** Where it is drawn: "Rack 2 · U12", "core-sw1 · slot 1". */
  where: string;
  since: string;
  /** For a chassis: itself; for a card or supply, the chassis it is in. */
  chassisId: string | null;
}

/** Every fitted thing marked not found, oldest mark first. */
export function fittedMissing(doc: Document): FittedMissing[] {
  const out: FittedMissing[] = [];
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || !isMarkable(n.id)) continue;
    const since = missingSinceOf(doc, n.id);
    if (since === null) continue;
    const kind = parseNodeId(n.id).kind as MarkableKind;
    const model = fieldText(doc, n.id, `${kind}.model`);
    const serial = fieldText(doc, n.id, `${kind}.serial`);
    let title: string;
    let where: string;
    let chassisId: string | null = null;
    if (kind === 'Chassis') {
      const device = edgesIn(doc, n.id, 'HasChassis')[0]?.from;
      title = fieldText(doc, n.id, 'Chassis.hostname') ?? (device ? fieldText(doc, device, 'Device.hostname') : null) ?? model ?? 'A device';
      where = placedWhere(doc, n.id);
      chassisId = n.id;
    } else if (kind === 'PassiveNode') {
      title = fieldText(doc, n.id, 'PassiveNode.label') ?? model ?? 'A passive thing';
      where = placedWhere(doc, n.id);
    } else {
      chassisId = kind === 'Card' ? chassisOfCard(doc, n.id) : (edgesIn(doc, n.id, 'FittedIn')[0]?.from ?? null);
      title = model ?? PART_LABEL[kind === 'Card' ? 'card' : 'power_supply'];
      where = whereFitted(doc, n.id);
    }
    out.push({ id: n.id, kind, title, model, serial, where, since, chassisId });
  }
  return out.sort((a, b) => byText(a.since, b.since) || byText(a.title, b.title) || (a.id < b.id ? -1 : 1));
}

/** The item reserved for a plan step, if one is. */
export function reservedFor(doc: Document, stepId: string): StockItemView | null {
  const e = edgesIn(doc, stepId, 'ReservedFor').find((x) => live(doc, x.from) !== undefined);
  return e ? stockItem(doc, e.from) : null;
}

/** Items away for an issue's repair. */
export function stockForIssue(doc: Document, issueId: string): StockItemView[] {
  return edgesIn(doc, issueId, 'ForIssue')
    .map((e) => stockItem(doc, e.from))
    .filter((i): i is StockItemView => i !== null);
}

function relabel(doc: Document, from: number, label: string): Document {
  if (doc.batches.length <= from) return doc;
  const last = doc.batches.length - 1;
  return { ...doc, batches: [...doc.batches.slice(0, last), { ...doc.batches[last]!, label: batchLabel(label) }] };
}

// ---------------------------------------------------------------------------
// Paste and file

/** What a device's own `show inventory` or `show chassis hardware` lists, as stock rows: a box of spares
 * read in a lab switch, or a returned unit's parts. The pasted text is read in the browser and never stored. */
export function stockFromFacts(facts: DeviceFacts, defaults: Pick<NewStock, 'storeId' | 'bin' | 'state'> = {}): NewStock[] {
  const out: NewStock[] = [];
  // INV-4: `show version` names the box itself and what it runs: a spare device, with its firmware.
  const version = facts.version?.trim();
  if (version && !/\s/.test(version) && (facts.model || facts.serial)) {
    out.push({ ...defaults, part: 'device', model: facts.model, serial: facts.serial, name: facts.hostname, version });
  }
  for (const p of facts.parts ?? []) {
    if (!p.model && !p.serial) continue;
    const part: StockPart = p.kind === 'supply' ? 'power_supply' : p.kind;
    out.push({
      ...defaults,
      part,
      model: p.model,
      serial: p.serial,
      name: p.description,
      optic: part === 'optic' ? { part: p.model, serial: p.serial, type: p.description } : undefined,
    });
  }
  return out;
}

const HEADER_WORDS: Record<string, keyof NewStock> = {
  part: 'part',
  kind: 'part',
  type: 'part',
  sort: 'part',
  model: 'model',
  pid: 'model',
  'part number': 'model',
  'part no': 'model',
  sku: 'model',
  name: 'name',
  description: 'name',
  descr: 'name',
  item: 'name',
  serial: 'serial',
  'serial number': 'serial',
  sn: 'serial',
  count: 'count',
  qty: 'count',
  quantity: 'count',
  state: 'state',
  status: 'state',
  bin: 'bin',
  shelf: 'bin',
  location: 'bin',
  due: 'due',
  // ADR-0096: a shipment's carrier and tracking number, as typed.
  carrier: 'carrier',
  courier: 'carrier',
  shipper: 'carrier',
  tracking: 'tracking',
  'tracking number': 'tracking',
  'tracking no': 'tracking',
  awb: 'tracking',
  // INV-4: the firmware it carries.
  condition: 'condition',
  version: 'version',
  firmware: 'version',
  'firmware version': 'version',
  'software version': 'version',
  'os version': 'version',
  rma: 'rma',
  note: 'note',
  notes: 'note',
};

const PART_WORDS: Record<string, StockPart> = {
  card: 'card',
  module: 'card',
  linecard: 'card',
  'line card': 'card',
  optic: 'optic',
  sfp: 'optic',
  transceiver: 'optic',
  xcvr: 'optic',
  psu: 'power_supply',
  'power supply': 'power_supply',
  power_supply: 'power_supply',
  device: 'device',
  switch: 'device',
  router: 'device',
  cable: 'cable',
  lead: 'cable',
  'patch lead': 'cable',
  other: 'other',
};

const STATE_WORDS: Record<string, StockState> = {
  spare: 'spare',
  'on hand': 'spare',
  reserved: 'reserved',
  'on order': 'on_order',
  on_order: 'on_order',
  ordered: 'on_order',
  'in transit': 'in_transit',
  in_transit: 'in_transit',
  shipped: 'in_transit',
  repair: 'in_repair',
  'in repair': 'in_repair',
  in_repair: 'in_repair',
  rma: 'in_repair',
  lent: 'lent',
  retired: 'retired',
  dead: 'retired',
  'written off': 'retired',
  'written-off': 'retired',
  written_off: 'retired',
  scrapped: 'retired',
  missing: 'missing',
  lost: 'missing',
};

/** A part's sort guessed from its model when no column says: optics and power supplies have tell-tale names. */
export function guessPart(model: string | undefined, name?: string): StockPart {
  const s = `${model ?? ''} ${name ?? ''}`.toUpperCase();
  if (/\b(Q?SFP(28|56|-DD|\+)?|XFP|GBIC|CFP\d?|OSFP)\b|SFP-|QSFP|TRANSCEIVER|XCVR|-SR\b|-LR\b/.test(s)) return 'optic';
  if (/\b(PWR|PSU|PEM)\b|PWR-|POWER SUPPLY/.test(s)) return 'power_supply';
  if (/\b(CAT ?5E?|CAT ?6A?|PATCH|LEAD|CABLE|DAC|AOC)\b/.test(s)) return 'cable';
  return 'other';
}

function splitRow(line: string, sep: string): string[] {
  if (sep !== ',') return line.split(sep).map((c) => c.trim());
  const out: string[] = [];
  let cell = '';
  let quoted = false;
  for (let i = 0; i < line.length; i += 1) {
    const c = line[i]!;
    if (quoted) {
      if (c === '"' && line[i + 1] === '"') {
        cell += '"';
        i += 1;
      } else if (c === '"') quoted = false;
      else cell += c;
    } else if (c === '"') quoted = true;
    else if (c === ',') {
      out.push(cell.trim());
      cell = '';
    } else cell += c;
  }
  out.push(cell.trim());
  return out;
}

export interface ReadRows {
  rows: NewStock[];
  /** Lines that were not read, with why, for the dialog to show. */
  skipped: { line: number; why: string }[];
}

/** Reads a pasted list or a CSV/TSV file. With a header row, columns are matched by name ("Model", "Serial",
 * "Qty", "Bin"...); without one, each line is a model and optionally a serial, separated by spaces or a tab.
 * Columns it does not know (a price, a supplier) are left for custom fields and named in `skipped` once. */
export function readStockRows(raw: string, defaults: Pick<NewStock, 'storeId' | 'bin' | 'state'> = {}): ReadRows {
  const lines = raw.split(/\r?\n/);
  const first = lines.find((l) => l.trim() !== '') ?? '';
  const sep = first.includes('\t') ? '\t' : first.includes(',') ? ',' : '';
  const skipped: ReadRows['skipped'] = [];
  const rows: NewStock[] = [];
  const head = sep ? splitRow(first, sep).map((h) => h.toLowerCase().replace(/[#.:_]/g, ' ').replace(/\s+/g, ' ').trim()) : [];
  const columns = head.map((h) => HEADER_WORDS[h]);
  const hasHeader = columns.some((c) => c === 'model' || c === 'serial' || c === 'name');
  const unknown = head.filter((_, i) => hasHeader && columns[i] === undefined && head[i] !== '');
  if (unknown.length > 0) skipped.push({ line: 1, why: `Columns not read: ${unknown.join(', ')}. Add them as custom fields to keep them.` });
  let started = !hasHeader;
  lines.forEach((line, index) => {
    if (line.trim() === '' || line.trim().startsWith('#')) return;
    if (!started) {
      started = true;
      return;
    }
    const n = index + 1;
    const row: NewStock = { part: 'other', ...defaults };
    let partSaid = false;
    if (hasHeader) {
      const cells = splitRow(line, sep);
      columns.forEach((col, i) => {
        const v = cells[i]?.trim();
        if (!col || !v) return;
        if (col === 'part') {
          const p = PART_WORDS[v.toLowerCase()];
          if (p) {
            row.part = p;
            partSaid = true;
          }
        } else if (col === 'state') {
          const s = STATE_WORDS[v.toLowerCase()];
          if (s) row.state = s;
        } else if (col === 'condition') {
          const c = readCondition(v);
          if (c) row.condition = c;
        } else if (col === 'count') {
          const c = Number(v);
          if (Number.isInteger(c) && c >= 1) row.count = c;
        } else if (col === 'version') {
          // One word, as the vendor writes it; anything else is left for the person to type.
          const clean = oneLine(v);
          if (clean !== '' && !/\s/.test(clean)) row.version = clean;
        } else if (col === 'carrier' || col === 'tracking') {
          // A file's hidden characters go here, not in a refusal of the whole list (ADR-0096).
          const clean = oneLine(v);
          if (clean !== '') row[col] = clean;
        } else (row as unknown as Record<string, string>)[col] = v;
      });
    } else {
      const cells = sep ? splitRow(line, sep).filter((c) => c !== '') : line.trim().split(/\s+/);
      row.model = cells[0];
      if (cells[1]) row.serial = cells[1];
      if (cells.length > 2) row.name = cells.slice(2).join(' ');
    }
    if (!row.model && !row.serial && !row.name) {
      skipped.push({ line: n, why: 'nothing to read' });
      return;
    }
    for (const [k, what] of [['model', 'model'], ['serial', 'serial']] as const) {
      const v = row[k];
      if (v !== undefined && !/^[\x21-\x7e]+$/.test(v)) {
        skipped.push({ line: n, why: `the ${what} "${v}" has a space in it` });
        return;
      }
    }
    if (!partSaid) row.part = guessPart(row.model, row.name);
    if (row.serial && row.count !== undefined && row.count !== 1) {
      skipped.push({ line: n, why: 'a serial and a count; a thing with a serial is one item' });
      return;
    }
    if (row.part === 'optic' && row.model) row.optic = { part: row.model, ...(row.serial ? { serial: row.serial } : {}) };
    rows.push(row);
  });
  return { rows, skipped };
}
