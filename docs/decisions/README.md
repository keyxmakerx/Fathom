# Architecture Decision Records

Index current to ADR-0109 (2026-12-19); numbers 0097-0099, 0104 and 0105 were never issued. Two numbers were issued twice, so the second record of each pair was renumbered: prefixes and VLANs (was 0063) is now 0067, and the work-account sign-off rounds (was 0065) is now 0068. Code citing ADR-0063 means live co-editing; ADR-0065 means one sign-in; ADR-0066 means learning, lessons and Ansible.

> **Status:** Accepted
> **Date:** 2026-07-28

This directory is the answer to `70-ops/73-open-decisions.md` (now under `docs/archive/`). The register holds the forks; this
holds the decisions. A lean in the register is not an answer — an answer lives here, in a numbered
file, with the rejected option's strongest argument recorded in its own words.

**Records 0001–0033 draw from four sources**, in this order of authority: the owner's brief; every
`DECISION` marker across the corpus; the twenty-three forks in `73`; and the six adversarial
critiques in `80-review/`. Where two documents made incompatible decisions, **the ADR is where the
conflict is resolved** — one side is picked, and the record names what must change in the losing
document.

## How these are numbered

**In the order the decisions must be made, not the order they were found.** The register's §11
coupling analysis is binding: the commercial cluster runs `D01 → D03 → D12 → D20`; the graph cluster
runs `D05 → D06 → D15 → D16 → D18/D19`, every arrow one-way; and the desktop cluster unties in one
direction only. Above all of them sits the finding all six critiques converge on — that thirty
documents were asked to be authoritative and none was told which questions it owned — which is why
ADR-0001 comes first and is the cheapest thing on the list.

The one ordering error to avoid: **do not freeze `fex`'s name environment (ADR-0009) before the
graph shape (ADR-0007) and the schema (ADR-0008) are answered.** Code written against the wrong graph
shape is rewritten in a week; two hundred rules authored against the wrong name environment is a
season.

## The record

*Register* names the fork(s) in `70-ops/73-open-decisions.md` the record answers; `new` means the
question was not in the register. *R* is the reversal cost from `73` §1.2 — R0 (a setting) to R5
(not reversible without other people's consent).

| # | Decision | Status | Register | R |
|---|---|---|---|---|
| **[0001](adr-0001-document-ownership-and-precedence.md)** | Every settled question has one owning document; precedence, `Superseded by`, and a "building on" declaration | Accepted | new | R1 |
| **[0002](adr-0002-invariant-amendments-and-the-residual-scale.md)** | One text adopted for invariants 1, 3, 4, 7 and 9; the residual scale pinned; terms bind filenames | Accepted | new | R2 |
| **[0003](adr-0003-a-tool-not-a-business.md)** | A tool, not a business; no hosted service; the funding shape is named as the fatal unpriced risk | Accepted | D01, D20 | R5 |
| **[0004](adr-0004-licence-and-publication.md)** | Apache-2.0 core, AGPL-3.0 sync, CC BY-SA 4.0 corpus, DCO, public at the phase-0 release | Accepted | D03, D12 | R5 |
| **[0005](adr-0005-name-and-identifier-namespace.md)** | Rename, and remove the product name from the identifier namespace now — R3 becomes R1 | Accepted | D04 | R3 |
| **[0006](adr-0006-v1-is-the-finder-and-the-product-is-phases-0-to-3.md)** | v1 is the finder; the product is phases 0–3; the roadmap is re-cut as `72` §4.4 instructed | Accepted | D02, D13, D17 | R5 |
| **[0007](adr-0007-property-graph-with-first-class-edges.md)** | The IR is a property graph with first-class typed edges; node fields never hold a `NodeId` | Accepted | D05 | R4 |
| **[0008](adr-0008-the-schema-is-a-specified-artifact.md)** | `schema.yaml` is specified, owned and versioned — the biggest hole in the corpus, closed | Accepted | new | R4 |
| **[0009](adr-0009-fex-is-the-rule-condition-language.md)** | `fex`, compiled to a 28-opcode VM, total read-set extraction, no third-party evaluator in the trusted path | Accepted | D06 | R4 |
| **[0010](adr-0010-identity-reparse-and-suppression-survival.md)** | `11` owns re-identification; a rename produces a candidate, never a silent re-bind | Accepted | new | R3 |
| **[0011](adr-0011-risk-is-a-property-of-effect.md)** | `Disruptive` is defined by effect, not by mode; the caption is separable from the band | Accepted | new | R2 |
| **[0012](adr-0012-one-workspace-container.md)** | One container: `17` owns the layout, `32` owns the cryptography; neither may specify the other's half | Accepted | new | R3 |
| **[0013](adr-0013-record-granularity-frames-and-the-manifest.md)** | Fixed hash shards, whole-record rewrite, a committed manifest, and the promise from phase 1 | Accepted | D15, D16 | R3 |
| **[0014](adr-0014-envelope-and-kdf-corrections.md)** | Commitment ordering, Padmé arithmetic, sealed keyholder labels, and the KDF default at the device floor | Accepted | new | R3 |
| **[0015](adr-0015-the-claims-register.md)** | What the project stops claiming: crypto-erasure, post-quantum, "nothing withheld", and twelve more | Accepted | new | R5 |
| **[0016](adr-0016-git-is-the-sync-for-v1.md)** | Git is the sync; no multi-writer CRDT until a pilot team works around the lock | Accepted | D18, D19 | R2 |
| **[0017](adr-0017-the-offline-artifact-and-deployment-shapes.md)** | The single file is a complete single-session product; shapes are D1–D4; `44` owns the budget; measure the WASM core | Accepted | D07 | R2 |
| **[0018](adr-0018-browser-platform-corrections.md)** | WebAuthn un-denied, `img-src 'self'` priced in modes C/D, and the link rule is the only control that closes C3 | Accepted | new | R2 |
| **[0019](adr-0019-typescript-over-a-first-party-render-layer.md)** | Vanilla TypeScript over an 800-line render layer; no npm in any artifact-producing stage | Accepted | D08 | R2 |
| **[0020](adr-0020-the-ai-layer-is-a-boundary.md)** | The boundary ships; no model in v1; tier 0 is the default forever; the sidecar is a native shell | Accepted | D21, D22 | R2 |
| **[0021](adr-0021-one-catalogue-and-a-host-side-dispatcher.md)** | One catalogue — `22`'s types, `21`'s boundary — and the supervisor is a host-side dispatcher, said out loud | Accepted | new | R2 |
| **[0022](adr-0022-the-runtime-ai-surface.md)** | One runtime worker, one transcriber, three build-time tools; `ask_human` closed; `blind_accept_rate` becomes a local disarm | Accepted | new | R1 |
| **[0023](adr-0023-a-local-read-only-corpus-mcp-server.md)** | A local, read-only corpus MCP server — Fathom inside somebody else's model, rather than the reverse | **Superseded by 0072** | new | R1 |
| **[0024](adr-0024-53-owns-the-keymap.md)** | `53` owns the keymap; `⇧A` stays; one `assertive` region, and it is egress | Accepted | new | R1 |
| **[0025](adr-0025-restore-the-cards-density-and-channel-budget.md)** | Six changes that restore the card's density, geometry and one-meaning-per-device rule | Accepted | new | R1 |
| **[0026](adr-0026-theme-contrast-and-the-accessibility-claim.md)** | The `prefers-contrast` cascade is fixed and tested as a cascade; AA-in-full is qualified; dark ships on three conditions | Accepted | new | R1 |
| **[0027](adr-0027-hardware-verification-and-the-verification-stamp.md)** | Two physical boxes, and the verification stamp is required UI chrome rather than a YAML field | Accepted | D09 | R2 |
| **[0028](adr-0028-corpus-authorship-and-contribution.md)** | One voice owner and a second-author test; contribution split by genre; first-party rule packs only | Accepted | D10, D11, D14 | R5 |
| **[0029](adr-0029-domain-corrections-before-the-seed-corpus-ships.md)** | Eight rules, one explainer, the arithmetic, the cluster schema, and the fabricated corpus IDs — corrected before publication | Accepted | new | R1 |
| **[0030](adr-0030-pan-os-is-the-second-platform.md)** | PAN-OS, with a read-only ingest spike in phase 2 to settle the schema bet eighteen months early | Accepted | D23 | R4 |
| **[0031](adr-0031-all-features-ship-and-the-phases-are-retired.md)** | All features ship; the phase scheme is retired as a scoping device; sequencing is planning's | Accepted | D02, `76` Q11 | R4 |
| **[0032](adr-0032-the-dependency-policy.md)** | Third-party code is permitted, gated at the build boundary, vendored, and owner-approved per crate | Accepted | `88` §5.7 | R2 |
| **[0033](adr-0033-motion-must-carry-meaning.md)** | Motion ships only if it has purpose, direction and legibility; the interaction path stays instant | Accepted | `80` M34 | R1 |
| **[0034](adr-0034-security-knowledge-is-never-answered-from-memory.md)** | Security knowledge is never answered from memory | Accepted |  |  |
| **[0035](adr-0035-a-hand-placed-position-is-graph-data.md)** | A hand-placed position is graph data | Accepted |  |  |
| **[0036](adr-0036-physical-placement-is-graph-data.md)** | Physical placement is graph data | Proposed |  |  |
| **[0037](adr-0037-a-server-is-a-device-with-a-role.md)** | A server is a device with a role | Proposed |  |  |
| **[0038](adr-0038-a-cable-is-drawn-by-hand-and-its-ports-are-minted-by-the-gesture.md)** | A cable is drawn by hand and its ports are minted by the gesture | Accepted |  |  |
| **[0039](adr-0039-the-perimeter-is-where-the-ports-are.md)** | The perimeter is where the ports are | Accepted |  |  |
| **[0040](adr-0040-the-server-holds-the-keys-and-says-so.md)** | The server holds the keys, and says so | Accepted |  |  |
| **[0041](adr-0041-a-typed-credential-is-marked-never-refused.md)** | A typed credential is marked, never refused | Accepted |  |  |
| **[0042](adr-0042-fathom-keeps-credentials-in-a-vault-it-cannot-read.md)** | Fathom keeps credentials in a vault it cannot read | Accepted |  |  |
| **[0043](adr-0043-the-master-key-is-a-file-and-the-vault-takes-two-secrets.md)** | The master key is a file and the vault takes two secrets | Accepted |  |  |
| **[0044](adr-0044-engines-are-signed-data-packs.md)** | Engines are signed data packs | Accepted |  |  |
| **[0045](adr-0045-firmware-moves-by-the-device-pulling-not-fathom-pushing.md)** | Firmware moves by the device pulling, not Fathom pushing | Accepted |  |  |
| **[0046](adr-0046-two-places-one-editor-and-an-undo-that-records.md)** | Two places, one editor, and an undo that records | Accepted |  |  |
| **[0047](adr-0047-the-shell-four-kinds-of-thing.md)** | The shell: four kinds of thing | Accepted |  |  |
| **[0048](adr-0048-the-browser-client-is-built-with-npm-gated-like-cargo.md)** | The browser client is built with npm, gated like cargo | Accepted |  |  |
| **[0049](adr-0049-a-design-payload-is-the-plain-face-and-the-server-reads-it-back.md)** | A design payload is the plain face and the server reads it back | Accepted |  |  |
| **[0050](adr-0050-the-rear-elevation.md)** | The rear elevation | Accepted |  |  |
| **[0051](adr-0051-shelves-surfaces-the-room-and-blueprints.md)** | Shelves, surfaces, the room and blueprints | Accepted |  |  |
| **[0052](adr-0052-the-config-drawer-the-gate-in-the-browser.md)** | The config drawer: the gate in the browser | Accepted |  |  |
| **[0053](adr-0053-undo-that-records-notes-and-the-private-layer.md)** | Undo that records, notes and the private layer | Accepted |  |  |
| **[0054](adr-0054-a-save-carries-its-base-a-drawer-creates-a-design.md)** | A save carries its base; a drawer creates a design | Accepted |  |  |
| **[0055](adr-0055-one-person-two-custodies.md)** | One person, two custodies | Accepted |  |  |
| **[0056](adr-0056-first-run-and-sign-in.md)** | First run and sign-in | Accepted |  |  |
| **[0057](adr-0057-setup-password-and-sign-in-hardening.md)** | Setup password and sign-in hardening | Accepted |  |  |
| **[0058](adr-0058-networks-in-inventory-and-docker-on-its-host.md)** | Networks in Inventory, and Docker on its host | Accepted |  |  |
| **[0059](adr-0059-tags.md)** | Tags | Accepted |  |  |
| **[0060](adr-0060-one-canvas-detail-by-degrees.md)** | One canvas, detail by degrees | Accepted |  |  |
| **[0061](adr-0061-round-4-canvas-inventory-engine.md)** | Round 4: canvas, Inventory and the engine | Accepted |  |  |
| **[0062](adr-0062-inventory-table-and-custom-fields.md)** | Inventory as a table with pages; custom fields | Accepted |  |  |
| **[0063](adr-0063-live-co-editing.md)** | Live co-editing | Accepted |  |  |
| **[0064](adr-0064-firmware-targets-holds-and-screens.md)** | Firmware targets, holds and screens | Accepted |  |  |
| **[0065](adr-0065-one-sign-in-and-adding-people-at-once.md)** | One sign-in, and adding people at once | Accepted |  |  |
| **[0066](adr-0066-learning-lessons-and-ansible.md)** | Learning, lessons and Ansible | Accepted |  |  |
| **[0067](adr-0067-prefixes-vlans-and-the-importer.md)** | Prefixes and VLANs in Inventory; one file importer (was 0063) | Accepted |  |  |
| **[0068](adr-0068-work-account-sign-offs-rounds-16-to-25.md)** | Sign-off rounds 16 to 27: corporate mapping, circuits, Admin (was 0065) | Accepted |  |  |
| **[0069](adr-0069-practice-space-and-practice-lab.md)** | A practice space for the operator, and a practice lab | Accepted |  |  |
| **[0070](adr-0070-backups-a-data-file-and-a-keys-file.md)** | Backups: a sealed data file and a separate keys file | Accepted |  |  |
| **[0071](adr-0071-password-vault-part-one.md)** | The password vault, part one | Accepted |  |  |
| **[0072](adr-0072-ai-access-keys.md)** | AI access keys: an AI reads a design as you, and recommends | Accepted |  |  |
| **[0073](adr-0073-cards-and-optics.md)** | Cards and optics | Accepted |  |  |
| **[0074](adr-0074-sites-buildings-and-the-zoom-above-the-closet.md)** | Sites, buildings and the zoom above the closet | Accepted |  |  |
| **[0075](adr-0075-phone-field-view-and-labels.md)** | The phone field view, scanning, and printed labels | Accepted |  |  |
| **[0076](adr-0076-spares-and-stores.md)** | Spares and stores | Accepted |  |  |
| **[0077](adr-0077-ai-changes-a-design.md)** | An AI connection may change a design | Accepted |  |  |
| **[0078](adr-0078-termix-beside-fathom.md)** | Termix beside Fathom: open a device's terminal, Fathom never connects | Accepted |  |  |
| **[0079](adr-0079-one-estate-across-designs.md)** | One estate across designs: the estate index, links between sites, and slimmer saves | Accepted |  |  |
| **[0080](adr-0080-termix-in-the-work.md)** | Termix in the work: plans, logins by reference, snippets and checks | Accepted |  |  |
| **[0081](adr-0081-teams-leads-and-supervisors.md)** | Teams, leads and supervisors: a team holds Read or Draw like a person, leads and supervisors hand out work, every access change signed | Accepted |  |  |
| **[0082](adr-0082-fathom-reads-devices-and-never-writes.md)** | Fathom reads devices and never writes to them: invariant 2 amended, SNMPv3 and SSH read-only, a reader helper | Accepted |  |  |
| **[0083](adr-0083-ip-management-a-plan-store-beside-the-drawing.md)** | IP management: a plan store beside the drawing | Accepted |  |  |
| **[0084](adr-0084-orders-and-the-job-engine.md)** | Orders and the job engine: order definitions in YAML, and a builder on a canvas | Accepted |  |  |
| **[0085](adr-0085-email-and-notifications.md)** | Email and notifications over the SMTP setting | Accepted |  |  |
| **[0086](adr-0086-ai-and-the-new-work.md)** | What an AI connection may see and suggest in the new work | Accepted |  |  |
| **[0087](adr-0087-the-work-tab.md)** | The Work tab: one list of work across designs, with Fathom numbers | Accepted |  |  |
| **[0088](adr-0088-where-the-new-work-lives.md)** | Where the new work lives: one map of the app for seven features | Accepted |  |  |
| **[0089](adr-0089-site-readers-device-reading-at-estate-scale.md)** | Site readers — device reading at estate scale | Accepted, design only |  |  |
| **[0090](adr-0090-staying-up-when-a-machine-fails.md)** | Staying up when a machine fails — high availability | Accepted, design only |  |  |
| **[0091](adr-0091-one-home-for-every-control.md)** | One home for every control | Accepted |  |  |
| **[0092](adr-0092-the-overdue-clock-on-a-timer.md)** | The overdue clock also runs on a timer | Accepted |  |  |
| **[0093](adr-0093-load-balancer-virtual-addresses.md)** | Load balancers: virtual addresses and pools in the graph and the trace | Accepted |  |  |
| **[0094](adr-0094-verify-and-receive.md)** | Verify and Receive: counting what is there, and holding what is not sorted yet | Accepted |  |  |
| **[0095](adr-0095-networks-as-an-arrangement-and-the-estate-overview.md)** | Networks drawn as an arrangement of the Diagram view, and the estate stop as the overview | Accepted |  |  |
| **[0096](adr-0096-shipments-on-spares.md)** | Shipments on spares: on order, in transit, arrived | Accepted |  |  |
| **[0100](adr-0100-passkeys-beside-the-app-code.md)** | Passkeys beside the app code | Accepted |  |  |
| **[0101](adr-0101-drawn-equipment-faces.md)** | Drawn equipment faces, kept as models in the organisation's catalogue | Accepted |  |  |
| **[0102](adr-0102-the-bench.md)** | The bench: equipment pulled out together, cabled, and put back | Accepted |  |  |
| **[0103](adr-0103-guests-on-a-hypervisor-and-proxmox-over-its-api.md)** | Guests on a hypervisor, and reading Proxmox over its API | Accepted |  |  |
| **[0106](adr-0106-notices-by-mail.md)** | Notices by mail | Accepted |  |  |
| **[0107](adr-0107-work-clashes-across-designs-hard-stops-and-freezes.md)** | Work clashes across designs, a Steward's hard stop, and change freezes | Accepted |  |  |
| **[0108](adr-0108-the-admin-console-rework.md)** | The Admin console rework: Health first, a section list, a second admin's signature, setup codes | Accepted |  |  |
| **[0109](adr-0109-an-in-app-ai.md)** | An in-app AI: whether to build one, which provider, where the key lives, what leaves the server | Accepted (2026-12-22; several providers; nothing built) |  |  |
| **[0117](adr-0117-a-firmware-version-in-a-lesson-sample.md)** | A firmware version in a lesson's sample: one optional sample field, no window, no image, no new step kind | Accepted (2026-12-26; built with the maintenance-window lesson) |  |  |

## What is not reopened

`73` §9's no-list stands unchanged and is not re-litigated here: no connection to a device, no
credential accepted, no egress by default, no key at the server, findings as data, `(line,
provenance)` pairs, stable opaque IDs, mandatory `acceptable_when`, observable determinism, a
human-reviewed corpus, exactly three risk bands, inventory and intent as one schema, inventory as a
document, the diagram as a view and never a source of truth, no plugin system, no learned ranking, no
"apply this fix for me", no silent auto-update, and no hosted multi-tenant SaaS holding plaintext.

Where an ADR above touches one of these, it **clarifies wording** (ADR-0002) or **corrects an
implementation that did not match** (ADR-0011). None of them reverses one. A future document
proposing any reversal is proposing a different product and should say so.
That sentence dates from 2026-07-28. Since then the owner has reopened items on merit (CLAUDE.md
rule 6): ADR-0042 keeps credentials in a vault, and ADR-0082 lets Fathom read a device, never write
to one.

## The form

Every record carries: Title · Status · Date · Register entry · Reversal cost · Supersedes · Context ·
Decision · Consequences, positive **and** negative · Alternatives considered, each with its strongest
argument in its own terms and why it lost · Revisit if.

Three rules from `73` §10.3 govern the set:

| Rule | Why |
|---|---|
| **The rejected option's strongest argument is recorded, in its own words** | A record that only argues for the winner is advocacy. Six months later the question is always *"did we know about X?"*, and the answer has to be checkable |
| **"Revisit if" is written before the evidence arrives** | Otherwise it is written after, and it will be written to exclude it |
| **A superseding decision links backwards; the old file is never deleted** | `Status: Superseded by ADR-nnnn`. The history of a fork is more useful than its current state, because the same argument returns |

The negative-consequences section is mandatory and is the part worth reading. Several of these
decisions are bad in a named way and were taken anyway: ADR-0003 decides in advance to have no money
for the thing that needs money; ADR-0006 ships substantially less than the brief describes; ADR-0013
deletes the most elegant single result in the corpus; ADR-0020 defers a capability the owner asked
for by name; ADR-0026 probably means no dark theme in v1. Each says so where a reader will find it.

## Cadence

Reviewed at every stage boundary — two questions per record: has its revisit trigger fired, and
has its evidence arrived. A register reviewed continuously becomes a discussion; a register reviewed
at stage boundaries becomes a checklist.

**And whenever the owner changes the requirements or the scope**, with one further question per
record: *does this decision still rest on a premise that is still true?* This trigger was added
because the event had already happened and nothing caught it — `76` §6.5 records the requirements
changing outside any boundary, and three Accepted records rested on premises that event moved
(ADR-0006, ADR-0029, ADR-0030) with none of them reviewed (`88` §6.12). *"At those points only"* was
the sentence that let that through, and it is gone.

**On "phase boundary".** ADR-0031 retires phases as a scoping device; the stages of
`70-ops/79-work-orders/00-PROGRAM-PLAN.md` are the successor unit, and the boundaries that matter
are theirs.

*Side 4 of the field card, on debugging: "Correlate before you theorise."*
