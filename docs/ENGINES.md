# Engines

An engine is what Fathom knows about one vendor's configs: for each platform, the dictionary that
says which lines bind to which fields and which values are secrets the redaction gate destroys.
ADR-0044 says what an engine is and the four rules it keeps; this page says how to make one, sign
it, install it and look after it. Part one of ADR-0044 Phase 5 is built (migration `0170`,
`crates/fathom-server/src/engine_pack.rs` and `engines.rs`; card `research-engines-pastes`, approved
2026-12-11).

**Installing an engine changes what the redaction gate knows.** The browser's gate is handed the
enabled engines' dictionaries by the server, so what it destroys in a paste is what an operator
installed. The core floor (shape detection in `redact.rs`) applies to every paste whatever is
installed, and no engine can lower it.

## Before you install one: know who signed it

Installing an engine signed by a stranger is not made safe by anything on this page. An engine is
data the gate trusts to *name* secrets. A dictionary that leaves one keyword out on purpose is caught
only by the core floor; nothing Fathom checks can tell a deliberate omission from an honest one.
The answer is ADR-0044 Rule 3: know who signed it. That is why Admin › Engines puts the signer
first, and why a key is only "trusted" because an operator listed it.

## What a pack holds

One file. No archive format, no new dependency.

```
body    = "fathom-engine/1\n" ‖ u32_le(count) ‖ ( LP(path) ‖ LP(bytes) ) × count
bundle  = body [ ‖ "sig1" ‖ public_key(65) ‖ signature(64) ]
signed  = LP("fathom/engine/v1") ‖ LP(body)
```

`LP(x)` is `u32_le(len) ‖ x`, as everywhere else in Fathom. Paths are sorted, strictly ascending,
so one set of files has exactly one body. The files a pack may hold:

| Path | What it is |
|---|---|
| `engine.yaml` | The manifest: `engine`, `name`, `vendor`, `version` (a whole number), `platforms`, `author`, `licence` |
| `LICENSE` | The licence text |
| `dict/<platform>/<file>.yaml` | A dictionary file, one folder per platform the manifest names |

Anything else is refused: no scripts, no WebAssembly, nothing evaluated (ADR-0044 Rule 1). Every
platform and the vendor must already be in `schema/platforms.yaml`. Every dictionary is compiled at
install by the same code the tree's dictionaries go through (`fathom_ingest::hosted`), with every
gate: citations, a named reviewer, `secret_exempt` only where core allows it. A pack is at most
just under 1 MiB and 512 files.

**The signature** is ES256 (P-256, SHA-256) over `signed`, written as raw `r ‖ s` with a low `s`.
A DER signature or a high-`s` one is refused, so one signature has one encoding. The key's
fingerprint is the one Fathom shows for every key (`authority::key_fingerprint`). A pack with no
trailer is unsigned: it installs and shows as unsigned.

## The command line

`fathom-server engine` is the author's tool. It reads a checkout: `--root` is the directory
holding `corpus/` and `schema/`, the current one by default.

```
fathom-server engine bundle <engine-id> <out>        # build a pack from corpus/engines/<id>
fathom-server engine keygen <private-key-file>       # make a signing key
fathom-server engine sign <private-key-file> <in> <out>
fathom-server engine sign-tree <private-key-file> <engine-id>
fathom-server engine inspect <file>                  # check a pack and say what is in it
```

- **`keygen`** writes a new file readable by its owner only and refuses to overwrite one. It prints
  the public key and its fingerprint, never the private half. Keep the file off the server and out
  of every repository.
- **`sign`** signs a built pack (an existing signature is replaced).
- **`sign-tree`** writes `corpus/engines/<id>/signature`, the public key and signature in hex, so the
  image's engine ships signed. Re-run it after any change to that engine's dictionaries:
  `crates/fathom-server/tests/engines.rs` fails the build when a committed signature no longer
  verifies, so a stale one never ships.
- **`inspect`** runs every check the server runs and prints the engine, version, signer and what
  each platform names as secret.

This is ADR-0044's `command://` route: a cron job runs `git pull && fathom-server engine bundle …`
and the operator installs the file. The server never dials out to a forge.

## Admin › Engines

The console's Engines tab (operators only). It lists every engine with its version, who signed it,
its state and, per platform, how many secret shapes its dictionary names. A platform whose
dictionary names none says so in words.

**Trust**, as approved on card `research-engines-pastes` (A):

- **Signed by a trusted author:** the author's name from your list.
- **Unvouched:** signed, but by a key not on your list. The fingerprint is shown so you can ask the
  author for theirs and compare.
- **Unsigned:** no signature at all.

Unvouched and unsigned engines still install; trust is a label, not a lock (ADR-0044 Rule 3). The
list of trusted author keys is below the engines: add one by name and public key (hex), or remove
one. A new install lists the keys in `corpus/engines/trusted-authors.yaml`; you can remove
any of them, and a newer image never puts one back.

**Install** takes a pack file. It is refused, with the reason in words, when:

- the pack fails any check above, or a signature on it does not verify;
- the same engine and version was installed here before with other bytes, removed or not, and
  whatever is ticked: the server keeps every version's digest, so the same version means the
  same thing everywhere, Downgrade included;
- its version is older than the highest this server has had, unless **Downgrade** is ticked. This
  is the rollback fence: an attacker who can hand you an old, genuinely signed pack can otherwise
  put back a dictionary that missed a secret (TUF specification 1.0.37, dated 2026-10-08, "Goals to protect
  against specific attacks", Rollback attacks, read 2026-12-11 at github.com/theupdateframework/specification);
- the last version installed under that id was signed, removed or not, and this one is signed by
  a different key, or not signed, unless **Different signer** is ticked. Trust never drops without
  the operator saying so, and Remove then install is held to the same tick;
- a platform's dictionary names fewer secret shapes than any version this server has had under
  that id (removed ones included), or than the one the image ships. "Fewer" is decided by the
  pack's own matcher, not by comparing names: every statement each of those secrets describes is
  run through the new dictionary, in every way it could tell two apart, and each must land on a
  `secret:` entry with the same label at the same position. A pack that names a secret and never
  matches it (a narrowed `where:`, or a more specific entry with no `secret:` laid over it) is
  refused. **No tick overrides this.** The gate may only grow.
- a path word or `where:` token is not one plain word (no spaces, commas, `=` or `|`), or a
  `where:` names one capture twice, so every secret the server records reads back exactly.

`versions:` on an entry is read for presence only and never by the matcher, so it cannot narrow a
secret.

**Enable, Disable, Remove.** A disabled engine stays installed and is not handed to the gate.
Enable is held to the secrets rule again, against what the image ships now, so an engine installed
before an image grew its dictionary cannot be turned back on short. A removed one keeps its row
(highest version, every version's digest, its last signer, every secret shape it ever named,
history) so every fence still holds if it comes back.

**The redaction floor.** Turning an engine off or removing it never takes a secret out of the gate
that Fathom shipped with: for any platform no enabled engine serves, the server hands the browser
the image's own dictionary for it, if that dictionary names a secret. Serving checks the rule once
more: an enabled engine's dictionary that names fewer secrets than the image ships, or than its id
has named, is not served, the shipped one guards that platform instead, and the page says so on
the engine's row. The page lists those
platforms under "Still guarded". **Export** gives the installed pack back byte for byte, signature intact.

Every act, the image's included, is a sealed site chain entry naming the engine, its version and
its signer's fingerprint (`engine_installed`, `engine_set`, `engine_author_key_set`), written in
the same transaction as the row; the page shows that history. Each row is sealed under the site
row key, and a row whose seal does not verify is not served.

**Redaction-unproven is refused** (ADR-0044 Rule 2). A paste read as a platform whose loaded
dictionary names no secret is refused by the gate before anything is stored
(`ERR_REDACTION_UNPROVEN`), with the ADR's sentence: "this platform's engine declares no secrets;
a config cannot be accepted until it does." Hand entry is unaffected. Every dictionary the image
ships names its secrets (`every_shipped_platform_names_a_secret`), so the refusal falls on an
installed engine that names none; Admin › Engines lists those platforms. The server asks the same
rule (`Dictionary::redaction_unproven`) of every capture a change or a save writes, against the
dictionaries that design is served, and refuses the write. A line from the EOS, TP-Link, UniFi or `ip`
engines in a note (`OP_REDACT_TEXT`), or inside a paste read as another platform, is destroyed
by the rules their readers share with the set-form gates; a test drives every secret they name
through every gate.

## Pinned per design

ADR-0044 Rule 4's second half: installing a newer engine never quietly changes what an existing
design means. Every version installed is kept (`engine_versions`, migration 0171), and a design
reads with the version its first paste read with (`design_engine_pins`, 0172). Until then it follows
the newest.

- **A pin never holds back redaction.** A paste is read and redacted with one dictionary (the gate
  and the binder read the same match, `fathom_ingest::ingest`), so the pinned version is the gate too.
  It is served only while it destroys every secret any version of its engine has named and every
  secret the image ships, the same check serving holds every dictionary to. Otherwise the design is
  served the newest version, the paste card says so, and that paste moves the pin.
- **An open tab keeps up.** Each page of what a design is served carries a stamp (SHA-256 over the
  dictionaries' canonical bytes). Before each paste the tab asks for the stamp alone
  (`GET …/designs/{d}/engines/stamp`) and loads the dictionaries again when it differs. If the server
  still refuses the version a paste read with (409: a newer one raised the floor in between), the tab
  loads what is served and reads the paste again before anything is kept.
- **Kept bytes are checked.** A kept version is served only when its SHA-256 is the one the sealed
  `engines` row names for that version, it passes every check again, it reads the same platforms as
  the version in use, and it is older than it (an operator who goes back to an older version takes
  every design with them).
- **A Steward moves a design.** Search › Reading engines lists each engine's version for the design,
  who set it and when, and, for a design on an older version, what the newest reads that it does
  not and the other way round (by statement, compared dictionary to dictionary: raw configs are not
  kept to read again). Only a Steward presses **Read with version N**. Anyone who can draw sets a
  pin by pasting.
- **Every pin change** is an organisation chain entry (`design_engine_pinned`: the design, the
  engine, the version, the one before and why: `read`, `followed` or `chosen`).
- **Remove and Turn off are still allowed** with designs pinned. Admin › Engines shows "Pinned by N
  designs" on the row, with any older versions they keep; those designs then read with what is
  served. The operator sees counts only, never which designs.

## The image's engines

The image carries one engine per vendor, built from `corpus/engines/<id>/engine.yaml` and
`corpus/dict/` on every start. One this server has never had is installed as `image`. One the image
installed is kept in step with a newer image under the install rule with no ticks: never
backwards, never to new contents under a version number already used, never to another signer,
and never to fewer secrets. One it cannot take is kept, and the start log says why. One an operator installed, upgraded
or removed is never touched. **Bump an engine's `version` whenever its dictionaries change.**

Fathom's own signing key does not exist yet. Until the owner makes it on their own machine
(`keygen`), adds its public half to `trusted-authors.yaml` and runs `sign-tree` for each engine,
the image's engines install unsigned.

## Not built yet

- **An engine carries the capture it was written against** (ADR-0044 §4): not checked.
- **The catalogue and teaching corpus** are still read from the tree (ADR-0044 Phase 6).
- **Fetch from a URL**: deferred by the ADR until the server has an HTTP client for another reason.
