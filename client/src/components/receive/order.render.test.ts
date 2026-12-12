// VER-6: Shipments' "Scan serials as they come off" opens Receive with the order filled in.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { EntryView } from '../../api/unsorted';
import { addStock, shipStock, stockItem } from '../../document/stock';
import { ShipmentMoves } from '../inventory/ShipmentMoves';
import { closet } from '../verify/fixture';
import { ReceiveOrder, orderLabel, orderStoreId, receivingOrder } from './receiveOrder';
import { ReceiveSheet } from './ReceiveSheet';
import { SortPanel } from './SortPanel';
import type { UnsortedStore } from './useUnsorted';

const c = closet();
const by = { actor: 'acct-draw' };
const made = addStock(c.doc, { part: 'device', state: 'on_order', model: 'EX4300-48P', count: 3, storeId: c.store }, by);
const orderId = made.ids[0]!;
const doc = shipStock(made.doc, orderId, { carrier: 'DHL' }, by);
const item = stockItem(doc, orderId)!;

const refused = async () => ({ refused: 'no' });
const store: UnsortedStore = { list: [], loaded: true, refresh: async () => {}, add: refused, setNote: refused, addPhoto: refused, photo: refused, sort: refused, discard: refused };

describe('Receive with an order (VER-6)', () => {
  it('an arriving order offers "Scan serials as they come off" only where Receive is offered', () => {
    const moves = (value: ((o: ReturnType<typeof receivingOrder>) => void) | null) =>
      renderToStaticMarkup(createElement(ReceiveOrder.Provider, { value }, createElement(ShipmentMoves, { doc, item, run: () => true, actor: by })));
    expect(moves(() => {})).toContain('Scan serials as they come off');
    expect(moves(null)).not.toContain('Scan serials as they come off');
  });

  it('the order is named with how many are still to come, and its store', () => {
    expect(receivingOrder(item)).toEqual({ id: orderId, label: 'EX4300-48P ×3', count: 3, storeId: c.store });
    expect(orderLabel(doc, orderId)).toBe('EX4300-48P');
    expect(orderLabel(doc, null)).toBeNull();
    expect(orderStoreId(doc, [null, orderId])).toBe(c.store);
  });

  it('the sheet says which order and counts the boxes against it', () => {
    const html = renderToStaticMarkup(createElement(ReceiveSheet, { store, place: { id: c.store, label: 'Comms cupboard' }, order: receivingOrder(item), onClose: () => {} }));
    expect(html).toContain('Receiving EX4300-48P ×3');
    expect(html).toContain('0 of 3 scanned');
    expect(html).toContain('as it comes off');
  });

  it('sorting boxes from the order names it on each row and starts in its store, without asking for a model', () => {
    const entry = (id: string, read: string): EntryView => ({
      id, addedBy: 'a', addedByName: 'Ann', createdAt: 1, place: null, countId: null, scannedByName: null, state: 'waiting',
      became: null, decidedBy: null, decidedAt: null, version: 1, photos: 0, read, note: '', order: orderId,
    });
    const html = renderToStaticMarkup(createElement(SortPanel, { doc, entries: [entry('a', 'ORD-1'), entry('b', 'ORD-2')], busy: false, onSort: () => {}, onCancel: () => {} }));
    expect(html).toContain('arrives off the order of EX4300-48P');
    expect(html).not.toContain('Spare&#x27;s model');
    expect(html).toMatch(new RegExp(`<option value="${c.store}" selected=""`));
  });
});
