# ADR-0094: Verify and Receive: counting what is there, and holding what is not sorted yet

**Status:** accepted 2026-11-30. The owner asked for both on the work account: "scan boxes on my phone
and go back later to inventory them", and a **Verify** in Inventory, "where I can start scanning stuff
to see what we have against what is in Inventory". On the Sign-offs page they approved cards
`r29-verify`, `r29-unsorted` and `r29-door` with every recommended pick, except one: **Verify is
built before the alpha**, not after. The tasks are in `docs/plans/VERIFY.md`.

## What exists today

- **Scan** on a phone (ADR-0075): a Fathom label (`/scan#<design>/<id>`) opens its item; any other text
  goes to Find. A Scan button fills a serial on an item that already exists. Labels print for devices,
  racks, cables, ports and store bins; not yet for room doors (#378).
- **Safari on iPhone has no in-app barcode reader** (`ScanSheet.tsx`, caniuse "BarcodeDetector API",
  read 2026-10-26). A Fathom label still opens from the iPhone Camera app.
- **Cable corrections** (`STATE.md`, migration 0036): anyone with Read sends "Traced", "Label wrong" or
  "Not here" about a cable; someone with Draw accepts it as one undoable edit or dismisses it. A
  sealed server store, not graph nodes, with caps per sender and per design.
- **Spares and stores** (ADR-0076) and the planned **Shipments** (#376: on order, in transit, arrived).

Nothing lets a person count a room against the records, or hold a scan of something Fathom does not
know yet.

## Decisions

1. **Names.** The action is **Verify**; one run of it is a **count** ("Verify this room"). Inventory
   keeps its name: renaming it touches every view and every document. Taking in new things is
   **Receive**, and what it collects waits in **Unsorted**.
2. **A count has a scope:** a room, a rack, a store or one bin, or a whole site. Start one from
   Inventory's Where bar ("Verify here"), from a rack's or store's page, or on a phone by scanning a
   door, rack or bin label and choosing Verify.
3. **Every scan lands in one of four places:**
   - **Found:** it is in the scope and the records agree.
   - **Somewhere else:** the records put it elsewhere. The count proposes "move it here".
   - **Not in Fathom:** goes to Unsorted with what was read (decision 10).
   - **Already counted:** said once, not counted twice.
4. **Finishing lists what was expected and not seen.** Nothing is removed. "Not seen" offers **mark
   missing**, which is a proposal like the rest (decision 5). Once round 28's "queued for removal"
   exists, missing uses the same mark; until then an accepted missing mark becomes a note on the item,
   as an accepted "Not here" cable correction does today.
5. **Checks and balances: a count's results are proposals.** Anyone with Read on the place may count.
   Someone with Draw reviews the finished count and accepts all or some of it as **one undo step**
   ("accepted the count of IDF-2"), or dismisses it. A person with Draw may accept their own count,
   since they could make the same edits by hand. A Steward requiring a second person for a folder is
   left to the work-clash rules (#315).
6. **Counts live in a server store, sealed under the organisation content key**, shaped like cable
   corrections: not graph nodes. A count is an observation, not a network fact, and keeping it out of
   the design keeps the design's history quiet. The design changes only through what is accepted. The
   database binds the counter and the accepter to the session account.
7. **Last verified.** Every item gets "last verified" (date and who) from accepted counts, shown as an
   Inventory column and filter (`verified<2026-06-01`, `verified:never`). It is read from the count
   store, so it is not a schema field and does not churn the design (CLAUDE.md rule 3 covers graph
   fields; server stores such as corrections already live outside `schema/`).
8. **What a scan matches, in order:** a Fathom label for this server (exact); then a serial the design
   holds (`Chassis`, `Card`, `PowerSupply`, `PassiveNode`, `StockItem`); otherwise Not in Fathom, with
   the text kept. A label from another origin is never followed (`parseScannedText`'s rule).
9. **Every phone, Fathom labels first.** While a person has a count open, opening a Fathom label from
   the phone's own Camera app lands on the scan page, which offers **Count it in IDF-2** as one tap. So
   an iPhone can Verify by label with no barcode reader in the page. Manufacturer barcodes (serials on
   boxes, optics, power supplies) need a reader: Android's built-in one works today; on an iPhone the
   person types the serial. **A barcode decoder Fathom ships itself** (a Rust crate compiled for the
   browser, or code written here; no npm package, OPEN-QUESTIONS A3) **is its own decision record**,
   with the dependency and security lookups CLAUDE.md rule 1 requires. Not decided here.
10. **Receive and Unsorted.** Receive is a count with nothing expected: every scan becomes an
    **Unsorted entry** holding what was read, up to two photos, a note, where it was (if chosen), who
    and when. Unsorted is a list in Inventory. At a desk a person with Draw turns an entry into a device
    to place, a spare or a part, with the serial and photo filled in (one undo step), or discards it.
    Many entries of the same model turn into many items at once. A discarded entry is re-sealed empty,
    as a dismissed correction is. Shipments' **Arrived** (#376) opens Receive with the order filled in.
11. **Photos** are stored like device photos, sealed. A photo of a box label can show serials, so it is
    handled as a serial is: it never leaves the workspace, and it goes to an AI only where the
    organisation's AI setting allows it. An AI reading of a photo lands as a suggestion a person
    accepts, never as a fact.
12. **No offline, for now.** The phone view needs a connection. A scan made without signal fails in
    plain view and is not kept on the phone. Keeping scans on a phone to send later puts network data
    on a device Fathom does not control; that is its own decision, with a security review.
13. **Limits and record.** Caps like the corrections' (open counts per person, entries per count,
    Unsorted entries per design). Who started, scanned, accepted and dismissed is recorded; History
    (#49) shows it once that exists.
14. **The owner's standing rule holds:** practise on the home lab; no corporate data on the home server
    until Fathom runs at work and #104 is closed.

## After it was built (sign-off r30, 2026-12-01)

The owner approved the screens as built. A store count expects only stock items with a serial, so
a counted pack with none never reads as Not seen. "Somewhere else" stays a note with an Open it
link; nothing is moved automatically.

## Not decided here

- The barcode decoder for iPhones (decision 9).
- Offline scanning (decision 12).
- Counts across designs at estate scale (ADR-0079's index could carry them later).
- Reading text from a photo by machine (OCR) without an AI.
- A public, signed-out scan view (ADR-0065 §8 keeps it a later idea with a security review first).
