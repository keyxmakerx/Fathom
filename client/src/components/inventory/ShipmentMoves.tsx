// ADR-0096: an order's trip. On order → Shipped (carrier, tracking, expected; all optional and typed) and
// Shipped or on order → Arrived (which store and bin; a spare). A device can arrive as a device to place instead:
// pinned on the canvas at the next open spot, with its model and serial. Each is one undo step.

import { useContext, useState } from 'react';
import type { Document } from '../../document/model';
import { arriveAsDevice, listStores, receiveStock, shipStock, type StockItemView } from '../../document/stock';
import { viewOf } from '../../document/view';
import { openCanvasSpots } from '../racks/canvasSpots';
import { ReceiveOrder, receivingOrder } from '../receive/receiveOrder';

type Move = '' | 'ship' | 'arrive';

/** The carrier and tracking number of an item in transit, as typed: plain text, never a link (ADR-0096 decision 2). */
export function shipmentWords(item: Pick<StockItemView, 'state' | 'carrier' | 'tracking'>): string {
  if (item.state !== 'in_transit') return '';
  return [item.carrier, item.tracking].filter((x): x is string => x !== null).join(' ');
}

export function ShipmentMoves({
  doc,
  item,
  run,
  actor,
}: {
  doc: Document;
  item: StockItemView;
  /** Applies the edit and shows a refusal; true when it went in. */
  run: (f: () => Document) => boolean;
  actor: { actor: string } | undefined;
}) {
  const [move, setMove] = useState<Move>('');
  // VER-6: Receive on a phone, with this order filled in, so each serial is scanned as it comes off.
  const receive = useContext(ReceiveOrder);
  const [ship, setShip] = useState({ carrier: '', tracking: '', due: item.due ?? '' });
  const [arrive, setArrive] = useState({ store: item.storeId ?? '', bin: item.bin ?? '' });
  if (item.state !== 'on_order' && item.state !== 'in_transit') return null;
  const stores = listStores(doc);
  const toggle = (m: Move) => setMove(move === m ? '' : m);
  const placeLater = () =>
    run(() => {
      const spot = openCanvasSpots(viewOf(doc, []), 1)[0] ?? { x: 0, y: 0 };
      return arriveAsDevice(doc, item.id, spot, actor).doc;
    });
  return (
    <>
      <div className="stock__verbs" role="group" aria-label="Its shipment">
        {item.state === 'on_order' ? (
          <button type="button" aria-expanded={move === 'ship'} onClick={() => toggle('ship')}>
            Shipped
          </button>
        ) : null}
        <button type="button" aria-expanded={move === 'arrive'} onClick={() => toggle('arrive')}>
          It arrived
        </button>
        {receive ? (
          <button type="button" onClick={() => receive(receivingOrder(item))} title="Opens Receive with this order: each serial scanned waits in Unsorted, to sort into this order">
            Scan serials as they come off
          </button>
        ) : null}
        {item.part === 'device' ? (
          <button type="button" onClick={placeLater} title="It becomes a device on the canvas, with its model and serial, to place in a rack later">
            Arrived: place it later
          </button>
        ) : null}
      </div>
      {move === 'ship' ? (
        <form
          className="stock__grid stock__sub-form"
          aria-label="Shipped"
          onSubmit={(e) => {
            e.preventDefault();
            if (run(() => shipStock(doc, item.id, ship, actor))) setMove('');
          }}
        >
          <label className="stock__field">
            Carrier
            <input className="stock__input" value={ship.carrier} onChange={(e) => setShip({ ...ship, carrier: e.target.value })} placeholder="DHL" />
          </label>
          <label className="stock__field">
            Tracking number
            <input className="stock__input stock__input--mono" value={ship.tracking} onChange={(e) => setShip({ ...ship, tracking: e.target.value })} />
          </label>
          <label className="stock__field">
            Expected
            <input className="stock__input" type="date" value={ship.due} onChange={(e) => setShip({ ...ship, due: e.target.value })} />
          </label>
          <p className="stock__note stock__field--wide">Typed only. Fathom does not look the number up or send it to an AI.</p>
          <div className="stock__actions">
            <button type="submit" className="stock__primary">
              Mark shipped
            </button>
          </div>
        </form>
      ) : null}
      {move === 'arrive' ? (
        <form
          className="stock__grid stock__sub-form"
          aria-label="It arrived"
          onSubmit={(e) => {
            e.preventDefault();
            if (run(() => receiveStock(doc, item.id, { storeId: arrive.store === '' ? null : arrive.store, bin: arrive.bin }, actor))) setMove('');
          }}
        >
          <label className="stock__field">
            Into store
            <select className="stock__input" value={arrive.store} onChange={(e) => setArrive({ ...arrive, store: e.target.value })}>
              <option value="">No store</option>
              {stores.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          </label>
          <label className="stock__field">
            Bin
            <input className="stock__input" value={arrive.bin} onChange={(e) => setArrive({ ...arrive, bin: e.target.value })} placeholder="bin 3" />
          </label>
          <div className="stock__actions">
            <button type="submit" className="stock__primary">
              Put it in stock
            </button>
          </div>
        </form>
      ) : null}
    </>
  );
}
