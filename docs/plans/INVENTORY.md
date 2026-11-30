# Inventory: the plan for finishing it

**Written 2026-11-30 for an agent picking this up cold.** It is self-contained: read this page, then
the files it names, and nothing else unless a task says so. The owner is Key Maker (GitHub
`keyxmakerx`). Tracking issue: the "Inventory: finish for beta" issue labelled `inventory`; each task
below has its own issue.

---

## 1. Before you write anything

Fathom is a security-first network documentation tool: one typed graph (`schema/`), several views over
it. Rust engine and server, React + Vite client in plain CSS, PostgreSQL storage, encrypted. Read, in
this order and no further:

1. `CLAUDE.md` (one page): six binding rules. The ones that bite here: a field not in `schema/` does
   not exist (rule 3); anything pasted goes through the browser redaction gate before it is stored
   (rule 4); four sentences are forbidden in any user-facing text (rule 5).
2. `CONTRIBUTING.md` §4: **the** list of commands that must be green before a PR is opened.
3. `docs/NEXT.md` "Ground rules": isolation of the test database, local PostgreSQL, wasm build first.
4. `.context/conventions.md` only if you write a decision record.

Do **not** read `docs/archive/`. Do not quote test counts from documents; read them off your run.

**Hard rules for this work**

- **Browser side: zero external npm packages** (OPEN-QUESTIONS A3). `scripts/gate-npm.sh` fails if
  you add one. Write it yourself.
- **Plain CSS with the tokens in `design/tokens.css`.** No Tailwind, no CSS-in-JS. Ink only; colour
  only as a cable swatch beside its word. Light and dark both.
- **One editor (ADR-0046).** Inventory edits go through the same document functions the canvas uses
  (`applyEditorChange`, `tagObject`, `setFieldValues`, `client/src/document/*.ts`) and land as one
  undo step each. Never write a second code path that mutates the document.
- **Schema first.** A new field or enum value is a schema change: edit `schema/schema.yaml`, give it a
  key in `schema/field-keys.yaml`, bump `schema.version` at the top of the file (0.40 today; additive bumps keep older
  designs opening, ADR-0058 decision 6), record it in `docs/SCHEMA-HISTORY.md`, regenerate
  (`cargo run --locked -p fathom-schemagen` — see `crates/fathom-schemagen`), and keep
  `fathom-schema-check` at **zero failures and zero warnings**.
- **Server stores.** A new server table is a new migration in `crates/fathom-server/migrations/`
  (next free number; 0078 is the newest on main as this is written, and other branches may take
  0079+, so check `origin/main` before you number). An applied migration is never edited. Everything a
  person typed is sealed under the organisation content key; follow `0076_templates_and_cable_views.sql`
  and `src/faceplate_templates.rs` exactly.
- **Security questions are looked up, never answered from memory** (CLAUDE.md rule 1). Cite source
  and read date in the code comment or ADR.
- **Every UI change needs screenshots** (light, dark, and phone width 390 px where the surface shows on
  a phone) for the owner's sign-off. You cannot post to the owner's Sign-offs page: put the
  screenshots in the PR description (or `docs/plans/inventory-shots/` if too many) and say "needs
  sign-off" in the PR. Key Maker carries them over.
- **Never merge.** Open each task as a **draft PR against `main`**, one task per PR unless the task
  says otherwise. Key Maker reviews and merges.
- **Words.** UI text is short plain English sentences, no jargon a home-labber would not know. Match
  the voice of neighbouring strings; `client/src/components/inventory/kinds.ts` is a good sample.

**Running it.** `docs/RUNNING-IT.md` (`docker compose up` from the root). For client-only work:
`bash scripts/build-wasm.sh`, then `cd client && npm ci --ignore-scripts && npm run dev`, and the drive
scripts (`scripts/drive-inventory-v5.mjs`, `scripts/drive-inventory.mjs`) open a seeded design without
a server. Playwright and Chromium are what the drives use.

---

## 2. Goal

Inventory is the estate-of-record half of Fathom: every device, port, part, rack, cable, network and
spare in a design, as a table with a page per row. It is largely built. The goal of this plan is the
owner's **beta** bar ("polished, the app basically done, a few features allowed to be missing") for
Inventory: close the gaps a person meets in daily use, keep it fast at estate size, and leave nothing
half-wired.

Out of scope here (each has its own issue and is someone else's): rack position unknown (#295),
private custom fields (ADR-0062 "Not done"), organisation-wide tags (#55 leftover, in #86), stock
shared across designs (ADR-0076 "Not built"), carrier status fetched from outside services.

---

## 3. What exists today (on `main`)

All paths are under `client/src/` unless they start with `crates/`, `schema/` or `scripts/`.

| Area | Where | Notes |
|---|---|---|
| Kinds and rows | `components/inventory/kinds.ts` | `Kind` union and `KIND_GROUPS` (the side list). Docs and Maintenance are *not* listed: not built. |
| Shell of the place | `components/inventory/InventoryPlace.tsx` | Side list, Where bar, toolbar, table, item pages, Back state in the URL. |
| Table | `DataTable.tsx`, `ColumnMenu.tsx`, `fitColumns.ts`, `sorting.ts`, `ListFoot.tsx`, `totals.ts` | Virtual scroll, sticky head, column menus, totals. |
| Filter line and search | `query.ts` (+ `query.test.ts`), `FilterLine.tsx`, `suggest.ts`, `facets.ts`, `rowQuery.ts`, `search.ts`, `FindBox.tsx` | One query language; "Reading as". |
| Saved views | `views.ts` | Pinned (built in) and Mine (localStorage). **Shared is reserved, not built** (comment at the top of the file). |
| Bulk edit | `bulk.ts`, `bulkEstate.ts` | Preview diff, one undo. |
| Item pages | `ItemPage.tsx`, `PageParts.tsx`, `cablePath.ts`, `CableCorrections.tsx` | Device, rack, cable (path strip, corrections from the floor). |
| Spares and stores | `components/inventory/StockPanel.tsx`, `stock.css`, `document/stock.ts` (+ test) | ADR-0076. Parts › On hand. States `spare, reserved, on_order, in_repair, lent, retired` (`STOCK_STATES`, line ~68). Store pages bin by bin (`StoreBinPage`). |
| Custom fields | `document/fields.ts`; server `crates/fathom-server/src/field_defs.rs` | ADR-0062. Organisation-wide definitions; values are `FieldValue` nodes. Starter set on a spare: Price, Supplier, Order number, Warranty end. |
| Tags | `components/inventory/TagsPanel.tsx`, `document/tags.ts` | ADR-0059, sign-off r111. Per design. |
| Networks, prefixes, VLANs, addresses | `NetworksPanel.tsx`, `IpamPages.tsx`, `document/ipam.ts` | ADR-0067, ADR-0083. |
| Every site | `EverywherePanel.tsx`; server `crates/fathom-server/src/estate.rs` | ADR-0079 estate index. |
| Labels | `print/LabelsPreview.tsx`, toolbar in `ListToolbar.tsx` | Brother TZe/QL and A4. Devices, racks, cables, ports, store bins. **No door labels for rooms.** |
| Firmware | `components/firmware/`, `document/firmware.ts` | Spares are not covered: `StockItem` has no version. |
| Docs | `components/docs/`, `document/docs.ts` | Docs on a device, port, cable, rack, model or the design. **No Docs kind in Inventory.** |
| Maintenance plans | `components/plans/`, `document/plans.ts` | **No Maintenance kind in Inventory.** |
| Engine side | `crates/fathom-inventory/` | Rows, trace, work clashes, rack geometry. |
| Schema | `schema/schema.yaml` `StockItem` (~line 2141), `StockLevel`, `Store` | `StockItem.due`, `ticket`, `assigned_to` already exist. |
| Check | `crates/fathom-wasm/src/checks.rs` `stock.below-minimum` | On order does not count as on hand. |
| Drives | `scripts/drive-inventory-v5.mjs` (`?scene=scale`, `FATHOM_SCALE`), `scripts/drive-inventory.mjs` | Screenshots and timings. |

Decision records to read **only for the task that names them**: ADR-0062 (table and custom fields),
ADR-0076 (spares and stores), ADR-0059 (tags), ADR-0075 (phone and labels), ADR-0091 (where controls
live). All in `docs/decisions/`.

Open PRs that touch Inventory and may land first: #332 (Tags rename/delete), #333 (faceplate templates
and Cables lists on the server), #368 (column heads never cut). Rebase onto `main` before you start a
task and again before you mark it ready.

---

## 4. Tasks

Do them in this order. Sizes: S (a day or less), M (two to four days), L (a week). Each is one draft PR.

### INV-0 · Baseline: scale and drive (S)

Run the scale scene at 2,000 devices, 12,000 ports, 5,000 cables and record timings. This is the
gate every later task must not break.

- Run `scripts/drive-inventory-v5.mjs` with `FATHOM_SCENE=scale`, raising `FATHOM_SCALE` until the
  seeded design reaches that size (read the script and its `drive.html` scene to see what one unit seeds). Record open, filter, sort, scroll and bulk-preview times.
- Write them to `docs/plans/inventory-baseline.md` with the commit hash, the machine and the date.
- If any interaction takes over 300 ms, open an issue with the profile the script prints; do not fix it
  in this PR.

**Done when:** the baseline file exists and the drive passes on `main`.

### INV-1 · Shared saved views (M)

Today a saved view is kept in one browser (`views.ts`, "Mine"). Teams want "Overdue repairs" or
"Edge ports without a VLAN" saved once for everybody.

- Server: an organisation-wide store of saved views, shaped exactly like faceplate templates
  (`0076_templates_and_cable_views.sql` part A, `src/faceplate_templates.rs`): sealed name, kind,
  filter line and sorts; clear ids, maker, time, version, key epoch. Routes list, create, rename,
  remove. Who may share: **anyone holding `draw`** somewhere in the organisation (default, see Q4);
  its maker or a Steward removes it. No chain entry, not a design field.
- Client: `views.ts` gains a Shared list loaded from the server; the side list shows Shared views
  under their kind with the existing Mine/Shared/Pinned grouping; "Save as a view" offers
  "Just me / Everyone in the organisation". A Mine view can be shared later from its ⋯ menu.
- A filter line can hold names from the design; it is sealed for that reason. A view whose fields no
  longer exist still opens and says which term it cannot read (the query parser already names bad terms).
- Tests: server unit and route tests (sealing round-trip, isolation between organisations under
  row-level security — read `docs/NEXT.md` rule 3 first), client tests for load/merge/remove.

**Done when:** a view saved as "Everyone" by one account appears for a second account in the same
organisation, not in another organisation, survives a reload, and its text is not readable in the
database row.

### INV-2 · Docs and Maintenance kinds (M)

The v5 design listed Docs, Maintenance and Issues together; only Issues is built.

- Add `docs` and `maintenance` to `Kind` and the third group of `KIND_GROUPS` (`kinds.ts`), with rows,
  columns and facets like the Issues kind.
- Docs rows: title, what it is about (device, port, cable, rack, model, design), files count, last
  changed. A row opens the doc as `DocsOverlay` does today. Read from `document/docs.ts`; no new schema.
- Maintenance rows: plan name, state, window, steps done of total, assigned to, clashes. A row opens
  the plan (`components/plans/PlanPanel.tsx` / `PlanListPage.tsx`). Read from `document/plans.ts`.
- Filter fields for both so `state:open window>2026-12-01` works; add both to the `?` field list.
- Where bar narrows both (a doc about a rack in another room is hidden).

**Done when:** both kinds list, filter, sort, open and come Back to the same place; drive screenshots
in light, dark and phone.

### INV-3 · Shipments: on order, in transit, received (L) — needs a decision record

Issue #246 (owner's idea). Spares already have `on_order` and a `due` date; suppliers and order
numbers are custom fields. What is missing is the shipment and the arrival.

- Write the next free ADR number (`ls docs/decisions`) as **proposed**: the answers to Q1–Q3 below
  with the recommended defaults, and say the owner confirms on the Sign-offs page.
- Schema (additive bump): `StockItem.state` gains `in_transit`; new optional `StockItem.carrier`
  (Text) and `StockItem.tracking` (Text). Keys in `field-keys.yaml`. `due` keeps meaning the expected
  date. The AI reading (`crates/fathom-server/src/ai_reading.rs`) lists state and due but **never**
  the tracking number (treat it like an RMA number, ADR-0076 decision 10).
- Client (`document/stock.ts`, `StockPanel.tsx`): moves "On order → Shipped" (asks carrier and
  tracking, both optional) and "Shipped → Arrived" (asks which store and bin; becomes `spare`). An item
  of part `device` can arrive **as a device to place**: it becomes an unplaced device ("place it later",
  pinned on the canvas the way `pinOnCanvas` does) carrying the model and serial, and the stock item ends,
  in one undo step.
- On hand's state list gains In transit; "below the level kept" says "n on order, m in transit" beside
  the shortfall. The `stock.below-minimum` check itself does not change (it still counts only spares).
- Tracking numbers are **typed only**: no carrier lookup, no outbound call. Show a plain-text value; a
  link to a carrier site is out of scope.
- Paste and CSV import (`Add to stock`) read optional `carrier` and `tracking` columns.

**Done when:** a spare goes on order → shipped → arrived into a store as three undo steps; a device
order arrives as an unplaced device; the schema check is clean; the AI reading test proves the
tracking number never leaves.

### INV-4 · Firmware version on spares (S) — only if Q5 stays "yes"

ADR-0076 "Not built": a spare has no version, so a spare that would go in behind the firmware target is
not flagged.

- Schema: optional `StockItem.version` (Text), additive bump (can share INV-3's bump if they land
  together; otherwise its own).
- `document/firmware.ts`: a spare of a model with a firmware target, whose version is set and behind,
  shows "behind" on its On hand row and in Inventory › Firmware's list. Unknown version says "not known".
- `show version` / `show chassis hardware` paste into Add to stock fills it when present.

**Done when:** a spare at an older version shows as behind; the check list and firmware page agree.

### INV-5 · Door labels for rooms (S)

Labels print for devices, racks, cables, ports and bins, but not for a room or closet door (STATE.md,
"Phone field view and labels": "Not yet: door labels").

- In `print/LabelsPreview.tsx`, a room label: the room's name, its building and site, and a QR code to
  `/scan#<design>/<room id>` (same form as other labels; `components/phone/scan.ts` parses it).
  Scanning opens the room's place in Inventory with the Where bar set to it.
- Offer it from the building floor plan's room and from Inventory's Where bar ("Print door label").
- Sizes: A4 thirty a sheet and Brother 62 mm; reuse the existing size list.

**Done when:** a printed door label scans on a phone (or with the drive's scan stub) to that room.

### INV-6 · Polish pass against the beta bar (M)

After INV-1 to INV-5, one pass with the drive at desktop, tablet (768 px) and phone (390 px), light and
dark, over every kind. Fix what is cut, overlapping, unlabelled or slow; do not add features. Attach
before/after screenshots for each fix. Re-run INV-0's timings and add them to the baseline file.

---

## 5. Acceptance for every task

1. Every command in `CONTRIBUTING.md` §4 green, on a fresh database for `cargo test --workspace`.
2. Schema check: zero failures, zero warnings.
3. No new npm package; no new Rust crate without saying why in the PR (server crate cap 200).
4. Every new user-facing string passes `scripts/forbidden-claims.sh`.
5. INV-0's timings not worse by more than 20 % at scale.
6. A drive script (new or extended) exercises the change and saves screenshots.
7. Draft PR against `main`, its description listing what changed, what was not done and why, and the
   screenshots. Link the task's issue with "Part of #N" (not "Closes": the owner closes on sign-off).
8. `docs/STATE.md`: add or correct the one paragraph your task changes. Keep it short; it is not a
   changelog.

---

## 6. Open questions, with the default to build

Build on the recommended default. The owner may override on the Sign-offs page; if they do, the change
comes as a comment on the task's issue.

**Decided 30 Nov 2026.** Key Maker approved the Sign-offs card for this plan (r164,
`inventory-plan-defaults`) with every recommended pick: Q1 A, Q2 A, Q3 A, Q4 A, Q5 A, Q6 A, Q7 A. The
defaults below are now decisions, not guesses. INV-4 goes ahead.

| # | Question | Recommended default | Other option |
|---|---|---|---|
| Q1 | Tracking numbers: typed only, or fetched from the carrier? | **Typed only.** No outside service, no credentials, no outbound network from the server. | Fetch status from carriers (needs an ADR on outbound calls and keys). |
| Q2 | Where does a shipment live? | **On the spare, in the design** (`StockItem` fields), so it shares undo, history and the design's readers. | An organisation-wide orders store on the server. |
| Q3 | A device that arrives: what does it become? | **An unplaced device, "place it later"**, carrying model and serial; the stock item ends. | It stays in stock as part `device` until someone places it. |
| Q4 | Who may save a view for everyone? | **Anyone who can Draw**; the maker or a Steward removes it. | Stewards only. |
| Q5 | Record a firmware version on spares (INV-4)? | **Yes**, optional field, so the firmware check covers spares. | No; leave spares out of firmware. |
| Q6 | Is "rack known, U unknown" (#295) part of this plan? | **No.** It is a canvas-wide schema change (about 250 readers); it stays its own issue. | Yes, as INV-7 after the polish pass. |
| Q7 | Tags across the organisation? | **Not now.** Tags stay per design. | Organisation-wide tags as part of this plan. |
