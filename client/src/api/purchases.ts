// Purchases (ADR-0111). Wire shapes are `design_api/purchase_routes.rs`.
//
// There are two types of purchase and of list row, never one with blanks (decision 3.2): what
// someone with Receive alone is answered has no price, total, currency or file kind to read,
// and the parsers build it field by field so an extra one could not come through.

import { concatBytes, u32LE, utf8 } from '../crypto/bytes';
import { ApiRefusal } from './errors';
import { body } from './fieldDefinitions';
import { arrayOf, asRec, bool, int, jsonObject, oneOf, optInt, optStr, str, type Rec } from './json';
import { signedFetch } from './signedFetch';

export type Level = 'receive' | 'read' | 'edit';
const LEVELS: readonly Level[] = ['receive', 'read', 'edit'];

/** Read or Edit: prices are sent. */
export const seesPrices = (levels: readonly Level[]): boolean => levels.includes('read') || levels.includes('edit');
export const mayEdit = (levels: readonly Level[]): boolean => levels.includes('edit');
/** Receive or Edit: may record slips and add slip photos. */
export const mayReceive = (levels: readonly Level[]): boolean => levels.includes('receive') || levels.includes('edit');

export type PurchaseState = 'open' | 'closed' | 'voided';
const STATES: readonly PurchaseState[] = ['open', 'closed', 'voided'];

export type Condition = '' | 'new' | 'refurbished' | 'used';
const CONDITIONS: readonly Condition[] = ['', 'new', 'refurbished', 'used'];

export interface Supplier {
  id: string;
  name: string;
  version: number;
}

export interface SupplierRef {
  id: string;
  name: string;
}

/** The purchase's own words. Each may be empty. */
export interface Header {
  poNumber: string;
  deliverTo: string;
  contact: string;
  /** `YYYY-MM-DD`, or empty. */
  orderedOn: string;
  dueOn: string;
  supplierOrder: string;
  reference: string;
}

export interface LineText {
  part: string;
  model: string;
  description: string;
  useAt: string;
  note: string;
  /** The supplier's own number for the line. */
  number: string;
  condition: Condition;
}

/** A line's words and how many are ordered, as they are sent. */
export interface LineInput extends LineText {
  quantity: number;
}

export interface ReceiverLine extends LineText {
  id: string;
  /** `null` when a slip started the line and nobody has said how many were ordered. */
  quantity: number | null;
  received: number;
  /** Below zero is more than ordered. */
  owed: number | null;
  backorder: number | null;
  backorderDiffers: boolean;
}

export interface LinePrice {
  /** A decimal number as text. */
  amount: string;
  currency: string;
  by: string;
  at: number;
}

export interface PricedLine extends ReceiverLine {
  price: LinePrice | null;
}

export interface Slip {
  id: string;
  number: string;
  shippedOn: string;
  receivedOn: string;
  carrier: string;
  units: number;
  /** The account that recorded it: without Edit, only their own may be changed. */
  createdBy: string;
  createdAt: number;
  voidedAt: number | null;
}

export type Media = 'pdf' | 'image';

export interface SeenFile {
  id: string;
  name: string;
  media: Media;
  notChecked: boolean;
  size: number;
  addedAt: number;
  deletedAt: number | null;
}

export type FileKind = 'order' | 'slip' | 'slip_priced';
const FILE_KINDS: readonly FileKind[] = ['order', 'slip', 'slip_priced'];

export interface FullFile extends SeenFile {
  kind: FileKind;
  revision: number;
}

interface PurchaseBase extends Header {
  id: string;
  version: number;
  state: PurchaseState;
  supplier: SupplierRef | null;
  /** The supplier's name as typed, while a slip-started purchase has no supplier. */
  typedSupplier: string | null;
  slips: Slip[];
  createdAt: number;
  updatedAt: number;
}

export interface ReceiverPurchase extends PurchaseBase {
  kind: 'receiver';
  lines: ReceiverLine[];
  files: SeenFile[];
}

export interface FullPurchase extends PurchaseBase {
  kind: 'full';
  lines: PricedLine[];
  files: FullFile[];
  priceVersion: number;
}

export type Purchase = ReceiverPurchase | FullPurchase;

export interface LastSlip {
  at: number;
  receivedOn: string;
}

export interface ReceiverSummary {
  id: string;
  version: number;
  state: PurchaseState;
  supplier: SupplierRef | null;
  typedSupplier: string | null;
  poNumber: string;
  dueOn: string;
  lines: number;
  useAt: string[];
  /** `null` when no line has an ordered quantity. */
  owed: number | null;
  lastSlip: LastSlip | null;
}

export interface Money {
  amount: string;
  currency: string;
}

export interface FullSummary extends ReceiverSummary {
  /** `null` when it is not known. */
  total: Money | null;
}

export type PurchaseList =
  | { kind: 'receiver'; levels: Level[]; rows: ReceiverSummary[] }
  | { kind: 'full'; levels: Level[]; rows: FullSummary[] };

export interface Answered<T> {
  levels: Level[];
  body: T;
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

function levelsOf(r: Rec, what: string): Level[] {
  return arrayOf(r, 'level', what).map((l) => {
    if (typeof l !== 'string' || !(LEVELS as readonly string[]).includes(l)) throw new Error(`malformed ${what} response: bad level`);
    return l as Level;
  });
}

function supplierRef(r: Rec, what: string): SupplierRef | null {
  if (r.supplier === null) return null;
  const s = asRec(r.supplier, `${what} supplier`);
  return { id: str(s, 'id', what), name: str(s, 'name', what) };
}

function receiverLine(v: unknown, what: string): ReceiverLine {
  const l = asRec(v, what);
  return {
    id: str(l, 'id', what),
    part: str(l, 'part', what),
    model: str(l, 'model', what),
    description: str(l, 'description', what),
    useAt: str(l, 'useAt', what),
    note: str(l, 'note', what),
    number: str(l, 'number', what),
    condition: oneOf(l, 'condition', CONDITIONS, what),
    quantity: optInt(l, 'quantity', what),
    received: int(l, 'received', what),
    owed: optInt(l, 'owed', what),
    backorder: optInt(l, 'backorder', what),
    backorderDiffers: bool(l, 'backorderDiffers', what),
  };
}

function pricedLine(v: unknown, what: string): PricedLine {
  const l = asRec(v, what);
  if (l.price === undefined) throw new Error(`malformed ${what} response: no price`);
  const p = l.price === null ? null : asRec(l.price, `${what} price`);
  return {
    ...receiverLine(v, what),
    price: p === null ? null : { amount: str(p, 'amount', what), currency: str(p, 'currency', what), by: str(p, 'by', what), at: int(p, 'at', what) },
  };
}

function slip(v: unknown, what: string): Slip {
  const s = asRec(v, what);
  return {
    id: str(s, 'id', what),
    number: str(s, 'number', what),
    shippedOn: str(s, 'shippedOn', what),
    receivedOn: str(s, 'receivedOn', what),
    carrier: str(s, 'carrier', what),
    units: int(s, 'units', what),
    createdBy: str(s, 'createdBy', what),
    createdAt: int(s, 'createdAt', what),
    voidedAt: optInt(s, 'voidedAt', what),
  };
}

function seenFile(v: unknown, what: string): SeenFile {
  const f = asRec(v, what);
  return {
    id: str(f, 'id', what),
    name: str(f, 'name', what),
    media: oneOf(f, 'media', ['pdf', 'image'] as const, what),
    notChecked: bool(f, 'notChecked', what),
    size: int(f, 'size', what),
    addedAt: int(f, 'addedAt', what),
    deletedAt: optInt(f, 'deletedAt', what),
  };
}

function fullFile(v: unknown, what: string): FullFile {
  const f = asRec(v, what);
  return { ...seenFile(v, what), kind: oneOf(f, 'kind', FILE_KINDS, what), revision: int(f, 'revision', what) };
}

function purchaseOf(levels: readonly Level[], v: unknown): Purchase {
  const what = 'purchase';
  const p = asRec(v, what);
  const shared: PurchaseBase = {
    id: str(p, 'id', what),
    version: int(p, 'version', what),
    state: oneOf(p, 'state', STATES, what),
    supplier: supplierRef(p, what),
    typedSupplier: optStr(p, 'typedSupplier', what),
    poNumber: str(p, 'poNumber', what),
    deliverTo: str(p, 'deliverTo', what),
    contact: str(p, 'contact', what),
    orderedOn: str(p, 'orderedOn', what),
    dueOn: str(p, 'dueOn', what),
    supplierOrder: str(p, 'supplierOrder', what),
    reference: str(p, 'reference', what),
    slips: arrayOf(p, 'slips', what).map((s, i) => slip(s, `${what} slip ${i}`)),
    createdAt: int(p, 'createdAt', what),
    updatedAt: int(p, 'updatedAt', what),
  };
  if (!seesPrices(levels)) {
    return {
      ...shared,
      kind: 'receiver',
      lines: arrayOf(p, 'lines', what).map((l, i) => receiverLine(l, `${what} line ${i}`)),
      files: arrayOf(p, 'files', what).map((f, i) => seenFile(f, `${what} file ${i}`)),
    };
  }
  return {
    ...shared,
    kind: 'full',
    lines: arrayOf(p, 'lines', what).map((l, i) => pricedLine(l, `${what} line ${i}`)),
    files: arrayOf(p, 'files', what).map((f, i) => fullFile(f, `${what} file ${i}`)),
    priceVersion: int(p, 'priceVersion', what),
  };
}

export function parsePurchase(bytes: Uint8Array): Answered<Purchase> {
  const r = jsonObject(bytes, 'purchase');
  const levels = levelsOf(r, 'purchase');
  return { levels, body: purchaseOf(levels, r.purchase) };
}

function summary(v: unknown, what: string): ReceiverSummary {
  const s = asRec(v, what);
  const last = s.lastSlip === null ? null : asRec(s.lastSlip, `${what} last slip`);
  return {
    id: str(s, 'id', what),
    version: int(s, 'version', what),
    state: oneOf(s, 'state', STATES, what),
    supplier: supplierRef(s, what),
    typedSupplier: optStr(s, 'typedSupplier', what),
    poNumber: str(s, 'poNumber', what),
    dueOn: str(s, 'dueOn', what),
    lines: int(s, 'lines', what),
    useAt: arrayOf(s, 'useAt', what).map((x) => {
      if (typeof x !== 'string') throw new Error(`malformed ${what} response: bad useAt`);
      return x;
    }),
    owed: optInt(s, 'owed', what),
    lastSlip: last === null ? null : { at: int(last, 'at', what), receivedOn: str(last, 'receivedOn', what) },
  };
}

export function parseList(bytes: Uint8Array): PurchaseList {
  const r = jsonObject(bytes, 'purchases');
  const levels = levelsOf(r, 'purchases');
  const rows = arrayOf(r, 'purchases', 'purchases');
  if (!seesPrices(levels)) return { kind: 'receiver', levels, rows: rows.map((v, i) => summary(v, `purchase ${i}`)) };
  return {
    kind: 'full',
    levels,
    rows: rows.map((v, i) => {
      const what = `purchase ${i}`;
      const s = asRec(v, what);
      if (s.total === undefined) throw new Error(`malformed ${what} response: no total`);
      const t = s.total === null ? null : asRec(s.total, `${what} total`);
      return { ...summary(v, what), total: t === null ? null : { amount: str(t, 'amount', what), currency: str(t, 'currency', what) } };
    }),
  };
}

function supplier(v: unknown): Supplier {
  const s = asRec(v, 'supplier');
  return { id: str(s, 'id', 'supplier'), name: str(s, 'name', 'supplier'), version: int(s, 'version', 'supplier') };
}

export function parseSuppliers(bytes: Uint8Array): Answered<Supplier[]> {
  const r = jsonObject(bytes, 'suppliers');
  return { levels: levelsOf(r, 'suppliers'), body: arrayOf(r, 'suppliers', 'suppliers').map(supplier) };
}

function parseSupplier(bytes: Uint8Array): Supplier {
  return supplier(jsonObject(bytes, 'supplier').supplier);
}

// ---------------------------------------------------------------------------
// The answers that are not a sentence: a 409 naming what is in the way
// ---------------------------------------------------------------------------

/** A slip already recorded, as a refusal or the question shows it. */
export interface Recorded {
  slip: string;
  purchase: string;
  supplier: string;
  number: string;
  units: number;
  byName: string;
  at: number;
}

export interface RefusedUnit {
  /** The unit or the Unsorted entry refused. */
  id: string;
  why: string;
}

export type Conflict =
  | { kind: 'supplier'; id: string }
  | { kind: 'po'; id: string }
  | { kind: 'slip'; recorded: Recorded }
  | { kind: 'question'; slips: Recorded[] }
  | { kind: 'refused'; units: RefusedUnit[] };

export class PurchaseConflict extends Error {
  readonly conflict: Conflict;
  constructor(conflict: Conflict, message: string) {
    super(message);
    this.name = 'PurchaseConflict';
    this.conflict = conflict;
  }
}

function recorded(v: unknown): Recorded {
  const r = asRec(v, 'recorded slip');
  return {
    slip: str(r, 'slip', 'recorded slip'),
    purchase: str(r, 'purchase', 'recorded slip'),
    supplier: str(r, 'supplier', 'recorded slip'),
    number: str(r, 'number', 'recorded slip'),
    units: int(r, 'units', 'recorded slip'),
    byName: str(r, 'byName', 'recorded slip'),
    at: int(r, 'at', 'recorded slip'),
  };
}

/** The server's JSON 409 as typed data; anything else as it came. */
export function asConflict(error: unknown): unknown {
  if (!(error instanceof ApiRefusal) || error.status !== 409 || !error.message.startsWith('{')) return error;
  try {
    const b = asRec(JSON.parse(error.message), 'conflict');
    if (b.clash === 'supplier') return new PurchaseConflict({ kind: 'supplier', id: str(b, 'id', 'clash') }, 'There is already a supplier of that name.');
    if (b.clash === 'po') return new PurchaseConflict({ kind: 'po', id: str(b, 'id', 'clash') }, 'There is already a purchase from this supplier with that PO number.');
    if (b.clash === 'slip') return new PurchaseConflict({ kind: 'slip', recorded: recorded(b.recorded) }, 'A slip of this number from this supplier is already recorded.');
    if (Array.isArray(b.question)) return new PurchaseConflict({ kind: 'question', slips: b.question.map(recorded) }, 'Is it one of these slips?');
    if (Array.isArray(b.refused)) {
      const units = b.refused.map((v) => {
        const u = asRec(v, 'refused unit');
        return { id: typeof u.unit === 'string' ? u.unit : str(u, 'entry', 'refused unit'), why: str(u, 'why', 'refused unit') };
      });
      return new PurchaseConflict({ kind: 'refused', units }, units.map((u) => u.why).join(' '));
    }
  } catch {
    return error;
  }
  return error;
}

/** The server's answer to a save whose version has moved. */
export const hasMoved = (error: unknown): boolean =>
  error instanceof ApiRefusal && error.status === 409 && error.message.startsWith('changed since you opened it');

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

const org = (organisation: string) => `/organisations/${encodeURIComponent(organisation)}`;
const one = (organisation: string, purchase: string) => `${org(organisation)}/purchases/${encodeURIComponent(purchase)}`;

async function call(method: string, path: string, value?: unknown): Promise<Uint8Array> {
  try {
    return await (value === undefined ? signedFetch(method, path) : signedFetch(method, path, value instanceof Uint8Array ? value : body(value)));
  } catch (error) {
    throw asConflict(error);
  }
}

/** What the caller holds here, or `null`: someone without access is told nothing. */
export async function fetchPurchaseLevels(organisation: string): Promise<Level[] | null> {
  try {
    return (await fetchSuppliers(organisation)).levels;
  } catch (error) {
    if (error instanceof ApiRefusal && error.status === 403) return null;
    throw error;
  }
}

export async function fetchSuppliers(organisation: string): Promise<Answered<Supplier[]>> {
  return parseSuppliers(await call('GET', `${org(organisation)}/purchase-suppliers`));
}

export async function createSupplier(organisation: string, name: string): Promise<Supplier> {
  return parseSupplier(await call('POST', `${org(organisation)}/purchase-suppliers`, { name }));
}

export async function renameSupplier(organisation: string, id: string, ifVersion: number, name: string): Promise<Supplier> {
  return parseSupplier(await call('POST', `${org(organisation)}/purchase-suppliers/${encodeURIComponent(id)}`, { name, ifVersion }));
}

export async function fetchList(organisation: string): Promise<PurchaseList> {
  return parseList(await call('GET', `${org(organisation)}/purchases`));
}

export async function fetchPurchase(organisation: string, purchase: string): Promise<Answered<Purchase>> {
  return parsePurchase(await call('GET', one(organisation, purchase)));
}

export async function createPurchase(organisation: string, supplierId: string, header: Header): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${org(organisation)}/purchases`, { supplier: supplierId, ...header }));
}

/** `reason`: record it anyway, when joining a supplier finds a slip number already there. */
export async function changePurchase(organisation: string, purchase: string, ifVersion: number, supplierId: string, header: Header, reason?: string): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', one(organisation, purchase), { ifVersion, supplier: supplierId, ...header, reason }));
}

export async function turnPurchase(organisation: string, purchase: string, ifVersion: number, turn: 'close' | 'reopen' | 'void'): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/${turn}`, { ifVersion }));
}

export async function addLine(organisation: string, purchase: string, ifVersion: number, line: LineInput): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/lines`, { ifVersion, ...line }));
}

export async function changeLine(organisation: string, purchase: string, lineId: string, ifVersion: number, line: LineInput): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/lines/${encodeURIComponent(lineId)}`, { ifVersion, ...line }));
}

export async function setPrice(organisation: string, purchase: string, lineId: string, ifPriceVersion: number, amount: string, currency: string): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/lines/${encodeURIComponent(lineId)}/price`, { ifPriceVersion, amount, currency }));
}

export const MAX_FILE_BYTES = 25 * 1024 * 1024;

/** The name goes in the body, so that it is in no URL. */
export async function addFile(organisation: string, purchase: string, kind: FileKind, name: string, bytes: Uint8Array): Promise<Answered<Purchase>> {
  const named = utf8(name);
  const reply = await call('POST', `${one(organisation, purchase)}/files?kind=${kind}`, concatBytes(u32LE(named.length), named, bytes));
  const r = jsonObject(reply, 'added file');
  const levels = levelsOf(r, 'added file');
  return { levels, body: purchaseOf(levels, asRec(r.added, 'added file').purchase) };
}

export async function downloadFile(organisation: string, purchase: string, file: string): Promise<Uint8Array> {
  return call('GET', `${one(organisation, purchase)}/files/${encodeURIComponent(file)}`);
}

export async function changeFileKind(organisation: string, purchase: string, file: string, ifRevision: number, kind: FileKind): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/files/${encodeURIComponent(file)}/kind`, { ifRevision, kind }));
}

export async function deleteFile(organisation: string, purchase: string, file: string, ifRevision: number): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/files/${encodeURIComponent(file)}/delete`, { ifRevision }));
}

// ---------------------------------------------------------------------------
// Slips. Nothing sent or answered here has a price, so both levels use one shape.
// ---------------------------------------------------------------------------

/** A line as a slip prints it: an item not on the order, or a line of a purchase a slip starts. */
export interface SlipLine {
  part: string;
  model: string;
  description: string;
  note: string;
  number: string;
  condition: Condition;
  /** The slip's own back-order count, when it prints one. */
  backorder?: number;
}

export interface SlipDelivery {
  number: string;
  shippedOn: string;
  receivedOn: string;
  carrier: string;
}

export interface ReceiveBody extends SlipDelivery {
  /** Made once for a slip, and sent again with every try (decision 8.1). */
  receiveId: string;
  ifVersion: number;
  units: ({ line: string; serial: string } | { newLine: number; serial: string })[];
  newLines: SlipLine[];
  backorders: { line: string; count: number }[];
  /** The slips the person was shown when asked "Is it one of these?". */
  shown: string[];
  /** Edit only: record it although the number is already there. */
  reason?: string;
}

export interface StartBody extends SlipDelivery {
  receiveId: string;
  supplierName: string;
  lines: SlipLine[];
  units: { line: number; serial: string }[];
  shown: string[];
  reason?: string;
}

export interface Received {
  purchase: Purchase;
  slip: string;
}

export function parseReceived(bytes: Uint8Array): Answered<Received> {
  const r = jsonObject(bytes, 'received slip');
  const levels = levelsOf(r, 'received slip');
  const got = asRec(r.received, 'received slip');
  return { levels, body: { purchase: purchaseOf(levels, got.purchase), slip: str(got, 'slip', 'received slip') } };
}

export async function recordSlip(organisation: string, purchase: string, sent: ReceiveBody): Promise<Answered<Received>> {
  return parseReceived(await call('POST', `${one(organisation, purchase)}/slips`, sent));
}

export async function startFromSlip(organisation: string, sent: StartBody): Promise<Answered<Received>> {
  return parseReceived(await call('POST', `${org(organisation)}/purchase-slips`, sent));
}

export type UnitState = 'waiting' | 'unsorted' | 'placed' | 'gone';
const UNIT_STATES: readonly UnitState[] = ['waiting', 'unsorted', 'placed', 'gone'];

export interface SlipUnit {
  id: string;
  line: string;
  serial: string;
  /** `waiting` has no home and no offer. */
  state: UnitState;
  /** Someone is putting it into a design now. */
  claimed: boolean;
  /** The design it is in or offered to; `null` to anyone who cannot open that design. */
  design: string | null;
  /** Its node in that design, once placed. */
  node: string | null;
  /** The design was opened to see that the node is still in it. */
  checked: boolean;
  /** The signed-in person placed it. */
  placedMine: boolean;
}

export function parseSlipUnit(v: unknown): SlipUnit {
  const u = asRec(v, 'slip unit');
  return {
    id: str(u, 'id', 'slip unit'),
    line: str(u, 'line', 'slip unit'),
    serial: str(u, 'serial', 'slip unit'),
    ...unitWhere(u),
  };
}

/** Where a unit is, as the slip and the unit's own route both say it. */
export function unitWhere(u: Rec): Omit<SlipUnit, 'id' | 'line' | 'serial'> {
  return {
    state: oneOf(u, 'state', UNIT_STATES, 'slip unit'),
    claimed: optInt(u, 'claimUntil', 'slip unit') !== null,
    design: typeof u.design === 'string' ? u.design : null,
    node: typeof u.node === 'string' ? u.node : null,
    checked: u.checked === true,
    placedMine: u.placedMine === true,
  };
}

export interface Backorder {
  line: string;
  count: number;
}

export interface SlipContents {
  units: SlipUnit[];
  /** The slip's own back-order counts, as printed. */
  backorders: Backorder[];
}

export function parseSlipContents(bytes: Uint8Array): SlipContents {
  const slipRec = asRec(jsonObject(bytes, 'slip').slip, 'slip');
  return {
    units: arrayOf(slipRec, 'units', 'slip').map(parseSlipUnit),
    backorders: arrayOf(slipRec, 'backorders', 'slip').map((v) => {
      const b = asRec(v, 'back order');
      return { line: str(b, 'line', 'back order'), count: int(b, 'count', 'back order') };
    }),
  };
}

/** The items on one slip, and where each is. */
export async function fetchSlipUnits(organisation: string, purchase: string, slipId: string): Promise<SlipContents> {
  return parseSlipContents(await call('GET', `${one(organisation, purchase)}/slips/${encodeURIComponent(slipId)}`));
}

/** The slip as it should be: a unit with no `id` is new, and one left out is corrected away.
 * `ifVersion` is the purchase's, and `backorders` replaces every count the slip had. */
export async function correctUnits(
  organisation: string,
  purchase: string,
  slipId: string,
  ifVersion: number,
  units: { id?: string; line: string; serial: string }[],
  backorders: Backorder[],
): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/slips/${encodeURIComponent(slipId)}/units`, { ifVersion, units, backorders }));
}

/** `ifVersion` is the purchase's. All four words are sent: one left out is not one emptied. */
export async function correctSlip(organisation: string, purchase: string, slipId: string, ifVersion: number, words: SlipDelivery, reason?: string): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/slips/${encodeURIComponent(slipId)}/number`, { ifVersion, ...words, reason }));
}

export async function voidSlip(organisation: string, purchase: string, slipId: string, ifVersion: number): Promise<Answered<Purchase>> {
  return parsePurchase(await call('POST', `${one(organisation, purchase)}/slips/${encodeURIComponent(slipId)}/void`, { ifVersion }));
}
