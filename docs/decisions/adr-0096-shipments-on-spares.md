# ADR-0096: Shipments on spares: on order, in transit, arrived

**Status:** accepted 2026-12-18. Proposed 2026-12-11; built by INV-3 and its look approved on the Sign-offs page (director's note, 2026-12-18). The owner answered the plan's questions on the Sign-offs page (card r164,
30 Nov: Q1 A, Q2 A, Q3 A, every recommended pick). The owner confirms this record on the Sign-offs page
(card INV-3). Built by INV-3 (#376) in `docs/plans/INVENTORY.md`. The number may change when this work
is combined with others.

## What exists today

- **Spares and stores** (ADR-0076): a StockItem is `spare`, `reserved`, `on_order`, `in_repair`, `lent`
  or `retired`. An order has a `due` date. Supplier and order number are custom fields (ADR-0062), and
  `ticket` holds an order in an outside tool (schema 0.34).
- Nothing records a part that has been **shipped** and is on its way, or the moment it **arrives**.
  "On order → spare" is the only way in, and a device that arrives has to be typed in again on the canvas.

## Decisions

1. **In transit is a state** (Q2 A: the shipment lives on the spare, in the design). `StockItem.state`
   gains `in_transit`. Two optional Text fields, `StockItem.carrier` and `StockItem.tracking`, say who is
   bringing it and the carrier's number. `due` keeps meaning the expected date. No Shipment node: one
   box of parts is several items, each in transit, and a Shipment kind can come later if people ask
   for it.
2. **Typed only** (Q1 A). Fathom never looks a tracking number up, calls a carrier or makes a link to a
   carrier's site. The number is shown as plain text. Carrier and tracking go through the same text
   rules as every other short field on a spare, including the client's unsafe-character list
   (`import/text.ts`).
3. **The AI never reads the tracking number.** It is treated like an RMA number under ADR-0076
   decision 10: the design reading lists a spare's state and due date, and never `tracking` (nor
   `carrier`, which it does not need). This is an allow-list (`ai_reading.rs`), and a test proves the
   number never leaves. *Why:* what a carrier shows to anyone holding a tracking number (delivery city,
   signer's name, a photo of the door) varies by carrier and country. I could not establish it from the
   carriers' own pages (searched 2026-12-11: FedEx's proof-of-delivery FAQ refused the request, and the
   rest were third-party pages). Not sending it is the cautious default, and it costs nothing.
4. **Three moves, one undo step each**: *On order → Shipped* (carrier and tracking, both optional,
   and the expected date), *Shipped → Arrived* (which store and bin; it becomes a spare). Leaving
   `in_transit` clears carrier and tracking. The design's history still has them.
5. **A device arrives as a device to place** (Q3 A). An item of part `device` that arrives can become an
   unplaced device instead of a spare: a sketch device pinned on the canvas at the next open spot (as
   "place it later" does), carrying the item's model and serial, and the stock item ends. One undo step.
6. **On hand** lists In transit as a state. "Below the level kept" says "n on order, m in transit" beside
   the shortfall. The `stock.below-minimum` check does not change: it counts spares only.
7. **Paste and file import** (Add to stock) read optional `carrier` and `tracking` columns.

## Not built

- Carrier lookups, links to carrier sites, delivery notifications.
- A Shipment that groups items, or a packing list.
- Partial arrival of a counted item. Split it first, as lending does.

## Consequences

- Schema 0.43 (additive): one variant, two optional fields, keys 770 and 771.
- A device order no longer has to be typed twice.
- An AI can say "three optics are in transit, due Friday" without ever seeing the numbers.
