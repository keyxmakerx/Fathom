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
   supplier and a PO later. At most 200 of these may wait at once, and 20 from
   one person.
3. A slip is never treated as the whole order. **Owed is worked out** as ordered minus received, never
   stored. A slip's own back-order count is kept as printed, and a mismatch is shown.
4. **What the database can read without a key:** ids, which record belongs to which, versions, who and
   when, whether a unit is claimed, offered or has a home and the ids that names, a file's kind and
   size, whether a line has a price row, how many units arrived (each is a row), which keyed hashes are
   equal, and the whole grants table. A grant row's seal shows tampering; it hides nothing. Everything else is encrypted: names, numbers, places,
   descriptions, ordered quantities, serials, prices, file names and file bytes.
5. Duplicates are found by keyed hashes: PO number with supplier, supplier with slip number, and slip
   number alone (decision 8). Their key is derived from the tenant key under its own HKDF label, as the
   estate index's is, so rotating the purchases key later never touches them.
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
   | Correct or void a slip, until a unit on it is claimed, offered or placed | their own | no | yes |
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
     between, so an access prepared before an empty set could land after it.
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

**One rule: a unit has at most one home, and only its home may be live.** A home is one node id in one
design. Whether a unit is placed is read from the design each time. No entry, undo, redo or restore ever
switches it.

1. **What is stored** on a unit is three facts and no status word: its home, if it has one; the Unsorted
   entry it is offered to, if any; and a claim, if one is running. What the screen says is worked out:

   | Stored | The home node is | The screen says |
   |---|---|---|
   | no home, no offer | | Waiting |
   | no home, offered to an entry | | In Unsorted |
   | a home | live | Placed |
   | a home | not live | No longer in the design |

   "No longer in the design" is not "waiting". A spare that was fitted has ended its node (ADR-0076), and
   so has one that was undone. The design cannot say which, so Fathom does not guess and does not offer
   the unit again until a person says so (7.4).
2. **A claim** names the person, the design and a node id never used before, and runs 15 minutes. It sits on
   top of the other facts and changes none of them, so when it lapses the unit is exactly what it was.
   A unit with a home cannot be claimed, one unit has one running claim, and an offered unit is claimed only
   through its entry. Claiming for a design needs Draw on it and either Receive or
   Edit, or, for a unit offered to an entry in that design, Draw alone: sending it there handed the
   choice to whoever draws there.
3. **The check, in one place.** Every write to an existing design runs it, in the write's own transaction,
   under the design's lock, after the lookup that answers a retry: a change, an undo, a redo, a restore, a
   sort, a whole-design save, an AI's change and the server's own. It compares the design before and after,
   and looks only at node ids Purchases gave out for this design that were not live before and are now:
   - It is its unit's home: allowed. That is a redo, or undoing a fit.
   - It is the id of a live claim held by the caller, whose right to claim is checked again now: allowed.
     The node becomes the unit's home, the claim and the offer end, and an offered entry is marked
     sorted, all in the same transaction.
   - Anything else: **the whole write is refused**, saying which item and why. That covers a lapsed claim, a
     late write, and an id that was a home once.

   The check never reads `reverses` or what the change says about itself. A change may place many units.
   Locks are taken in one order: the design, then Unsorted entries by id, then purchases by id.
4. **Putting a unit back** is the only way a home is taken away. It is an act of its own, by someone with Edit,
   or by the person who placed it while they hold Receive, who can read that design. The server takes the
   design's lock, refuses while the home node is live, records a reason on the chain and clears the home.
   **That node id is then spent**: 7.3 refuses it for ever, whoever revives it and however.
   - The screen asks "Was it fitted, or thrown away? Then leave it as it is." After an Undo of a placing,
     the notice offers this act in one press. Until it is pressed, Redo works.
   - "Restore this version" can hold a spent id. The browser leaves those items out and lists them. If it
     does not, the server refuses the restore.
   - If the design itself is gone, someone with Edit may put its units back.
5. **Unsorted holds an offer, not the unit.** Someone who can read the design but not draw may offer units to
   its Unsorted, all or none against Unsorted's caps, with only part, model and serial.
   - An entry can act on its unit only while the unit's offer names that entry. Any other entry is stale:
     it can be discarded and touches no unit.
   - Discarding the entry ends the offer and any claim of one's own, and is refused while
     someone else's claim on the unit runs.
   - Someone with Edit may take an offer back. The entry is closed in the same transaction.
   - Sorting is a claim and a placing like any other. The older route, which marks an entry sorted in a
     second request with a node id the browser states, refuses an entry made from a unit. It stays as
     it is for every other entry.
   - Someone who cannot open the design leaves the units waiting on the purchase.
6. **A design's name can be a secret.** A line's use-at place is typed words. A link to a design, or the
   name of the design a unit went into, is shown only to someone who can read that design. Others see
   "Placed" from the home alone, and are not told when its node is gone, since that is a fact about the
   design.
7. **Copies.** Making a new design from another keeps node ids, a copied lesson included. Purchases gave an id
   out for one design, so in any other design that id is an ordinary drawing: no unit points at it and
   7.3 passes it over. The one exception is adding, not reviving, such an id in another existing design:
   refused, since no honest browser does it. A copied spare is a second drawn spare, as it is today.
8. **What this does not claim.** Someone with Draw can still type a spare by hand, and someone may put back a
   unit that was in fact fitted. The rule keeps an honest record straight. It does not catch a false one.

### 8. Two people at once

1. **A retry is one slip.** Each receive carries an id made by the phone, unique in the organisation. The same id
   with different contents is refused.
2. **Two phones, one slip.** Phones make different ids, so the slip's own number decides. The same supplier and
   slip number already recorded **anywhere in the organisation**, on a known purchase or one started from a
   slip, is refused with who recorded it and when, and offers to open it. Supplier names are compared
   without case, spaces or punctuation. Someone with Edit may record it anyway as another delivery, with a
   reason, since suppliers do reuse numbers.
3. **What a number cannot settle is asked.** The same slip number under a different supplier name, or a slip with
   no number while others were recorded that day, shows those slips and asks "Is it one of these?" before
   saving. Someone who says no wrongly makes two, so a slip can be voided by whoever recorded it, or with
   Edit, while none of its units is claimed, offered or placed.
4. Joining a slip-started purchase to a supplier works the hashes out again. A clash found then is shown and
   refused in the same way.
5. The hash check and the insert are under the organisation's list lock. Writes to a purchase take its lock and
   name the version they saw.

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
- One phone retrying makes one slip. Two phones recording the same supplier and slip number make one, at the
  same moment and on two slip-started purchases. A differently typed supplier name brings the question.
- **At every step of every sequence, a unit has at most one live node in the design it was placed in.** Written
  as a generated test: random orders of claim, lapse, place, late write, undo, redo, fit, undo the fit,
  restore a version, whole-design save, offer, sort, discard, take back, put back, and access ended. And by
  name, the ones reviews found: offered, taken back, placed, then the stale entry discarded; placed, undone,
  put back, placed again, then the first node revived by redo and by restore; a change that names the
  placing batch and keeps the node.
- No sequence loses a unit: each is always waiting, offered, or has a home.
- A delete and undo inside a copied design or lesson changes no unit.
- A lead's addition that commits between a Steward's view and signature has no Purchases access. An access
  prepared before an empty set is refused after it.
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

Open: the director's fourth round. Then the owner's acceptance.
