// Where received units go (ADR-0111 decision 7). Wire shapes are
// `design_api/purchase_routes.rs`. Nothing answered to the Unsorted routes holds a supplier, a
// PO, a slip or a price.

import { ApiRefusal } from './errors';
import { body } from './fieldDefinitions';
import { arrayOf, asRec, int, jsonObject, str } from './json';
import { asConflict, unitWhere, type SlipUnit } from './purchases';
import { signedFetch } from './signedFetch';

/** Units claimed or offered in one call (`purchase_units::MAX_PER_CALL`). */
export const MAX_PER_CALL = 100;

/** What the node will be: a spare or part, or the box of a device placed. */
export type NodeChoice = 'stock-item' | 'chassis';

/** A unit, or the Unsorted entry it is offered to. */
export interface ClaimFrom {
  from: 'unit' | 'entry';
  id: string;
}

export interface Claim extends ClaimFrom {
  /** The id the placing change must use. */
  node: string;
  /** When the claim ends, in seconds. */
  until: number;
}

const org = (organisation: string) => `/organisations/${encodeURIComponent(organisation)}`;
const design = (organisation: string, designId: string) => `${org(organisation)}/designs/${encodeURIComponent(designId)}`;
const unitPath = (organisation: string, purchase: string, unit: string) => `${org(organisation)}/purchases/${encodeURIComponent(purchase)}/units/${encodeURIComponent(unit)}`;

async function call(method: string, path: string, value?: unknown): Promise<Uint8Array> {
  try {
    return await (value === undefined ? signedFetch(method, path) : signedFetch(method, path, body(value)));
  } catch (error) {
    throw asConflict(error);
  }
}

const claimKey = (r: Record<string, unknown>): ClaimFrom => (typeof r.unit === 'string' ? { from: 'unit', id: r.unit } : { from: 'entry', id: str(r, 'entry', 'claim') });

export function parseClaims(bytes: Uint8Array): Claim[] {
  return arrayOf(jsonObject(bytes, 'claims'), 'claims', 'claims').map((v) => {
    const c = asRec(v, 'claim');
    return { ...claimKey(c), node: str(c, 'node', 'claim'), until: int(c, 'until', 'claim') };
  });
}

/** Claims every one of `items`, or none. */
export async function claimUnits(organisation: string, designId: string, items: readonly (ClaimFrom & { kind: NodeChoice })[]): Promise<Claim[]> {
  const sent = items.map((i) => (i.from === 'unit' ? { unit: i.id, kind: i.kind } : { entry: i.id, kind: i.kind }));
  return parseClaims(await call('POST', `${design(organisation, designId)}/purchase-claims`, { items: sent }));
}

export async function releaseClaims(organisation: string, designId: string, nodes: readonly string[]): Promise<void> {
  if (nodes.length === 0) return;
  await call('POST', `${design(organisation, designId)}/purchase-claims/release`, { nodes });
}

/** A waiting Unsorted entry made from a received unit. */
export interface Offer {
  entry: string;
  part: string;
  model: string;
  serial: string;
  addedBy: string;
  addedByName: string;
  createdAt: number;
  /** The purchase no longer names it: it can only be discarded. */
  stale: boolean;
  claimed: boolean;
  claimMine: boolean;
}

export function parseOffers(bytes: Uint8Array): Offer[] {
  return arrayOf(jsonObject(bytes, 'offers'), 'offers', 'offers').map((v) => {
    const o = asRec(v, 'offer');
    return {
      entry: str(o, 'entry', 'offer'),
      part: str(o, 'part', 'offer'),
      model: str(o, 'model', 'offer'),
      serial: str(o, 'serial', 'offer'),
      addedBy: str(o, 'addedBy', 'offer'),
      addedByName: str(o, 'addedByName', 'offer') || 'Someone',
      createdAt: int(o, 'createdAt', 'offer'),
      stale: o.stale === true,
      claimed: typeof o.claimUntil === 'number',
      claimMine: o.claimMine === true,
    };
  });
}

export async function fetchOffers(organisation: string, designId: string): Promise<Offer[]> {
  return parseOffers(await call('GET', `${design(organisation, designId)}/purchase-offers`));
}

/** Sends units to a design's Unsorted, all or none. */
export async function offerUnits(organisation: string, designId: string, units: readonly string[]): Promise<void> {
  await call('POST', `${design(organisation, designId)}/purchase-offers`, { units });
}

export async function discardOffer(organisation: string, designId: string, entry: string): Promise<void> {
  await call('POST', `${design(organisation, designId)}/purchase-offers/${encodeURIComponent(entry)}/discard`, {});
}

export type UnitAnswer = Omit<SlipUnit, 'line' | 'serial'>;

export function parseUnit(bytes: Uint8Array): UnitAnswer {
  const u = asRec(jsonObject(bytes, 'unit').unit, 'unit');
  return { id: str(u, 'id', 'unit'), ...unitWhere(u) };
}

export async function fetchUnit(organisation: string, purchase: string, unit: string): Promise<UnitAnswer> {
  return parseUnit(await call('GET', unitPath(organisation, purchase, unit)));
}

export async function takeBackUnit(organisation: string, purchase: string, unit: string): Promise<UnitAnswer> {
  return parseUnit(await call('POST', `${unitPath(organisation, purchase, unit)}/take-back`, {}));
}

export async function putUnitBack(organisation: string, purchase: string, unit: string, reason: string): Promise<UnitAnswer> {
  return parseUnit(await call('POST', `${unitPath(organisation, purchase, unit)}/put-back`, { reason }));
}

export interface CameFrom {
  purchase: string;
  slip: string;
  unit: string;
  supplier: string;
  poNumber: string;
  slipNumber: string;
  receivedByName: string;
  receivedAt: number;
}

export function parseCameFrom(bytes: Uint8Array): CameFrom | null {
  const r = jsonObject(bytes, 'came from');
  if (r.cameFrom === null) return null;
  const c = asRec(r.cameFrom, 'came from');
  const w = (k: string) => str(c, k, 'came from');
  return {
    purchase: w('purchase'),
    slip: w('slip'),
    unit: w('unit'),
    supplier: w('supplier'),
    poNumber: w('poNumber'),
    slipNumber: w('slipNumber'),
    receivedByName: w('receivedByName'),
    receivedAt: int(c, 'receivedAt', 'came from'),
  };
}

/** `null` for a node no purchase placed. Only for people with Purchases access. */
export async function fetchCameFrom(organisation: string, designId: string, node: string): Promise<CameFrom | null> {
  return parseCameFrom(await call('GET', `${design(organisation, designId)}/came-from/${encodeURIComponent(node)}`));
}

/** The server's sentence for a refusal, or what happened instead. */
export const refusalSentence = (error: unknown): string => (error instanceof ApiRefusal ? error.message.trim() : error instanceof Error && error.message ? error.message : 'That was refused.');
