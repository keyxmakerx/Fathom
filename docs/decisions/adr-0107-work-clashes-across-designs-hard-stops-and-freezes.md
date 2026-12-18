# ADR-0107: Work clashes across designs, a Steward's hard stop, and change freezes

**Status:** accepted 2026-12-18. Proposed 2026-12-12; built (#470) and its look approved on the Sign-offs page (director's note, 2026-12-18). Builds sign-off r105 part 2 ("across designs and people", every pick
as recommended, answered 2026-11-03) and the two items r105 ticked for later: a Steward's hard stop
(#315) and change freezes (#316). Approved for the feature-complete push on card r169.

**Builds on:** r105 part 1 (`fathom_inventory::work`, `OP_WORK_CLASHES`), ADR-0079 (the estate
index), ADR-0084 decision 18 (what an order holds), migration 0072 (plan approval rules).

## 1. Clashes across designs (#381)

1. **The engine decides reach; the server compares it.** `fathom_inventory::open_reach` gives every
   open plan and open It's down issue the devices and ports it could touch, by the same rule
   `plan_clashes` uses inside a design. The estate index keeps it on the work's row, sealed with the
   rest (`estate::Touch`), and never answers it to a browser.
2. **The same device across designs** is one of: the same device id in the same design; the far end
   of a link between sites (ADR-0079 decision 5) that a plan's port or cable reaches; or the same
   serial number (four characters or more, with a digit). r105 "what" A holds: device level, with a
   shared port named in bold, and a device's cabled neighbours do not count.
3. **Found through keyed terms**, as search is: `reach/dev/…`, `reach/port/…` and `reach/serial/…`,
   HMAC'd with the index's term key. The `/` keeps them out of reach of the search box. One question
   opens only the rows that share a term with it, at most 2,000.
4. **Who sees what (r105 "unseen" A).** Work in a design the person may read is named in full. Work in
   one they can't is one line, "Other work you can't open is on edge-r1 then", naming only their own
   devices: no title, number, person, design or time. **It is never said through a serial number
   alone**: anyone with Draw can type a serial, and the line would tell them whether that serial
   exists in a design they can't read. A link's far end can't be probed that way, because its ids
   come from a search the person could already run. The hard stop (§2.3) keeps the same line: it
   counts only work the person may read, so work they can't open never changes its answer.
5. **Time.** Inside one design, and between designs whose sites name the same time zone (or none),
   windows compare as `work.rs` compares them. Otherwise a window with no offset can't be placed: the
   server carries no time zone database (none of its crates does, and adding one is a new dependency
   for one comparison). Two such windows clash when they come within 26 hours of each other (UTC−12
   to UTC+14), and the line says they **may** overlap. r105 "when" A: an unclear window clashes
   rather than hides. A window typed with an offset (`…T22:00-06:00`) compares exactly.
6. **One person on two things (r105 "people" A).** The Work tab marks "Sam is on W-40 then" for two
   open plans with windows assigned to the same person that overlap. An issue, or a plan with no
   window, says nothing about when someone is busy, so it is left out. Only work the viewer can read.
7. **Where it shows.** The plan panel adds other designs' work to "Also on these devices", with its
   number and site, opening it in its own design; it offers no "Let them know", since a note can't be
   left in another design. Start anyway names them in its note. The Work tab marks each row and gains
   a **Clashes** chip (r105 "also" A). `POST …/work/clashes` with `things` answers what meets an
   order's holds, for the order page (thread "Finish Orders").
8. **Not done:** "Move mine" still finds a free time inside this design only.

## 2. A Steward's hard stop (#315)

1. **A folder rule like approval's.** A Steward of a folder signs `clash_stop` on or off for it and
   the folders inside it. It is a `plan_rules` row (migration 0139, column `kind`), in the authority
   head's digest and judged at its chain position, as 0072's rule is. The default is off.
2. **The bytes are new** (`fathom/plan/stop/v1`, `plan_stop_bytes`), so a stop never verifies as an
   approval rule. 0072's rows keep their bytes and their seal state; a stop's seal state adds its
   own fields.
3. **What stops a start**, checked on the one write path beside the approval gate (a live change, a
   whole save and a design created with its first version alike): another open plan or open issue in
   its own design, read from the graph the change leaves; open work in another design whose window
   **surely** overlaps (a "may" from §1.5 still only warns); or a thing an open order holds. Only
   work in designs the person saving may read counts (§1.4): a stop that counted the rest would
   answer "is this serial in use somewhere you can't see?". The refusal names nothing. The starting
   plan's devices and serials are read from the graph the change leaves, so a design the index has
   not reached yet still meets work elsewhere; where its links land comes from the index.
4. **An emergency start lifts it.** A counting `emergency` approval over the plan as it reads now
   lets it start; it stays flagged until approved after the fact, as 0072 has it. A `before`
   approval does not lift a stop: approving a plan is not approving its clash.

## 3. Change freezes (#316)

1. **A freeze is a signed row too** (`kind` `freeze`): a start and an end instant, the zone the
   Steward set them in, and a reason. The reason passes the same check as an emergency start's
   (`valid_reason`: no hidden or reordering characters, nothing that reads like a password, by the
   redaction gate's own test), since every member reads it. It is sealed under the organisation
   content key, as an emergency start's is; the signature covers the words. A Steward ends one early
   with a signed withdrawal naming it. A freeze is at most a year and a day, and must end in the
   future.
2. **Instants, not wall times, on the server.** The browser turns the Steward's wall times into
   instants in the chosen zone (`Intl`); the server compares instants with now and needs no time zone
   database. "Holidays at every site" across zones is one freeze per zone.
3. **While a freeze is in force on a folder or any folder around it, no plan there may start**
   (to `doing` or straight to `recorded`, as the approval gate counts a start), unless it carries a
   counting emergency start.
4. **Warned ahead.** Any member sees the standing freezes. The plan panel and the Work tab mark a
   planned window that falls in one, compared in the browser in the site's zone (or the browser's
   when the site names none), so people move work before the freeze rather than at it.
