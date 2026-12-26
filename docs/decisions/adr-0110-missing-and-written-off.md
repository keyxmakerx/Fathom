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

- "Came on" and "Received" on a spare. They are later steps.
- A mark on the canvas. The mark shows in Inventory and on the thing's page.

## Warranty end and the reminder (2026-12-26)

**The date.** Schema 0.56 adds `warranty_end`, the last day of a warranty, to StockItem (920),
Chassis (921), Card (922) and PowerSupply (923); 924 stays free. It moves with the item when a spare
is fitted, taken out or swapped. A fitted optic is a value on its port and not a node, so it has no
date. The estate index carries the date in the sealed body of the row. A written-off or missing item
has none there, and neither does a card or power supply in a box that is marked not found.

**The reminder** is a mail of its own kind, `warranty_ending`: in the daily digest by default, at
once or off under Your account, Mail.

- It says how many items end in the next 30 days, how many of those in the next 7, and links to
  Fathom. Nothing else: no organisation, design, item, model, serial, supplier or price.
- It goes when an item comes within 30 days of its end, and again within 7. The pass runs once a UTC
  day for each organisation and catches up days the server was off, in one line. An item whose end
  has passed never triggers. A date first entered when it is already inside 30 days sends nothing
  for that point; it is still counted, and still listed.
- It goes to members who can Draw on the design the item is in, and counts only the items in designs
  that person can draw in, checked as them when the notice is written. A disabled account gets
  nothing. A line already waiting for a digest is sent even if a grant ends before the digest goes,
  as a "due tomorrow" line is. It is dropped if by then the account is disabled or has left the
  organisation.
- One organisation is one transaction: its notices and the day it was checked commit together. A
  pass that fails writes nothing and is tried again. A person whose stored notice address does not
  open is skipped and logged, and the others are not held up.

**The list.** Home, Work shows items ending within 90 days or ended in the last 30, in the designs
the reader can read. The server keeps the opened, sorted list in memory for up to 60 seconds,
bounded in lists and items, and never writes it down. It is kept under the organisation, the exact
set of designs the reader can read with their index versions, and the UTC day. What the reader can
read is worked out on every request, so a reader whose access has changed never gets the old list;
readers with the same set share one.

**What the database can learn.** No date is stored in the clear: it is only in sealed bodies.
Migration 0325 adds `mail_organisations.warranty_checked_on`, the day the pass last ran, which is
not a warranty date. Rows with a date share one keyed term, so someone reading the database can
count the rows that have a date and, their design, element id and kind being in the clear, say which
rows those are. A notice waiting for a digest has its kind, person, organisation and time in the
clear, so it says that something that person can draw in ends in about 30 or 7 days (a wider span
after the server was off). The server holds the keys and can read every date.

## Consequences

- One variant and nine fields (keys 910 to 918). Older designs open unchanged.
- Level counts can fall when a count marks spares missing, which is the point.
- "Written off" keeps serials in the design, so it grows with the estate's history.
