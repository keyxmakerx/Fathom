# Verify and Receive: the plan for building them

**Written 2026-11-30.** The design is ADR-0094 (proposed): read it first. This page is the order of
work. It follows the same hard rules as `docs/plans/INVENTORY.md` (#383): `CLAUDE.md`, `CONTRIBUTING.md`
§4 green, no npm package, plain CSS with `design/tokens.css`, one editor (ADR-0046), a new server table
is a new migration sealed under the organisation content key, screenshots in light, dark and at 390 px
for sign-off, and **draft PRs only; the owner merges**. Each task has its own issue under the
tracking issue.

ADR-0094 is accepted (sign-off `r29-verify`, 2026-11-30). **The owner asked for Verify before the alpha** (#382): VER-1 to VER-4 come first. Receive (VER-5, VER-6) follows.

## Why this order

Door labels let a count start by scanning a door. Verify by Fathom label works on every phone,
iPhone included, with no new dependency, so it comes first. Unsorted reuses the count store and
gives Verify's "Not in Fathom" somewhere to go. Receive from Shipments needs #376. The iPhone barcode
decoder is research with a dependency decision, so it runs beside the rest and blocks nothing.

## Tasks

Sizes: S (a day or less), M (two to four days), L (a week). One draft PR each.

### VER-0 · Door labels for rooms (S): this is INV-5, #378

Not repeated here. Verify's "scan the door to start" needs it.

### VER-1 · The count store on the server (M)

- Migration (next free number; check `origin/main`), shaped like cable corrections (migration 0036
  and its routes): a count (design, scope, state open / finished / accepted / dismissed, started by,
  times) and its scans (what was read, the node it matched if any, the bucket, who, when). Everything
  a person typed or a camera read is sealed under the organisation content key.
- Routes: start, add a scan, finish, list open and finished counts for a design, accept (all or
  chosen rows), dismiss. Read may start and scan; Draw may accept and dismiss. Sender and decider are
  bound to the session account in the database.
- Caps, as the corrections' are: open counts per person, scans per count.
- Tests: sealing round-trip, row-level isolation between organisations (`docs/NEXT.md` rule 3),
  Read cannot accept, caps.

**Done when:** a count started and filled by one Read account is listed for a Draw account in the
same organisation, not in another, and its scan text is not readable in the database row.

### [x] VER-2 · Verify on the phone (M)

- "Verify here" on the Where bar, a rack's page and a store's page; on the phone, scanning a door,
  rack or bin label offers Verify.
- The Scan sheet in count mode: each scan shows its bucket (Found, Somewhere else, Not in Fathom,
  Already counted), with a running tally. Matching order is ADR-0094 decision 8.
- **iPhone path:** when a Fathom label opens from the Camera app and this person has a count open,
  the scan page offers **Count it in <scope>** as one tap.
- Finish shows "Not seen" with mark missing.
- Drive: extend `scripts/drive-phone.mjs` with a scan stub; screenshots at 390 px, light and dark.

**Done when:** a room of a seeded design is counted by label on a phone-width drive, with one item in
each bucket, and the count reaches the server finished.

### [x] VER-3 · Review and accept at a desk (M)

- Inventory lists counts waiting for review. A count's page shows each bucket; Accept all, or tick rows.
- Accepting is one undo step through the ordinary document functions: moves for "Somewhere else",
  a note for "missing" until "queued for removal" exists (ADR-0094 decision 4). Not in Fathom rows go
  to Unsorted (VER-5) when the count is accepted, and the scan's text is re-sealed empty.
- If the edit or its save fails, the count reopens, as a correction does.

**Done when:** accepting a count moves the misplaced item, notes the missing one, and Undo puts both
back in one step.

### [x] VER-4 · Last verified (S)

- An Inventory column and filter fields `verified` (date) and `verified:never`, read from accepted
  counts. Not a schema field (ADR-0094 decision 7).
- Add both to the `?` field list.

**Done when:** `verified:never` lists exactly the items no accepted count has seen.

**Ticked 2026-11-30** (VER-2, VER-3 and VER-4), on `scripts/drive-verify.mjs`: the whole flow against the real server and PostgreSQL. Its screenshots are `docs/80-review/evidence/2026-11-30-verify-server-*.png`. It counts a rack, not a room, and accepts a Not seen row; Somewhere else is proved by `scripts/drive-phone.mjs` against the harness's stand-in, not by the real server.

### VER-5 · Unsorted and Receive (L)

- Receive: a count with nothing expected; each scan becomes an Unsorted entry with what was read, up
  to two photos (stored and sealed as device photos are), a note, where and who.
- Unsorted: a list in Inventory. Turn an entry into a device to place, a spare or a part, with serial
  and photo filled in, one undo step; many of the same model at once; or discard (re-sealed empty).
- Photos never go to an AI unless the organisation's AI setting allows it; an AI reading of one lands
  as a suggestion.

**Done when:** three boxes received on a phone become one device to place and two spares at a desk,
in one undo step, with their serials and photos.

**Built 2026-12-11, waiting on the owner's sign-off**, on `scripts/drive-verify.mjs` (checks R1 to
R19, real server and PostgreSQL; screenshots `docs/80-review/evidence/2026-12-11-receive-*.png`).
Two things differ from the bullets above. Receive is not a count: each read is an Unsorted entry of
its own (`unsorted_entries`, migration 0120), because a count's scans can only be added by Read and a
count's photos would have nowhere to live; an accepted count's Not in Fathom scans move into the
same list. Photos are sealed in `unsorted_photos` (not design files, which need Draw) and copied into
the design's files when a person with Draw sorts them, then emptied. No AI reads a photo yet; the
first photo on a phone says photos are not checked for passwords. A device takes no model at sort
time (pick it when placing, as Inventory's add does).

### VER-6 · Arrived opens Receive (S): after #376

Shipments' "Arrived" opens Receive with the order filled in, so the serial is scanned as it comes off
the truck.

**Built 2026-12-11, waiting on the owner's sign-off**, on INV-3 (#450, ADR-0096), proved by
`scripts/drive-verify.mjs` O1 to O11 (screenshots `docs/80-review/evidence/2026-12-11-order-*.png`). An
order on order or in transit offers "Scan serials as they come off": Receive opens titled with the order
("Receiving EX4300-48P ×3"), counts "n of 3 scanned" and receives into the order's store. Each entry keeps
the order inside its sealed body. At a desk a box from an order comes off it through Shipments' own verbs:
`arriveAsDevice` for a device to place (it takes the order's model), `receiveStock` for a spare or part,
one at a time with its serial (`receiveStock` gained `count` and `serial` for this). A box whose order has
all arrived is made as any other.

### VER-R · Research: a barcode reader for iPhones (S, research only)

Safari on iPhone has no in-page barcode reader. Compare a Rust crate compiled for the browser with
code written here: size, what it reads (Code 128, Code 39, Data Matrix, EAN-13, UPC-A, QR), whether
it is maintained, its advisories, and the dependency gates' rules. Every claim looked up with source
and date (CLAUDE.md rule 1). Output: a proposed decision record. No code.

**Built 2026-12-12, after the research (`/mnt/project-files/briefs/research/400-iphone-barcode-reader.md`,
option A, approved through the director):** a reader written here, with no new crate, in
`crates/fathom-barcode`, compiled into the engine module as `OP_BARCODE`. The Scan sheet uses it where
the browser has no reader of its own, so typing stays the path that always works. Proved by
`scripts/drive-verify.mjs` S1 to S4. QR and Data Matrix are left out, as the research advised.

## Questions the owner answered (all as recommended, r29-verify)

| # | Question | Answer | Turned down |
|---|---|---|---|
| V1 | May a person with Draw accept their own count? | **Yes**: they could make the same edits by hand. | Always a second person. |
| V2 | Where do counts live? | **A sealed server store**, like cable corrections. | In the design, as nodes. |
| V3 | "Not seen" becomes what? | **A proposal to mark missing**; never a removal. | Nothing; only listed. |
| V4 | Scans without signal? | **Not kept**: the scan fails in plain view. | Kept on the phone to send later (own decision, security review). |
| V5 | Smallest scope? | **One store bin.** | One rack. |
