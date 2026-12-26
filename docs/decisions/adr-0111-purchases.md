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
   optional. A purchase also has an order date, a due date, the supplier's order number and a reference;
   a line, the supplier's own line number and a condition (new, refurbished or used); a slip, when it was
   shipped and received, and the carrier. Each may be empty, and a receiver sees them all.
   **A purchase can start from a slip**, and a receiver may start one that way: the slip's own
   lines and the supplier's name as typed, with no PO number or price. Someone with Edit joins it to a
   supplier and a PO later. At most 200 of these may wait at once, and 20
   from one person. One that is voided, or whose slips are all voided, stops counting only 24 hours
   after the last void. Without Edit, one person may start 60 of these in 24 hours.
3. A slip is never treated as the whole order. **Owed is worked out** as ordered minus received, never
   stored. A slip's own back-order count is kept as printed, and a mismatch is shown.
   A receiver may record an item that was not ordered, as part of a slip: a line with no quantity
   ordered and no price. A price sent with it is refused, and only Edit prices it.
4. **What the database can read without a key:** ids, which record belongs to which, versions, who and
   when (so whether a thing is closed, voided, corrected away or deleted), every node id given out and for
   which design, a file's kind and size, the kind it was added as, whether it was later given a slip's name and
   whether someone without Edit added it, whether a line has a price row, how many units arrived (each is a row) and each one's place on its
   slip, a unit's home, claim and Unsorted entry, which entries were made from a unit, whether a slip
   started a purchase, each phone's receive id and a keyed digest of what it sent, how many writes each
   purchases key has made, which keyed hashes are equal, and the whole grants table.
   A grant row's seal shows tampering; it hides nothing. Everything else is encrypted: names, numbers,
   places, descriptions, typed dates, conditions, carriers, ordered quantities, serials, prices, reasons,
   file names and file bytes.
   An amount is padded to one length before it is sealed, so its length says nothing.
5. Duplicates are found by keyed hashes of single facts: a supplier's name (on a supplier, or as typed on a
   slip-started purchase), a PO number and a slip number. Each is put in one form first: Unicode NFKC, one
   case, letters and digits only, so "PS-104" and "ps 104" are equal. A slip's hash does not mix in its
   supplier, so renaming a supplier changes one row. The key is derived from the tenant key under its own
   HKDF label, as the estate index's is, so rotating the purchases key later never touches them.
6. **Its own key.** Purchases are sealed under a purchases key for each organisation, wrapped under the
   tenant key as the organisation content key is. They do not share the content key, which also seals the
   audit chain and so can never be re-encrypted. Rows record the key's epoch and a revision, both bound
   in, and each write under the key is counted as the other keys count theirs. Price history is kept in
   ordinary rows and not on the chain, so every row under this key can be sealed again and an old epoch
   can one day be retired. **Rotating this key is not built.**
7. Caps, all checked under a lock: 500 lines and 200 slips to a purchase, 1,000 units to a slip. A slip
   keeps at most 2,000 unit rows, those corrected away included. Without Edit, one person may make 10,000
   unit rows in 24 hours, by recording and correcting together.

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
   | Correct a slip's units, until one is claimed, offered or has a home; correct its number at any time | their own | no | yes |
   | Void a slip, until a unit on it has a home (8.5) | their own | no | yes |
   | Create or change a purchase, a price, a supplier, a PO file | no | no | yes |
   | Delete a file for good, close or void a purchase | no | no | yes |
   | Place a unit, with Draw on the design; send it to a design's Unsorted, with Read there | yes | no | yes |
   | Put a unit back to waiting, with a reason (7.4) | units they placed | no | yes |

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
     without a Steward (ADR-0081 decision 4). So a team's purchase act carries, **inside its signed
     bytes, the ids of the membership acts it covers**: the ones the Steward was shown. A membership
     counts for Purchases only if its act is on that list or was signed by a Steward. Someone a lead adds
     later, or removes and adds again, has a new act that is on no list. They have the team's folders and
     not Purchases, and the team's page says so beside their name.
   - **Signing locks first, then compares.** Storing a purchase act takes the lock on the authority head's
     row before it reads the state and compares the epoch. Comparing first would let another act commit in
     between, so an access prepared before an empty set could land after it. **Every act that moves the head
     takes the same order: the head, then the organisation's chain.** Older acts took the chain first and
     could deadlock with this one; the separate change that puts them in order must be on main before 2b.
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
   to the person typing. A picture a receiver adds is named by the server ("Slip photo 2"), and
   a file moved to `slip` that the server had named "Order file 2" is given a slip's name. A price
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
   `slip`, 50 `slip_priced`) and its own total for the organisation (2 GB, 2 GB and 1 GB, fixed for
   now), checked under the organisation's list lock. No total is shared between kinds, so a receiver
   who uploads until refused learns nothing about order files and cannot stop a PO being filed. They can
   learn roughly how many priced slip photos there are; that is accepted. One person may add 500 MB in a
   day without Edit.
   **Receivers add pictures only.** A PDF comes from someone with Edit, so a receiver cannot leave one
   for them to open.
4. **Delete for good** empties the bytes, keeps who and when, and says that backups made before still
   hold it for as long as they are kept, off-site copies Fathom does not delete included. A deleted file
   is not listed to someone with Receive alone; Read and Edit still see who deleted it and when.
5. No password is needed to open a file in Fathom: access is the grant. Whoever has the running server
   and its key file can read them, as with everything the server seals. The screen and the docs do not
   say otherwise (CLAUDE.md rule 5).
6. A file's name ends in the extension of the type the server found in it (`.pdf`, `.jpg`, `.png`,
   `.gif` or `.webp`), in place of any other the uploader typed.

### 5. Text

1. Pasted text goes through the redaction gate in the browser before it is sent. Typed text does not: the
   server refuses it when it reads as a credential, as orders do, but by then it has travelled to the
   server. Nothing refused is stored, echoed or logged.
2. PO numbers, part numbers and serials must not trip the gate. The build tests it with made-up values
   at the lengths and shapes suppliers use, and tests that a real-length password
   beside the words people write with it does. **A bare password in a short field does not trip it**, nor
   does a bare licence key, and the gate is not changed here to pretend otherwise. The short fields are
   the PO number, supplier order, reference, line number, part number, slip number, carrier and serial.
   One word of letters and digits with nothing beside it is what an ordinary order number or serial looks
   like too, so refusing it would refuse those. Anyone with a Purchases grant can read these fields.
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

**One rule: a unit has at most one home, and only its home may be live.** A home is one node id in one
design. Whether a unit is placed is read from the design each time. No entry, undo, redo or restore ever
switches it.

1. **What is stored.** Two things, and no status word:
   - **Every node id Purchases ever gave out**, in a table that is only added to: the id, its design, its unit,
     who asked and when. **The server makes the id.** It is unique in the organisation, and the row is
     never changed or removed, so an id that has had its turn is still known.
   - On the unit: its home (one of those ids), the Unsorted entry it is offered to, and its running claim
     (one of those ids and an end time). Any of the three may be empty.

   | Stored | The home node is | The screen says |
   |---|---|---|
   | no home, no offer | | Waiting |
   | no home, offered to an entry | | In Unsorted |
   | a home | live | Placed |
   | a home | not live | No longer in the design |

   "No longer in the design" is not "waiting". A spare that was fitted has ended its node (ADR-0076), and
   so has one that was undone. The design cannot say which, so Fathom does not guess and does not offer
   the unit again until a person says so (7.4).

   Lists say "Placed" from the home alone and open no design. Opening a slip reads whether the node is live,
   for at most 10 designs the reader can open; the rest are read on a press.
2. **A claim** is a person, a design and a new id from the server, and runs 15 minutes. It changes neither the
   home nor the offer, so when it lapses the unit is exactly what it was. A unit with a home, on a voided slip
   or purchase, or corrected away, cannot be claimed or offered; one unit has one running claim; and an offered unit is claimed only
   through its entry. Claiming for a design needs Draw on it and either Receive or Edit, or, for a unit
   offered to an entry in that design, Draw alone: sending it there handed the choice to whoever draws there.
   A claim is for a stock item or a chassis; a placed device's home is its chassis. One person may make
   10,000 claims in 24 hours, released and lapsed ones included, since every id given out is kept.
3. **The check, in one place.** Every write to an existing design runs it, in the write's own transaction,
   under the design's lock, after the lookup that answers a retry: a change, an undo, a redo, a restore, a
   sort, a whole-design save, an AI's change and the server's own. It compares the design before and after,
   takes the node ids that were not live before and are now, and any that are new to the design even if
   they arrive already ended, and looks each up among the ids given out
   **anywhere in the organisation**. One that was never given out is an ordinary node. For the rest:
   - It is its unit's home, in this design: allowed. That is a redo, or undoing a fit.
   - It is the id of a running claim on its unit, for this design, held by the caller, whose right to claim is
     checked again now: allowed. The node becomes the unit's home, the claim and the offer end, and an
     offered entry is marked sorted, all in the same transaction.
   - It was given out for another design, and this design already held it as an ended node: allowed, as the
     ordinary drawing of a copy (7.7).
   - Anything else: **the whole write is refused**, saying which item and why. That covers a lapsed claim, a
     late write, and an id that was a home once.

   The check never reads `reverses` or what the change says about itself. A change may place many units.
   **It decides only on what it reads after taking the purchase locks**: the first lookup says which purchases
   to lock, then the units, claims and the clock are read again. Under Read Committed an earlier read can be
   out of date by then, and a lapsed claim may have been given to someone else.

   One lock order for everything here: the authority head (signing only), the design, Unsorted entries by id,
   the purchase list, purchases by id, and the organisation's chain last.
4. **Putting a unit back** is the only way a home is taken away. It is an act of its own, by someone with Edit,
   or by the person who placed it while they hold Receive, who can read that design. The server takes the
   design's lock, refuses while the home node is live, records a reason and clears the home.
   The reason is not on the chain, because typed text could name a supplier (6). It is sealed under the
   purchases key, and the chain holds a keyed digest of it. The same is true of the "record another
   delivery" reason of 8.2, which also covers a corrected number and a join (8.4), Edit only.
   **That node id is then spent.** It is in the table and is neither a home nor a running claim, so 7.3
   refuses it in its unit's own design for ever, whoever revives it and however. A copy may hold it (7.7).
   - The screen asks "Was it fitted, or thrown away? Then leave it as it is." After an Undo of a placing,
     the notice offers this act in one press. Until it is pressed, Redo works.
   - An undo, a redo or "Restore this version" can hold a spent id among other things. A refusal names every
     such item. A change that only adds or brings back things is sent again, once, without them and what is
     tied to them, and the browser lists what it left out, so one spent id does not block the others. A change
     that also removes or alters something is not sent again: nothing in it says which removal goes with which
     arrival. The person is told that nothing was changed. "Restore this version" always may remove, so it
     asks first: restore the rest, or cancel. A second refusal drops the change. A whole-design save (the
     older mode) is not sent again, and says what was refused.
   - Fathom has no way to delete a design today. If one comes, a design that can still be brought back goes on
     holding its units.
5. **Unsorted holds an offer, not the unit.** Someone who can read the design but not draw may offer units to
   its Unsorted, all or none against Unsorted's caps, with only part, model and serial.
   - An entry can act on its unit only while the unit's offer names that entry. Any other entry is stale:
     it can be discarded and touches no unit.
   - Discarding the entry ends the offer and any claim of one's own, and is refused while
     someone else's claim on the unit runs.
   - Someone with Edit may take an offer back. The entry is closed in the same transaction.
   - Sorting is a claim and a placing like any other. **The older sorting route never lists an entry made from a
     unit**, and answers "not there" for one. That route saves a spare under the browser's own id and marks
     the entry afterwards, so refusing only the mark would leave the spare. A tab opened before the upgrade
     therefore never sees one. The route stays as it is for every other entry.
   - Someone who cannot open the design leaves the units waiting on the purchase.
6. **A design's name can be a secret.** A line's use-at place is typed words. A link to a design, or the
   name of the design a unit went into, is shown only to someone who can read that design. Others see
   "Placed" from the home alone, and are not told when its node is gone, since that is a fact about the
   design.
7. **Copies.** Making a new design from another keeps node ids, a copied lesson included. An id is given out for
   one design, so in a copy it is an ordinary drawing: no unit points at it, and ending and reviving it there
   changes no unit. A new design is not checked. Adding such an id to an existing design that never held it
   is refused, live or already ended, since no honest browser does it. A copied spare is a second drawn spare, as it is today.
8. **What this does not claim.** Someone with Draw can still type a spare by hand, and someone may put back a
   unit that was in fact fitted. The rule keeps an honest record straight. It does not catch a false one.

9. **A spare already drawn as on order.** When a unit is placed in a design that has a matching part on order or
   in transit, the screen asks whether it is that one. If so, the same change ends the drawn item and
   places the unit with its place and note carried over. One Undo reverses both. Otherwise arrival would
   leave two.

### 8. Two people at once

1. **A retry is one slip.** Each receive carries an id made by the phone, unique in the organisation. The
   same id with different contents is refused.
2. **Two phones, one slip.** Phones make different ids, so the slip's own number decides. The same supplier and
   slip number already recorded **anywhere in the organisation**, on a known purchase or one started from a
   slip, is refused with who recorded it and when, and offers to open it. Both are compared in the form of
   1.5. Someone with Edit may record it anyway as another delivery, with a reason, since suppliers do reuse
   numbers.
3. **What a number cannot settle is asked**: "Is it one of these?" It is asked when the same slip number exists
   under a different supplier name, and when this slip or one from the last 24 hours has no number. The
   newest 20 are shown. The save names the slips the person was shown. The server works the list out again
   **under the list lock**, and if it holds one they were not shown, nothing is saved and the question comes
   back. Someone who answers wrongly makes two, and voids one.
4. **One check, wherever these facts change.** Recording a slip, correcting its number, joining a purchase to a
   supplier, and naming or renaming a supplier all take the list lock, work the hashes out again and run it.
   A clash found then is shown and refused in the same way. Writes to a purchase also take its own lock and
   name the version they saw.
5. **Voiding and closing.** A slip or a purchase cannot be voided while any of its units has a home, live or
   not: a fitted part was received, whatever the design shows now. Voiding ends its units' offers and claims in
   the same transaction, closing their Unsorted entries, and a voided slip no longer counts as a duplicate.
   **Closing is different: it is how a finished purchase ends, so homes do not block it.** It stops new
   lines and slips, touches no unit, and can be undone by someone with Edit. Units still waiting can still
   be placed.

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
   needs: no DELETE anywhere, no UPDATE on grants or on the node ids given out.
   Row-level security is forced for the table's owner too. Foreign keys and unique checks ignore row-level
   security, so every one of them includes the organisation: without it, an insert could tell one
   organisation that another holds an id.

## Migrations

0320 the purchases key, suppliers, purchases, lines and prices. 0321 slips, units and the node ids
given out. 0322 files. 0323 grants. 0324 entry types. The authority head's digest gains the grants table:
with no rows the digest is what it was. 0323 uses a tenant-only policy, as 0071 does: a policy that hid rows
from the operator's own path would make the digest disagree and lock the organisation out.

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
- One phone retrying makes one slip. Two phones recording the same supplier and slip number make one, at the
  same moment and on two slip-started purchases, with the number typed as "PS-104" and "ps 104". A
  differently typed supplier name brings the question, and brings it again if a slip lands between the
  question and the save.
- A rename, a join and a corrected number each find a clash.
- **At every step of every sequence, a unit has at most one live node in the design it was placed in.** Written
  as a generated test: random orders of claim, lapse, place, late write, undo, redo, fit, undo the fit,
  restore a version, whole-design save, offer, sort, discard, take back, put back, void, and access ended.
  And by name, the ones reviews found: claimed, lapsed, claimed again and placed, then the first claim's write
  arriving late; a claim that lapses and is given to someone else while a write waits for the purchase lock;
  offered, taken back, placed, then the stale entry discarded; placed, undone,
  put back, placed again, then the first node revived by redo and by restore; a change that names the
  placing batch and keeps the node.
- No sequence loses a unit: each is always waiting, offered, or has a home.
- The older sorting route never returns an entry made from a unit, and cannot mark one.
- A slip with a fitted unit cannot be voided. A voided slip's units cannot be claimed or offered.
- An undo holding one spent id and one good one restores the good one and names the other.
- A Steward's signature and any other act that moves the head, at the same moment, both finish.
- A delete and undo inside a copied design or lesson changes no unit.
- A lead's addition that commits between a Steward's view and signature has no Purchases access. An access
  prepared before an empty set is refused after it.
- A made-up node id never marks a unit placed.
- A receiver filling their totals is answered the same with and without order files, and an order file can
  still be added after.
- A person added by a lead after the team's purchase act has no Purchases access.
- A file moved to another purchase, or relabelled in the database, does not open.

The nine tests the last design review named, all of which step 2b carries:

1. An id given out for another design, added already ended and then revived, is refused.
2. Edits in a copy change no unit, and "came from" answers only for the home's design and node.
3. Units of a voided purchase, or corrected away, cannot be claimed or offered.
4. A void and a placing at the same moment never leave a voided slip with a home.
5. After a put back, a partial undo or redo never removes an item whose replacement was refused (7.9, and
   fitting). A node left out takes its edges with it.
6. With more than 20 possible duplicates, naming the newest 20 saves.
7. A claim that lapses while its write waits for a lock is refused. The time is PostgreSQL's
   `clock_timestamp()`: `now()` is when the transaction began (PostgreSQL documentation 9.9.5, read
   2026-12-25 by the reviewer).
8. What someone with only Draw is told by a claim or a refusal holds no supplier, PO, slip number or price.
9. A slip or PO number of punctuation only counts as no number.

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

Third round, 2026-12-25, by the director's reviewer at 2a8164d7: not passed. Findings 1, 2 and 4 were one
class, a unit's state being switched by several acts, so the state is no longer stored.

| Finding | Changed |
|---|---|
| 1: a stale Unsorted entry freed a placed unit | 7, one rule; 7.5 |
| 2: an old node id revived by redo or restore | 7.3, 7.4: a put-back id is spent |
| 3: the epoch was compared before the lock | 2.3: covered acts are signed in, and the head is locked first |
| 4: two phones made two purchases from one slip | 1.5, 8 |
| Minor | 7.2 (a sorter needs Draw), 7.7 (copies), 1.2 (a share of the cap) |

Round one's 7.1 to 7.5 and round two's 7.3 to 7.5 were replaced by this rule.

Fourth round, 2026-12-25, by the director's reviewer on the copy after the third: not passed. The home rule,
the signed act ids and the before-and-after comparison held. Ids that had had their turn were stored nowhere.

| Finding | Changed |
|---|---|
| 1: spent and lapsed ids were not stored | 7.1, 7.3: an append-only table, ids made by the server, looked up across the organisation |
| 2: the older Unsorted route saves before it marks | 7.5: it never lists a unit's entry |
| 3: voiding and closing | 8.5, 7.2, 2.1 |
| 4: slip numbers not put in one form; the question was not locked | 1.5, 8.3 |
| Minor | 7.3 (read after the locks), 2.3 (one lock order), 7.4 (undo and redo), 1.5 and 8.4 (one check), 7.1 (reads are bounded), 7.9 (on order) |

Fifth round, 2026-12-25: passed, with the nine tests above and two corrections, both made (7.3 and 7.7 on ids
that arrive already ended, 7.4 on "for ever").

Open: the owner's acceptance.
