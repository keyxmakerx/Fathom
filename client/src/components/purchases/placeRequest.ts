// "Put items into a design" (ADR-0111 decision 7): what was chosen on a slip, carried to the design
// that is then opened. Held in memory only, for the one opening; it holds no supplier, PO, slip
// number or price, so nothing of the purchase goes into the design with it.

import type { PlaceRow } from '../receive/placing';

export interface PlaceRequest {
  designId: string;
  /** The purchase to go back to. */
  purchase: string;
  units: readonly PlaceRow[];
}

let waiting: PlaceRequest | null = null;

export function askToPlace(request: PlaceRequest): void {
  waiting = request;
}

/** The request for this design, if one is waiting. Reading it leaves it there: `placeTaken` ends it. */
export const placeRequestFor = (designId: string): PlaceRequest | null => (waiting?.designId === designId ? waiting : null);

export function placeTaken(): void {
  waiting = null;
}

/** A purchase to show when Home's Purchases tab next opens: from a design's page. */
let opening: string | null = null;

export function askToOpenPurchase(purchase: string): void {
  opening = purchase;
}

export const purchaseToOpen = (): string | null => opening;

export function purchaseOpened(): void {
  opening = null;
}

/** A new purchase to start when Home's Purchases tab next opens, from a design's stock: models and how
 * many, and nothing that names the design (ADR-0111 decision 7.6). */
export interface OrderRequest {
  organisation: string;
  lines: readonly { model: string; quantity: number }[];
}

let starting: OrderRequest | null = null;

export function askToStartOrder(request: OrderRequest): void {
  starting = request;
}

export const orderToStart = (organisation: string): OrderRequest | null => (starting?.organisation === organisation ? starting : null);

export function orderStarted(): void {
  starting = null;
}
