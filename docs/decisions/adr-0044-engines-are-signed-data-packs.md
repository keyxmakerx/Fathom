# ADR-0044 — Engines are signed data packs: loaded by the operator, hosted anywhere, never code

**Status:** Accepted, 2026-09-12
**Owner direction**, stated twice: 2026-08-28, *"proxmox would probably need to be an engine"* (the
sentence behind ADR-0037 §5's open question), and 2026-09-12, *"the engines are separate, or they
should be — basically plugins that can be hosted via git. People should be able to pull from repos,
download/upload directly."*
**Amends:** OPEN-QUESTIONS B10, E1–E4, D1, D8, A3, C1 — each entry records the consequence.

---

## 1. What an engine is

**An engine is everything Fathom knows about one vendor or platform, as data.** One pack:

| Part | What it holds | Exists today |
|---|---|---|
| `engine.yaml` | vendor, platforms, pinned release per family, version, author, signature | no — new |
| `dict/` | the statement dictionary: **parser and redaction in one table** | yes — `corpus/dict/<platform>/` |
| `catalogue/` | equipment: model → ports, positions, numbering, U-height, PSU inlets | no — the format is a Phase 3 dependency |
| `commands/` `concepts/` `explainers/` `rules/` | the teaching corpus | yes — `corpus/` |
| `LICENSE` | the pack's own licence | yes — `corpus/LICENSE`, CC BY-SA 4.0 |

**This is not a new idea imposed on the code; it is what the code already is.** `crates/fathom-ingest/
src/dict.rs` opens with *"The statement dictionary — corpus data, not code"* and reads it from files.
The lexer and binder are generic and dictionary-driven; a new vendor is a new dictionary, not new
Rust. The corpus already carries a separate licence from the code, so the licence boundary already
matches the engine boundary. This record names the boundary and adds four rules to it.

## 2. The four rules

### Rule 1 — Data only. Never code.

An engine contains no executable content: no WebAssembly, no scripts, no expressions evaluated at
load. It is parsed by the same deliberate YAML subset the schema uses (`parse_profile` under
`Profile::Corpus`), which *"is not a general YAML implementation and must never become one."*

This is the whole of the security argument and it is not negotiable. Loading code from a repository
someone else controls is the supply-chain attack this project's dependency posture exists to
prevent — the August 2026 registry attack was exactly that shape. If a vendor needs logic the data
format cannot express, that logic is a contribution to the core, argued through the dependency gate
like everything else. **The dependency ceiling (A3) is therefore untouched by any number of engines.**

### Rule 2 — An engine cannot weaken the redaction gate.

The dictionary is what makes a keyword redactable. So an engine with a thin dictionary is an engine
whose platform leaks — and this is not hypothetical: the register's own correction notes that **nine
of ten** declared platforms carry no secret labels at all, and OPNsense's declares none.

Two fences, one existing and one new:

- **The core floor stays in Rust.** `redact.rs`'s `DetectorSet` — shape-based detection of masked
  values and the like — is engine-independent and applies to every paste regardless of which engines
  are installed. No engine can lower it.
- **A platform whose dictionary carries no secret labels is *redaction-unproven*, and the paste
  sheet refuses configs for it.** Not a warning — a refusal, with the sentence *"this platform's
  engine declares no secrets; a config cannot be accepted until it does."* This turns the silent
  weakness the register found into a loud one. Hand-entered inventory for that platform is unaffected.

The browser-side gate (the WASM build) receives the enabled engines' dictionaries from the server, so
what it redacts depends on what the operator installed. That is a consequence to state, not a flaw.

### Rule 3 — Signed by its author; reviewed per item.

Every engine carries an author signature over the pack. **Unsigned engines load and are shown as
unvouched.** Signature is authorship, not review: each teaching item carries its own `reviewed_by`
(invariant 10), and until a named person is in it the item shows with an ***unreviewed*** label that
clears per item, never per pack. The owner answered on 2026-09-12: the 330 Juniper items ship exactly
this way.

The signature primitive is the one already settled for the admin model — ES256, `p256` — so this
adds no crate. Verification happens at install and at every load.

### Rule 4 — Installed by an operator, recorded in the sealed chain, pinned per design.

Only an operator installs, enables, disables or removes an engine — it is a machine-side act, so it
belongs to the operator custody of ADR-0044's sibling, the admin design. Every such act is a sealed
chain entry naming the engine, its version and its signature fingerprint.

**A design records the engine versions it was drawn against.** Installing a newer engine never
silently changes what an existing design means; it is offered, per design, as an upgrade with a
diff. This is C4's provenance principle applied to knowledge rather than to facts.

## 3. Where engines live, and how they arrive

**In the database**, as a signed bundle, because the container's filesystem is read-only. One table
plus the chain entries above. **On the wire, an engine is one file** — the whole pack serialised into
a single bundle — so that arriving needs no archive decoder and no new crate.

Three ways in, matching ADR-0043's provider shapes so operators learn one pattern:

- **Upload** — the operator hands the bundle to the admin page. This is the v1 path.
- **`command://`** — an operator script produces the bundle; this is how *git* works without Fathom
  carrying git: `git pull && fathom-engine bundle` in a cron job, and the server never dials out.
- **Fetch from a URL** — deferred until the server has an HTTP client justified for some other
  reason. The admin page may fetch a raw bundle URL browser-side where the source permits it.

**Out is symmetric:** an installed engine exports byte-identical, signature intact, so it can be
shared onward. Repositories on any forge — GitHub, Forgejo, GitLab, a bare git server — are the
human-facing source of truth; the bundle is what moves.

**The Juniper engine is the first published engine**, and it ships pre-installed in the image as a
first-run convenience — byte-identical to the published bundle, signed the same way, upgradeable the
same way. Separation is a property of the format, not of whether the image is empty.

## 4. What this changes in decisions already recorded

- **B10 (who funds the content)** — mitigated. The owner funds the Juniper engine and not every
  vendor's; engines are contributable by anyone who has the equipment.
- **E1 (which vendors next)** — becomes *which engines exist*. Owner's kit first.
- **E2 (vouching)** — becomes per-item `reviewed_by` inside a signed pack. Answered.
- **E3 (Calix/Nokia)** — Calix has no engine and needs none: hand-entered inventory. Nokia 7210 SAS
  gets a public-documentation survey; **a platform row still waits for a real config**, and so does
  its engine.
- **E4 (read/write in one file)** — one file per command, inside the engine.
- **D1 (hosts)** — Proxmox is an engine, as the owner said on 2026-08-28. ADR-0037 §5's route
  becomes: a host is a kind whose engine declares no config platform.
- **D8 (naming)** — a naming template is optional, per organisation, and may ship inside an engine
  or be organisation-local. Groundwork only, per the owner.
- **A3 (the crate ceiling)** — unaffected by engines, by Rule 1.
- **C1 (egress list)** — engines add nothing to it in v1; `command://` sources are the operator's
  script's business, not the server's.
- **`schema/platforms.yaml`** — its rule stands and becomes the engine's rule: *a vendor is
  registered when someone names it; a platform is declared only when a real config has been seen.*
  An engine that declares a platform must carry the capture it was written against.

## 5. What it costs

- **Phase 3 dependency:** the catalogue format, and a Juniper catalogue for the models on the
  approved boards, because the rack view draws ports from it. This is the one part that cannot wait.
- **Phase 5:** the engine table, the bundle format, the admin page (install / enable / disable /
  export), the chain entries, the loader change from `corpus/dict` on disk to bundles in the
  database, and the WASM gate receiving dictionaries from the server.
- **Phase 6:** the corpus loader reading from installed engines; the unreviewed label; the
  redaction-unproven refusal on the paste sheet.
- **Nothing in the dependency closure.** Rule 1 is what makes that true.

## 6. What this does not do

It does not make Fathom safe to install an engine from a stranger. An engine is data the gate trusts
to *name* secrets; a malicious dictionary that omits them is caught only by the core floor and the
redaction-unproven refusal, which catches *absence*, not *deliberate omission of one keyword*. Rule 3
is the answer: know who signed it. The operator's register must say so in those words.

## 7. Amended 2026-09-19, from the verification before the engines push

- **`secret_exempt` is granted in core, not declared by a pack.** The loader accepted an
  exemption on any entry with a written reason, and an entry over `plain-text-password` with one
  let a cleartext SRX password bind into a stored field. That was Rule 2's "no engine can lower
  it" being false in the shipped format. A dictionary may still ask, with its reason; only a path
  shape named in `crates/fathom-ingest`'s allowlist is honoured, and a canary drives a real
  device password through the rogue entry to keep it so.
- **The redaction-unproven refusal is deferred, not overturned.** It is not built; the core floor
  is the only fence today, and the OPNsense dictionary the client boots declares no secrets. The
  refusal lands with the engine manager (Phase 5), computed from the installed dictionary. Until
  then the paste sheet accepts OPNsense's rules CSV on the strength of the floor alone, which
  destroyed every credential driven at it on 2026-09-19.
- **Every dictionary file carries `source: { cite, read_on }` and `reviewed_by`**, refused when
  empty. Citations were YAML comments no gate could see.
- **Engines are files in the tree.** None of Phase 5 exists; `docs/STATE.md` says so in those
  words, and owner-facing text does not call `corpus/` an engine until at least `engine.yaml` and
  signature verification do.

## 8. Amended 2026-12-11: Phase 5 part one is built

Card `research-engines-pastes` (approved 2026-12-11) built the engine table, the one-file bundle,
Admin › Engines (install, enable, disable, remove, export), the chain entries, the trusted author
list, and the browser's gate receiving dictionaries from the server. `docs/ENGINES.md` is the
author's and operator's page; §6's sentence is in `docs/OPERATING.md` in those words.

- **Trust is the operator's list** (card pick A). A pack signed by a listed key shows its name; any
  other signature shows "unvouched" with its fingerprint; Fathom's own key is listed on a new
  install and can be removed. Rule 3 stands: unsigned and unvouched packs still install.
- **Fences the ADR did not name.** An older version than the server has had is refused unless
  the operator ticks Downgrade (TUF's rollback attack). A version signed by a different key than
  the last one installed, removed or not, or unsigned, is refused unless the operator ticks
  Different signer. A version number used before with other bytes is refused, Downgrade or not.
  A dictionary naming fewer secret shapes than any earlier version or the shipped one is refused with
  no override (decided by the new dictionary's own matcher on every statement those secrets
  describe, so naming a secret without matching it counts as fewer), at install, at Enable and when the image updates its
  own engines; serving checks it once more, and a platform whose engine is off or falls short gets
  the shipped dictionary: Rule 2 as a check, not a promise.
- **§7's last item no longer holds:** `engine.yaml` and signature verification exist, so
  `corpus/engines/` may be called engines.
- **Rule 4's second half, as built (2026-12-12):** every installed version is kept and a design
  reads with the version its first paste read with, but a pin never holds back redaction: a
  pinned version is served only while it destroys every secret its engine has named and the image
  ships, because one dictionary both reads and redacts a paste. A Steward moves a design to a newer
  version after seeing what it would change; each move is on the organisation chain.
- **The redaction-unproven refusal, as built (2026-12-12):** the four shipped dictionaries that
  named no secret (`eos`, `linux-host`, `omada-sw`, `unifi-sw`) now name theirs, each form cited
  and read that day, and the gate refuses a paste read as a platform whose loaded dictionary names
  none (`ERR_REDACTION_UNPROVEN`), with this ADR's sentence. Nothing is stored; hand entry is
  unaffected. The server refuses the same at the write: a change or a save carrying a capture
  read as a platform whose dictionary, as that design is served it, names none
  (`Dictionary::redaction_unproven`, the one rule both ask).
- **Still deferred:** checking that an engine carries its capture (§4).
