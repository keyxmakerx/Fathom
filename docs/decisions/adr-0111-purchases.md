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
   optional. **A purchase can start from a slip**, and a receiver may start one that way: the slip's own
   lines and the supplier's name as typed, with no PO number or price. Someone with Edit joins it to a
   supplier and a PO later. At most 200 of these may wait at once.
3. A slip is never treated as the whole order. **Owed is worked out** as ordered minus received, never
   stored. A slip's own back-order count is kept as printed, and a mismatch is shown.
4. **What the database can read without a key:** ids, which record belongs to which, versions, who and
   when, a unit's status word, a file's kind and size, whether a line has a price row, how many units
   arrived (each is a row), which keyed hashes are equal, and the whole grants table. A grant row's seal
   shows tampering; it hides nothing. Everything else is encrypted: names, numbers, places,
   descriptions, ordered quantities, serials, prices, file names and file bytes.
5. Duplicates are found by a keyed hash: PO number with supplier, and slip number within a purchase. Its
   key is derived from the tenant key under its own HKDF label, as the estate index's is, so rotating the
   purchases key later never touches it.
6. **Its own key.** Purchases are sealed under a purchases key for each organisation, wrapped under the
   tenant key as the organisation content key is. They do not share the content key, which also seals the
   audit chain and so can never be re-encrypted. Rows record the key's epoch and a revision, both bound
   in, and each write under the key is counted as the other keys count theirs. Price history is kept in
   ordinary rows and not on the chain, so every row under this key can be sealed again and an old epoch
   can one day be retired. **Rotating this key is not built.**
7. Caps, all checked under a lock: 500 lines and 200 slips to a purchase, 1,000 units to a slip.

### 2. Who may do what

1. **A separate grant, not a rung.** Receive writes and yet sees less than Read, so it cannot sit on the
   ladder, and no folder or design capability gives any access to Purchases. Drawing in a design never
   shows a price here.

   | | Receive | Read | Edit |
   |---|---|---|---|
   | See purchases, lines, counts, slips, supplier's name | yes | yes | yes |
   | See prices, totals, the PO file | **no** | yes | yes |
   | Start a purchase from a slip (1.2) | yes | no | yes |
   | Record a slip and its units, add a slip photo | yes | no | yes |
   | Add a PDF | no | no | yes |
   | Correct a slip | their own, until a unit on it is claimed | no | yes |
   | Create or change a purchase, a price, a supplier, a PO file | no | no | yes |
   | Delete a file for good, close or void a purchase | no | no | yes |
   | Place a unit, with Draw on the design; send it to a design's Unsorted, with Read there | yes | no | yes |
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
   - **The newest row for a subject decides.** An older row never comes back. This differs from
     `team_role_defs`, which falls back; falling back is wrong for access.

     | Newest own row | Own access | Receive from a team |
     |---|---|---|
     | none was ever signed | nothing | yes |
     | a set, and it counts | that set | yes |
     | a set whose end date has passed | nothing | yes |
     | the empty set, whether or not it counts | nothing | **no** |
     | a set that does not count | nothing | **no** |

   - **A team may hold Receive only.** Read and Edit are given to people, so no team can hand out prices.
   - **A lead cannot hand out Receive either.** Whoever has the Members power can add people to a team
     without a Steward (ADR-0081 decision 4). For Purchases, a membership counts only if a Steward signed
     it, or it already stood when the team's newest purchase act was signed. The Steward signing that act
     is shown those members, and the act binds the authority epoch, which moves with every team act, so a
     name added in between refuses the signature. A person a lead adds later has the team's folders and
     not Purchases, and the team's page says so beside their name.
4. **A root Steward has Edit without a grant.** They could give it to themselves, so refusing would
   only add a step. An empty set does not remove it, and the screen says so. A Steward of a folder has
   nothing here.
5. **Ending access.** A disabled account, or one with no membership row, has nothing. A root Steward ends
   someone's access at once by signing the empty set, which also stops what their teams give. **Suspending
   a folder grant does not touch Purchases**, and there is no suspension of a purchase act:
   `grant_suspensions` refers to folder grants only. In an emergency an operator disables the account. The
   person's page (step 2c) lists Purchases beside their folder access, so neither is forgotten. Access is
   checked on every request, in the same transaction as the read or write.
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
   kind has its own cap**, so a refused upload says nothing about the others (4.3).
5. An Edit holder can change a file's kind. Moving a file to `slip` asks first, since it
   shows it to receivers. A receiver can notice that a photo they once saw has gone; that is accepted.
6. This differs from ADR-0076 decision 7. A price typed on a spare as a custom field is still read by
   everyone who reads that design. Placing a unit **never copies its price** into a design, and the
   screen that offers price fields on spares says who can read them.
7. **Text is where a price can still slip through**, since receivers read descriptions, notes and the names
   of `slip` files. What the paste reader cannot place is dropped and said, never put in a description or
   a note. Text that looks like money in anything receivers read, a file's name included, is pointed out
   to the person typing. A picture a receiver adds is named by the server ("Slip photo 2"). A price
   someone types there anyway is shown: Fathom cannot promise otherwise.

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
3. **Nothing about order files shows in a limit.** Each kind has its own cap on a purchase (20 `order`, 50
   `slip`, 50 `slip_priced`) and its own total for the organisation (2 GB, 2 GB and 1 GB, changeable by an
   admin), checked under the organisation's list lock. No total is shared between kinds, so a receiver
   who uploads until refused learns nothing about order files and cannot stop a PO being filed. They can
   learn roughly how many priced slip photos there are; that is accepted. One person may add 500 MB in a
   day without Edit.
   **Receivers add pictures only.** A PDF comes from someone with Edit, so a receiver cannot leave one
   for them to open.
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
3. **No doubles: the server checks where the design is written.** Claiming a unit names the person, the
   design and a fresh node id, and lapses after 15 minutes. The server keeps every node id it ever gave
   out. The check runs on what a change *does*, not on what it says it does:
   - It runs inside the design change's own transaction, holding the design's lock, after the lookup that
     answers a retry of a change already stored, and it reads the ids the change added, revived and
     removed from the head that applied it.
   - **Adding a node with an id Purchases gave out** needs that id's live claim, held by the caller, for
     this design. The caller's Receive or Edit is checked again here. Otherwise the whole change is
     refused, whether or not it mentions a claim, so a queued write sent late adds nothing.
   - When it passes, the unit becomes `placed` in the same transaction, and the unit keeps the batch id.
   - One change may place many units. Locks are taken in one order: the design, then Unsorted entries by
     id, then purchases by id.
   - **A whole-design save** has no batch to check. It is refused if it adds or revives any id Purchases
     gave out, with words saying to place it as a change. Making a new design from a copy is not placing:
     the copy's spare is a drawing, as every copied spare is today, and no unit points at it.
4. **Undo and redo follow the node, not the label.** `reverses` alone proves nothing, since a change can
   name a batch and do something else.
   - A unit returns to `waiting` only when a change **both** names the unit's latest placing batch and
     leaves its node, which was there before, removed. Undoing needs Draw and no purchase grant.
   - A node removed any other way leaves the unit `placed`: fitting a spare ends its node.
   - **Reviving the node of a `placed` unit** in its own design is allowed, and changes nothing: that is
     undoing a fit.
   - **Reviving the node of a `waiting` unit** is a redo. It passes only if this was the unit's latest node
     and the caller holds Receive or Edit; the unit becomes `placed` again and keeps the redo's batch as
     its latest. If the unit has since been claimed, sent or placed elsewhere, the change is refused.
   - Putting a unit back by hand needs Edit and a reason, goes on the chain, is refused while its node is
     still in the design, and is offered only to someone who can read that design.
   - A slip cannot be corrected while a unit on it is claimed, sent or placed.
   - Someone with Draw can still type a spare by hand, as today. This keeps an honest record straight; it
     does not stop a person from recording stock that is not there.
5. **Sending to Unsorted uses the same claim.** Someone who can read the design but not draw sends units to
   its Unsorted. The unit is `sent` and keeps the entry's id. Sending hands the choice to whoever holds
   Draw there.
   - Sorting such an entry **claims it first**: one person, a fresh node id, 15 minutes. The sorter needs
     Draw and no purchase grant. The design change that adds the node marks the entry sorted and the unit
     placed, all in its own transaction, under the rules of 7.3.
   - The older route that marks an entry sorted in a second request, with a node id the browser states,
     **refuses an entry that carries a unit**. It stays as it is for every other entry.
   - Undoing the sort returns the unit to `waiting` on the purchase, not to Unsorted. The sorter's redo is
     then refused unless they hold Receive or Edit.
   - Discarding the entry returns the unit to `waiting` in the same transaction, and is refused while
     someone else holds its claim.
   - Sending is all or none against Unsorted's caps, and carries only part, model and serial.
   - Someone who cannot open the design leaves the units waiting on the purchase.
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
   needs: no DELETE anywhere, no UPDATE on grants. Row-level security is forced for the table's
   owner too. Foreign keys and unique checks ignore row-level security, so every one of them includes the
   organisation: without it, an insert could tell one organisation that another holds an id.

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
- Two phones sending the same slip make one.
- Each of these leaves one unit with at most one spare, and never a lost unit: two people placing; two
  people sorting one entry; a stalled write that arrives after its claim lapsed, with and without naming
  the claim; undo then redo; undo, placed elsewhere, then redo; a change that names the placing batch and
  keeps the node; a change that removes the node without naming it; fit, then undo the fit; a whole-design
  save that adds or revives the node; access ended between the claim and the write; a retry of a stored
  change.
- A made-up node id never marks a unit placed.
- A receiver filling their totals is answered the same with and without order files, and an order file can
  still be added after.
- A person added by a lead after the team's purchase act has no Purchases access.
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

Second round, 2026-12-25, by the director's reviewer at 4e5dc0d3: not passed. Answered above:

| Finding | Changed |
|---|---|
| 1: the Unsorted route had no claim | 7.5 |
| 2: `reverses` proves nothing | 7.4 |
| 3: one shared total showed the weight of order files | 4.3 |
| 4: a lead could still hand out Receive | 2.3 |
| 5: suspension by an operator could not be built as listed; what an empty row blocks | 2.5, 2.3 |
| 6: access not checked again, late writes, whole-design saves, lock order | 7.3 |
| Minor | 1.2, 1.5, 1.6, 2.1, 3.7, 4.3, 9.4 |

The point about foreign keys and unique checks is from PostgreSQL's documentation, "Row Security Policies"
(read 2026-12-25 by the reviewer).

Open: the director's third round. Then the owner's acceptance.
