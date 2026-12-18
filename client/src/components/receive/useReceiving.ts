// Whether Receive is open, and into what (ADR-0094 decision 10; VER-5 and VER-6). Inventory's Where bar gives
// the place for "Receive into …"; Shipments' "Scan serials as they come off" gives an order, received into the
// order's store. Kept here so Inventory only renders the sheet.

import { useCallback, useState } from 'react';

import type { Document } from '../../document/model';
import { storeById } from '../../document/stock';
import type { ReceivingOrder } from './receiveOrder';

export interface Receiving {
  open: boolean;
  /** Where the boxes are going, if known: the order's store, else the Where bar's rack or site. */
  place: { id: string; label: string } | null;
  order: ReceivingOrder | null;
  start(): void;
  startOrder(order: ReceivingOrder): void;
  close(): void;
}

export function useReceiving(doc: Document | null, here: { id: string; label: string } | null): Receiving {
  const [open, setOpen] = useState(false);
  const [order, setOrder] = useState<ReceivingOrder | null>(null);
  const store = order?.storeId && doc ? storeById(doc, order.storeId) : null;
  const place = order ? (store ? { id: store.id, label: store.name } : null) : here;
  const start = useCallback(() => {
    setOrder(null);
    setOpen(true);
  }, []);
  const startOrder = useCallback((o: ReceivingOrder) => {
    setOrder(o);
    setOpen(true);
  }, []);
  const close = useCallback(() => {
    setOpen(false);
    setOrder(null);
  }, []);
  return { open, place, order, start, startOrder, close };
}
