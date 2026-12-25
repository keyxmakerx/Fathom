# ADR-0111: Purchases: orders to suppliers, packing slips and their files

**Status:** proposed 2026-12-25. The owner approved the shape on Sign-offs card
`inventory-stack-2026-12-22` (22 Dec 2026): one Purchases tab for the organisation, receivers see no
prices or PO file, and levels receive, read and edit. This record settles how that is kept safe.
Nothing here is built. It becomes accepted when its security review is closed (the last section).

"Orders" already means the job engine (ADR-0084). This is **Purchases** on screen and in code.

## What exists today

- A spare can be `on_order` or `in_transit` inside one design (ADR-0096). Supplier, price and order
  number are custom fields, read by whoever reads the design (ADR-0076 decision 7).
- Nothing holds a purchase across designs, a packing slip, how many are still owed, or a PO file.
- Capabilities are a ladder: read, draw, firmware, steward (`authority.rs`). Each covers those below.
- Organisation-wide sealed lists share `org_sealed.rs`. Files (`design_files`) are sealed per design.

## Decisions

### 1. The store

1. A purchase belongs to the organisation, not to a design, and is a server record, not a graph node.
   `schema/` does not change.
2. Records: **supplier**, **purchase**, **line**, **slip**, **received unit**, **file**. A PO number is
   optional: a purchase can start from a slip.
3. A slip is never treated as the whole order. **Owed is worked out** as ordered minus received, never
   stored. A slip's own back-order count is kept as printed, and a mismatch is shown.
4. **What the database can read without a key:** ids, which record belongs to which, versions, who and
   when, a unit's status word, a file's kind and size, whether a line has a price row, how many units
   arrived (each is a row), which keyed hashes are equal, and the whole grants table. A grant row's seal
   shows tampering; it hides nothing. Everything else is encrypted: names, numbers, places,
   descriptions, ordered quantities, serials, prices, file names and file bytes.
5. Duplicates are found by a keyed hash under its own HKDF label (as the estate index's terms are):
   PO number with supplier, and slip number within a purchase.
6. **Its own key.** Purchases are sealed under a purchases key for each organisation, wrapped under the
   tenant key as the organisation content key is. They do not share the content key, which also seals the
   audit chain and so can never be re-encrypted. Rows record the key's epoch and a revision, both bound
   in. **Rotating this key is not built**; a key of its own is what lets it be added.
7. Caps, all checked under a lock: 500 lines and 200 slips to a purchase, 1,000 units to a slip.

### 2. Who may do what

1. **A separate grant, not a rung.** Receive writes and yet sees less than Read, so it cannot sit on the
   ladder, and no folder or design capability gives any access to Purchases. Drawing in a design never
   shows a price here.

   | | Receive | Read | Edit |
   |---|---|---|---|
   | See purchases, lines, counts, slips, supplier's name | yes | yes | yes |
   | See prices, totals, the PO file | **no** | yes | yes |
   | Record a slip and its units, add a slip photo | yes | no | yes |
   | Correct a slip | their own, until a unit on it is claimed | no | yes |
   | Create or change a purchase, a price, a supplier, a PO file | no | no | yes |
   | Delete a file for good, close or void a purchase | no | no | yes |
   | Place a unit, with Draw on the design | yes | no | yes |
   | Put a unit back to waiting by hand, with a reason | no | no | yes |

2. **The grant is a signed act**, stored as `team_role_defs` rows are: append-only, sealed, signed by a
   Steward of the organisation's root, on the organisation chain, and in the authority head's digest,
   so a removed or edited row refuses the organisation's authority. Its signed bytes have their own tag,
   `fathom/purchase/grant/v1`, and cover the organisation, the root key's fingerprint, the act's id, the
   subject and its sort (a person or a team), the level, the end date or 0, the signer and the signer's
   key fingerprint, the time and the authority epoch. They name no key of the subject: a person may have
   none yet, or several.
3. **The level is a set** of `receive`, `read` and `edit`, written in one fixed order as a role's powers
   are. The empty set takes access away. Receive and Read together may record a slip and see prices.
   - **The newest row for a subject decides.** If it does not count, or its end date has passed, the
     subject has nothing from their own rows. An older row never comes back. This differs from
     `team_role_defs`, which falls back; falling back is wrong for access.
   - **A person's own empty set beats every team.** Otherwise a person has their own set and Receive from
     any team that holds it.
   - **A team may hold Receive only.** Whoever has the Members power on a team can add people to it
     without a Steward (ADR-0081 decision 4), so a team with Read would let its lead hand out prices.
     Read and Edit are given to people.
4. **A root Steward has Edit without a grant.** They could give it to themselves, so refusing would
   only add a step. An empty set does not remove it, and the screen says so. A Steward of a folder has
   nothing here.
5. **Ending access.** A disabled account, or one with no membership row, has nothing. **Suspending a
   folder grant does not touch Purchases**: suspension today is per grant, not per person. So the
   person's page lists Purchases beside their folder access, "End all access" there covers both, and
   an operator can suspend a purchase act as they can a grant. Access is checked on every request, in the
   same transaction as the read or write.
6. Refusals look the same for "not yours" and "not there".

### 3. A receiver is never sent a price field or an order file

1. **Prices are sealed apart** from the lines they belong to, in their own rows with their own label.
   The server does not open a price row for a caller without Read or Edit.
2. **Two response types, not one with blanks.** The receiver's type has no price, total, currency or PO
   file field, so a new price field cannot reach it by being forgotten. The screen is told nothing:
   no "prices hidden", no count of hidden files. The screen itself says "You can receive on this
   purchase" from the level alone.
3. **The price side has its own version, who, when and history**: every price change, and every act on an
   `order` or `slip_priced` file. The side a receiver sees does not move when it moves, carries no
   sequence numbers, and never refuses their save because of it.
4. **Files carry a kind:** `order`, `slip` or `slip_priced`. A receiver is only ever listed, or given,
   `slip`. A slip photo can show a price, so the upload asks "Does it show prices?", with no answer
   pre-chosen. Yes stores it as `slip_priced`, and the receiver who took it cannot open it again. **Each
   kind has its own cap**, so a refused upload says nothing about the others.
5. An Edit holder can change a file's kind. Moving a file to `slip` asks first, since it
   shows it to receivers. A receiver can notice that a photo they once saw has gone; that is accepted.
6. This differs from ADR-0076 decision 7. A price typed on a spare as a custom field is still read by
   everyone who reads that design. Placing a unit **never copies its price** into a design, and the
   screen that offers price fields on spares says who can read them.
7. **Text is where a price can still slip through**, since receivers read descriptions and notes. What the
   paste reader cannot place is dropped and said, never put in a description or a note. Text that looks
   like money in a field receivers read is pointed out to the person typing. A price someone types there
   anyway is shown: Fathom cannot promise otherwise.

### 4. Files

1. A new store, `purchase_files`, sealed under the purchases key. Its associated data binds the
   organisation, purchase, file id, kind, revision and key epoch, so a file cannot be moved to another
   purchase, or an `order` row relabelled `slip`, without failing to open. Changing the kind re-seals.
   **An older copy of the same row, put back by someone who can write to the database, still opens.**
   Each file act's chain entry holds the file's id, kind, revision and a keyed digest, so it can be
   found.
2. Same rules as a design's files: 25 MB each, type by content and not by name (PDF or picture; no text
   files, no SVG), pictures cleaned by `image_clean`, PDFs marked "Not checked", answered as a download
   with `attachment`, `nosniff`, `no-store` and an opaque type.
3. Caps per purchase (20 `order`, 50 `slip`, 50 `slip_priced`) and a total for the organisation (2 GB,
   changeable by an admin), both checked under the organisation's list lock.
4. **Delete for good** empties the bytes, keeps who and when, and says that backups made before still
   hold it for as long as they are kept, off-site copies Fathom does not delete included.
5. No password is needed to open a file in Fathom: access is the grant. Whoever has the running server
   and its key file can read them, as with everything the server seals. The screen and the docs do not
   say otherwise (CLAUDE.md rule 5).

### 5. Text

1. Every typed or pasted text goes through the redaction gate in the browser, and the server refuses
   what still reads as a credential, as orders do. Nothing refused is echoed or logged.
2. PO numbers, part numbers and serials must not trip the gate. The build tests it with made-up values
   at the lengths and shapes suppliers use, and tests that a real-length password
   beside the words people write with it does. **A bare password in a number field does not trip it**, nor
   does a bare licence key, and the gate is not changed here to pretend otherwise.
3. A licence key on a PO is not a serial. The paste reader has no field for one, and the line's note
   goes through the gate like any other text. A PDF may still hold one, which is what "Not checked"
   says.
4. **Personal details.** Slips carry a person's name and address. Fathom stores what the screens show: a
   supplier, a deliver-to place, and one contact line that can be left empty. Paste drops the rest
   and says so.

### 6. What never leaves

No purchase, line, slip, supplier, price, place or file goes into an AI reading, an MCP tool, a prompt,
a view link, the estate index, a live-editing message or a mail notice. Each is an allow-list with a test
that seeds a purchase and looks for its values. Opening any of this to AI is a new decision for the
owner.

- **The chain** keeps ids, the action word and who, never a price, a supplier or a serial.
- **A shipped log gets the action word, who and when**, as it does for every chain entry, and never an id
  or a value. So the action words do not say price or file: `purchase_changed`, `purchase_received`,
  `purchase_grant_signed`.
- **Placing writes only** part, model, name, serial, optic, condition, state, store and bin into a design.
  Supplier, PO number, slip number and price are never written there, because a design's custom fields
  can reach an AI at the notes level and people with a view link. The spare's page asks Purchases where it
  came from, and shows it to someone with a purchase grant.

### 7. Placing what arrived

1. A received unit is `waiting`, `claimed`, `sent` or `placed`. It carries its own id.
2. Placing is a design edit by the person placing, with their own Draw on that design. A purchase grant
   never lets anyone change a design.
3. **No doubles: the server checks the claim where the design is written.** Claiming a unit names the
   person, the design and a fresh node id, and lapses after 15 minutes. The design change names its
   claim. In that change's own transaction, holding the design's lock, the server checks that the claim is
   live, is the caller's, names this design, and that the change adds exactly the claimed node. It then
   marks the unit `placed` and keeps the change's batch id. A lapsed claim refuses the whole change, so a
   late write from a stalled phone adds nothing. Saving a whole design follows the same rule. Locks are
   taken design first, then purchase.
4. **Undo and redo.** Only a change whose `reverses` names that batch returns the unit to `waiting`, in
   the same transaction. A redo is refused if the unit has since been claimed or placed. A node that is
   merely gone proves nothing, since fitting a spare ends it; putting a unit back by hand needs Edit and a
   reason, goes on the chain, and is offered only to someone who can read that design. A slip cannot be
   corrected while a unit on it is claimed, sent or placed.
5. **Who cannot place.** Someone who reads the design but cannot draw sends units to its Unsorted: the
   unit is `sent`, with the entry's id. Sorting the entry marks it placed and discarding it returns it to
   waiting, each in Unsorted's own transaction. Sending is all or none against Unsorted's caps, and
   carries only part, model and serial. Someone who cannot open the design leaves the units waiting.
6. **A design's name can be a secret.** A line's use-at place is typed words. A link to a design, or the
   name of the design a unit went into, is shown only to someone who can read that design. Others see
   "Placed".

### 8. Two people at once

Each receive carries an id made by the phone, unique in the organisation, so a retry over a bad link is
one slip. The same id with different contents is refused. Writes to a purchase take its lock and name
the version they saw. A slip number already recorded on that purchase is refused with who recorded it
and when, and the person can open that slip.

### 9. Keeping, moving, restoring

1. The tables join the backup with everything else (ADR-0070), and a restore brings records, files and
   grants back together. The restore test covers one of each.
   **Restoring an older backup brings back grants ended since**, so the restore steps in
   `docs/OPERATING.md` gain "review Purchases access".
2. The purchases key is wrapped under the tenant key, so a master-key rewrap covers it without
   re-encrypting any row.
3. A purchase is closed or voided, never deleted, so what was received can still be traced. Its files
   and its contact line can be emptied.
4. All tables get row-level security by organisation, and the app role gets only the statements it
   needs: no DELETE anywhere, no UPDATE on grants.

## Migrations

0320 the purchases key, suppliers, purchases, lines and prices. 0321 slips and units. 0322 files. 0323
grants. 0324 entry types. The authority head's digest gains the grants table: with no rows the digest is
what it was. 0323 uses a tenant-only policy, as 0071 does: a policy that hid rows from the operator's
own path would make the digest disagree and lock the organisation out.

## What the build must prove

- A receiver's answers, read on the wire for every route, hold no price, total, currency, `order` file or
  sign of one. A new field on the full type does not appear in the receiver's.
- A receiver's saves, refusals, versions and history are the same whether or not prices and order files
  exist or change.
- Each cell of the table in decision 2.1, allowed and refused, for a person, a team member, a former
  team member, a disabled account, a folder Steward and someone from another organisation.
- An ended or uncounted newest row gives nothing, with an older Edit row under it.
- One edited, removed or replayed grant row grants nothing, and is reported. Putting back the whole
  database as it was is not detected after a restart, and this record does not claim it is.
- Decision 6's lists, each with seeded values.
- Two phones sending the same slip make one. Two people, a late write, an undo and a redo never make
  two spares from one unit, nor lose one.
- A file moved to another purchase, or relabelled in the database, does not open.

## Not in this record

Sending an order to a supplier, invoices, payment, tax, depreciation, carrier lookups, reading a
supplier's PDF (waits on #502), passwords on PDFs (ADR-0112), and warranty mail.

## Security review

First round, 2026-12-25, against main b327d2d7 and the engine: 15 findings, all answered above.

| Findings | Changed |
|---|---|
| 1, 6, 11: placing could double or strand a unit | 7.1 to 7.5, 2.1 |
| 2: suspension is per grant, not per person | 2.5 |
| 3: a team lead could hand out prices | 2.3 |
| 4: taking access away could be beaten or fall back | 2.2, 2.3 |
| 5: caps and versions gave order files away | 3.3, 3.4, 4.3 |
| 7: prices and suppliers through text and placing | 3.7, 6 |
| 8: shipped logs do carry chain entries | 6 |
| 9: the organisation content key cannot rotate | 1.6, 9.2 |
| 10: an older copy of a row still opens | 4.1, 9.1 |
| 12 to 15: what is readable, the gate, backups, retries and caps | 1.4, 1.7, 4.4, 5.2, 8 |

The claim check in 7.3 follows Martin Kleppmann, "How to do distributed locking" (8 Feb 2016, read
2026-12-25): an expired lease is only safe if the store checks it at the write.

Open: the director's review of this revision. Then the owner's acceptance.
