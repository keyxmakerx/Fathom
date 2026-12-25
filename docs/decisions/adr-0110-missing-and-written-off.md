# ADR-0110: Missing, written off, and condition on spares

**Status:** accepted 2026-12-25. The approved card is `inventory-stack-2026-12-22`; this is step 1 of
the inventory build plan.

## What exists today

- **Spares and stores** (ADR-0076, shipments in ADR-0096): a StockItem is `spare`, `reserved`,
  `on_order`, `in_transit`, `in_repair`, `lent` or `retired`.
- Nothing says why a thing was retired, or whether its data was wiped first.
- A count (ADR-0094) that does not see something writes a note saying so. Nothing else in the design
  knows it is gone, so a missing spare still counts towards the level kept.

## Decisions

1. **Schema 0.55, additive.** `StockItem.state` gains `missing`. New optional fields:
   `StockItem.off_reason` (broken, lost, stolen, sold, recycled, sent_back), `StockItem.wiped` (yes,
   no, nothing on it), `condition` (new, refurbished, used) on StockItem and Chassis, and
   `missing_since` (a date) on StockItem, Chassis, Card, PowerSupply and PassiveNode. No default is
   invented. Who and when come from the change history.
2. **`retired` is read as Written off.** The stored value stays. An item retired with no reason reads
   "Written off, no reason recorded".
3. **Write off asks why.** Nothing is pre-selected. The note is the item's own note, and "data wiped"
   is optional. Writing off needs what editing needs and nothing more.
4. **A whole device can go to stock** in one undo step: written off, or kept as a spare. It leaves the
   rack and its cables come off the drawing. Its pictures, papers and custom field values go to the
   item. Each fitted part that has a model or serial is listed and goes with it, or is kept as a spare.
   For a pair or a stack the dialog asks which: just this unit (chosen first) or every unit. While a unit
   stays, the device keeps its papers and field values.
5. **Leaving a state clears the fields that belong only to it.** A written-off or missing item can go
   back to spare.
6. **Missing is a mark, not a removal.** A spare's state becomes `missing`. A fitted chassis, card,
   supply or passive thing keeps its place on the drawing and is marked "Not found since" a day.
   "Found it" clears the mark. A missing item is never counted as a spare.
7. **A count sets the mark.** Accepting "Not seen" marks the thing where it can be marked, and writes
   the note where it cannot (a rack, a fitted optic, something lent, in repair or on order). Accepting
   something found again clears the mark. The whole count is still one undo step.
8. **A swap never writes a part off by itself.** Marking the step done asks where the old part goes:
   keep as a spare, send for repair, or write off with a reason. A caller that says nothing gets a
   spare with the note "Came out in a swap, not checked".
9. **A serial that was written off is still found by search**, and the result says so.
10. **The AI reading** gets `off_reason`, `wiped` and `condition` where it already gets a spare's
    `state`. It gets no serial, as before.

## Not built

- "Came on", "Received" and "Warranty ends" on a spare. They are later steps.
- A mark on the canvas. The mark shows in Inventory and on the thing's page.

## Consequences

- One variant and nine fields (keys 910 to 918). Older designs open unchanged.
- Level counts can fall when a count marks spares missing, which is the point.
- "Written off" keeps serials in the design, so it grows with the estate's history.
