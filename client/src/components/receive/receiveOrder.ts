// VER-6 (ADR-0094 decision 10, ADR-0096): an order's "Scan serials as they come off" opens Receive with the
// order filled in. Inventory provides the opener; Shipments' moves read it, so the stock panels between the
// two pass nothing along. Null where Receive is not offered (no saved design, or Verify off).

import { createContext } from 'react';

import type { Document } from '../../document/model';
import { itemTitle, stockItem, type StockItemView } from '../../document/stock';

/** What Receive needs of an order: its item, what to call it, how many are still to come, and its store. */
export interface ReceivingOrder {
  id: string;
  label: string;
  count: number;
  storeId: string | null;
}

export const ReceiveOrder = createContext<((order: ReceivingOrder) => void) | null>(null);

/** The order as Receive shows it: "EX2300-24P ×3". */
export function receivingOrder(item: StockItemView): ReceivingOrder {
  return { id: item.id, label: item.count > 1 ? `${itemTitle(item)} ×${item.count}` : itemTitle(item), count: item.count, storeId: item.storeId };
}

/** What an entry's order is called now ("EX2300-24P"), or null when it has all arrived or was removed. */
export function orderLabel(doc: Document, orderId: string | null): string | null {
  const item = orderId ? stockItem(doc, orderId) : null;
  return item ? itemTitle(item) : null;
}

/** The store an entry's order was going to, so a sort of its boxes starts there. */
export function orderStoreId(doc: Document, orderIds: readonly (string | null)[]): string | null {
  for (const id of orderIds) {
    const store = id ? stockItem(doc, id)?.storeId : null;
    if (store) return store;
  }
  return null;
}
