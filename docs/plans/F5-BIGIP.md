# F5 BIG-IP: the plan for a load-balancer "engine"

**Written 2026-11-30 for an agent picking this up cold.** It is self-contained: read this page, then
the files it names, and nothing else unless a task says so. The owner is Key Maker (GitHub
`keyxmakerx`). Tracking issue: #393, labelled `f5`. Tasks: F5-0 #387, F5-1 #388, F5-2 #389, F5-3 #390,
F5-4 #391, F5-5 #392.

Where it came from: Key Maker asked whether two F5s, one inside and one in the DMZ, can each reach
the same server by its own route. The route model already handles that. One bug was found (a
dual-homed server picked by name was always aimed at its lowest address) and is fixed in PR #385
(`trace_in` walks each of the far end's addresses and keeps the first that arrives). Key Maker then
approved sign-off card **r163** on 2026-11-30 with all five engine items ticked. This plan is those
five items.

---

## 1. Before you write anything

Fathom is a security-first network documentation tool: one typed graph (`schema/`), several views over
it. Rust engine and server, React + Vite client in plain CSS, PostgreSQL storage, encrypted. Read, in
this order and no further:

1. `CLAUDE.md` (one page): six binding rules. The ones that bite here: never answer a security
   question from memory (rule 1); test a safety gate against what a real device accepts (rule 2); a
   field not in `schema/` does not exist (rule 3); anything pasted goes through the browser redaction
   gate before it is stored (rule 4); four sentences are forbidden in user-facing text (rule 5).
2. `CONTRIBUTING.md` §4: **the** list of commands that must be green before a PR is opened.
3. `docs/NEXT.md` "Ground rules".
4. `.context/conventions.md` before you write the decision record (task F5-0).

Do **not** read `docs/archive/`. Do not quote test counts from documents; read them off your run.

**Hard rules for this work**

- **Schema first.** A new kind, field or enum value is a schema change: edit `schema/schema.yaml`,
  give it a key in `schema/field-keys.yaml`, bump `schema.version` at the top of the file (0.40 on
  `main` as this is written; check `origin/main`, other work may have bumped it), record it in
  `docs/SCHEMA-HISTORY.md`, regenerate (`cargo run --locked -p fathom-schemagen`), and keep
  `fathom-schema-check` at zero failures and zero warnings.
- **Vendors and platforms follow the registry's own precedent** (`schema/platforms.yaml`, header of
  the `vendors:` block): *a vendor is registered when the owner names it; a platform is declared only
  when a real config has been seen.* The owner has named F5. The `bigip` platform row lands with the
  paste reader (F5-4), when a real config is in hand. See Q1.
- **Never guess in the trace.** The trace's whole contract (`crates/fathom-inventory/src/trace.rs`,
  module doc) is that every hop is something the design says, and anything it cannot know stops the
  walk with "could not establish". A load balancer adds things Fathom will not model (health
  monitors, persistence, load-balancing method, iRules). The trace must say so, never pick for them.
- **Browser side: zero external npm packages.** `scripts/gate-npm.sh` fails if you add one.
  **Rust side: no new crates** without the owner's approval (`scripts/gate-zero.sh`, `deps/`).
- **Plain CSS with the tokens in `design/tokens.css`.** Ink only. Light and dark both.
- **One editor (ADR-0046).** Any edit goes through the document functions in `client/src/document/`
  and lands as one undo step.
- **Every UI change needs screenshots** (light, dark, and 390 px phone width where the surface shows
  on a phone). You cannot post to the owner's Sign-offs page: put them in the PR description and say
  "needs sign-off" in the PR. Key Maker carries them over.
- **Never merge.** Each task is a **draft PR against `main`**, linked "Part of #N". Key Maker
  reviews and merges.
- **Words.** UI text is short plain English. Say "virtual address" and "pool" in the UI; "VIP" and
  "virtual server" only where F5's own term is needed to be understood, once, with the plain word.

---

## 2. Goal

A person can draw an F5 BIG-IP as what it is, give it virtual addresses that hand traffic to pools of
servers, and trace to a virtual address and on to each server in the pool, hop by hop, with Fathom
saying plainly what it does not model. Later, they can paste a BIG-IP's config and get the same thing
without drawing it, and pick BIG-IP hardware from the catalogue.

Out of scope on purpose: health monitors and whether a member is up, load-balancing method and
weights, persistence, iRules and LTM policies, SSL profiles and certificates (and every key: see
F5-4), GTM/DNS, APM, AFM, and BIG-IP Next or F5 Distributed Cloud.

---

## 3. What exists today (on `main`)

- **Role, no vendor.** `Device.role` has `load_balancer` (`schema/schema.yaml`, `kind: Device`, the
  `role` enum around line 373). There is no F5 vendor and no BIG-IP platform
  (`schema/platforms.yaml`).
- **No icon.** `client/src/components/drawing/deviceIcons.tsx:75`: a role with no icon
  (`load_balancer`) draws a box; `client/src/components/drawing/freeLayout.ts:43` labels it `LB`.
  The icon test pins this (`deviceIcons.test.ts:17`).
- **Role elsewhere:** `client/src/document/edit.ts:73` (allowed roles), `client/src/import/plan.ts:85`
  (a CSV column saying "load balancer" or "LB" maps to the role).
- **Trace.** `crates/fathom-inventory/src/trace.rs`: `trace` / `trace_in`, the `Walk` struct,
  longest-prefix route lookup per routing instance, connected and static routes, VRFs. After PR #385,
  a far end with several addresses is walked once per address and the first walk that arrives wins.
  Tests: `crates/fathom-inventory/tests/trace.rs` (its builder `B` and helpers `device`, `port`,
  `unit`, `cable`, `route`, `host`; see the section "two load balancers, one internal and one DMZ").
- **NAT in the trace.** `crates/fathom-inventory/src/trace/nat.rs` applies `NatRuleSet` / `NatRule` /
  `NatPool` (`schema/schema.yaml` around line 834) in Juniper's order, with zones. A virtual address
  is close to destination NAT to a pool, and SNAT automap is close to source NAT to the egress
  address. Whether to reuse these kinds is the first question of F5-0.
- **The panel.** `client/src/components/trace/TracePanel.tsx`, `traceModel.ts`,
  `useTraceController.ts`. The "To" box takes a device or an address.
- **Paste readers.** `crates/fathom-ingest/src/`: the set-form shaper (`shape.rs`, flat
  `set <path> <value>` only), and front ends for other shapes: `routeros.rs`, `xml.rs`, `iproute.rs`,
  `blockcfg.rs`. Each platform's dictionary and README live in `corpus/dict/<platform>/` and
  `corpus/dict/README-<platform>.md`. Redaction: `crates/fathom-ingest/src/redact.rs`, compiled to
  the browser (`fathom-wasm`).
- **Catalogue.** `corpus/catalogue/<vendor>/<model>.yaml`, read by
  `crates/fathom-corpus/src/catalogue.rs`. `corpus/catalogue/juniper/ex2300-48p.yaml` shows the
  format and how every number is sourced in the file's header.
- **What BIG-IP's config looks like.** tmsh's `list` command prints the configuration as text
  (F5, *tmsh reference v16, `list`*, clouddocs.f5.com/cli/tmsh-reference/v16/commands/list.html,
  read 2026-11-30). The output is nested curly-brace blocks, so the set-form shaper cannot read it;
  it needs its own front end, as RouterOS did. No full real BIG-IP config has been seen yet.

---

## 4. Tasks

Order: F5-1 and F5-2 can start at once and are small. F5-0 before F5-3. F5-4 waits on a real config
(Q2). F5-5 any time after F5-1.

### F5-0 (#387) · Decision record: virtual addresses and pools in the graph and the trace (M, docs)

Write `docs/decisions/adr-NNNN-load-balancer-virtual-addresses.md` (next free number; 0091 is the
newest on `main` as this is written) following `.context/conventions.md`. It must decide:

1. **New kinds or reuse NAT.** Default to build, unless the ADR finds a reason against: new kinds
   `VirtualServer` (on a Device, in a RoutingInstance; destination address, port or any, protocol,
   enabled; a reference to its pool; source translation none / automap / a NatPool) and `LbPool` with
   `LbPoolMember` (address, port; optional reference to the Device or unit that holds the address).
   Reason for not reusing `NatRule`: a pool hands one flow to one of several members by rules Fathom
   will not model, which NAT's one-answer translation cannot say honestly. Source translation should
   reuse the source-NAT machinery if it fits.
2. **How the trace follows it.** Default: a trace that reaches a device holding a matching virtual
   server stops there with a hop "virtual address 10.1.1.10:443, pool web (3 members)", then the
   result carries one walk per member from the F5 onward, each labelled with its member. No member
   is "the" answer. The panel shows them as a list under the F5 hop.
3. **What it says it doesn't know.** Every pool hop carries one fixed line: "Which member gets a
   flow depends on health and balancing settings Fathom does not record." Same for an enabled flag
   that is off ("this virtual server is disabled in the design").
4. **Return path with and without SNAT,** in words a home-labber follows: with automap, the server
   replies to the F5's own address; without it, the server's route back must go through the F5, and
   the trace should say "could not establish" if the design doesn't show that.
5. **Where it lives in the client:** the device panel gains a "Virtual addresses" section for a
   device whose role is `load_balancer` (any vendor), not only F5.

**Done when:** the ADR is in a draft PR, marked "needs owner decision", with the defaults above or
a stated reason for differing. No code.

### F5-1 (#388) · F5 as a vendor (S)

Add `f5: {}` to the `vendors:` block of `schema/platforms.yaml` with a comment in the file's voice:
owner-named 2026-11-30 (sign-off r163), vendor only until a real config is seen (the Ciena
precedent), platform row arrives with F5-4. Regenerate; schema check clean. If the client lists
vendors anywhere (search `client/src` for an existing vendor id like `fortinet`), F5 shows there.

**Done when:** a device can be given vendor F5, the schema check is clean, and `bigip` is not yet
a platform (unless Key Maker answers Q1 otherwise).

### F5-2 (#389) · A load-balancer icon (S, UI)

Draw a `load_balancer` icon in `client/src/components/drawing/deviceIcons.tsx` in the same hand-drawn
outline style as the others (one entry point fanning out to several, read at 16 px). Update
`iconForRole` and `deviceIcons.test.ts` (`load_balancer` no longer returns null). Keep `LB` in
`freeLayout.ts` only where a text label is still used.

**Done when:** a load-balancer device draws its icon on Canvas and Diagram (Icons style) in light and
dark; screenshots in the PR; "needs sign-off".

### F5-3 (#390) · Virtual servers and pools, and the trace follows them (L), after F5-0 is accepted

Build what the accepted ADR says: schema kinds and fields (schema rules in §1), the device panel's
"Virtual addresses" section to add, edit and delete a virtual server and its pool members (one undo
step each), and the trace. In `trace.rs`, when the walk arrives at a device holding a virtual server
whose address, port and protocol match, branch per member as F5-0 decided; reuse `walk_for` / `go`
from PR #385 for each member walk. Keep every stop "could not establish" with the reason.

Tests in `crates/fathom-inventory/tests/trace.rs`, built on the "two load balancers" fixture:
- a client outside traces to the DMZ F5's virtual address and gets one walk per member, each ending
  "holds <member address>";
- with SNAT automap the return walk is from the F5's self address; without it and with no return
  route through the F5, the return says "could not establish";
- a disabled virtual server says so and does not branch;
- a member address no route reaches stops with the existing wording, and the other members still
  arrive.
Client: `traceModel.ts` / `TracePanel.tsx` show the member walks under the F5 hop.

**Done when:** those tests pass, the panel shows the member list in light, dark and phone width
(screenshots, "needs sign-off"), and every CONTRIBUTING §4 gate is green.

### F5-4 (#391) · Paste a BIG-IP config (L), blocked on a real config (Q2)

1. Get the sample from Key Maker, with secrets already taken out, and keep it under
   `corpus/dict/bigip/` only as far as its licence and the owner allow.
2. **Redaction first, and looked up.** List every place a BIG-IP config carries a secret (user
   password hashes, SNMP communities and v3 keys, SSL key passphrases, RADIUS/TACACS secrets, any
   other the documentation names). Cite F5's own documentation with a URL and read date for each
   (CLAUDE.md rule 1). Add them to `redact.rs`, and test each with a value of the length and
   character set a real BIG-IP accepts (rule 2), not one shaped for the detector. The server must
   refuse any that still arrive.
3. A new front end, `crates/fathom-ingest/src/bigip.rs`, for nested-brace tmsh `list` output, written
   the way `routeros.rs` is. Read self IPs and VLANs into units and addresses, `net route` into
   static routes, route domains into routing instances if the ADR maps them, and `ltm virtual` /
   `ltm pool` into F5-3's kinds. Anything it does not read is listed in
   `corpus/dict/README-bigip.md`, which records the capture command and every syntax claim with its
   source and date.
4. Add the `bigip` platform row to `schema/platforms.yaml` (`{ vendor: f5, family: tmos,
   version_scheme: tmos }` unless the sample shows a reason otherwise), with a comment naming the
   sample and date.

**Done when:** the sample pastes through the gate in the browser with no secret left, produces the
devices, addresses, routes, virtual servers and pools it holds, the trace from F5-3 works on the
result, and the README says what isn't read.

### F5-5 (#392) · BIG-IP hardware in the catalogue (M)

Add models to `corpus/catalogue/f5/` in the format of `corpus/catalogue/juniper/ex2300-48p.yaml`:
rack units, ports by face with speeds and names, power supplies. Every number from F5's data sheets
or platform guides, with URL and read date in the file header; where a page can't be fetched, follow
the fallback that file's header describes and say so. Start with whichever models Key Maker runs
(Q3).

**Done when:** each model places in a rack with the right height and ports, and `fathom-corpus`'s
catalogue tests are green.

---

## 5. Acceptance for every task

- Draft PR against `main`, one task each, titled "F5-n: …", body says "Part of #<tracking issue>".
- Every command in `CONTRIBUTING.md` §4 green; any failure that is not yours shown red on `main` too.
- Schema check zero failures, zero warnings; `docs/SCHEMA-HISTORY.md` updated when schema changes.
- `scripts/forbidden-claims.sh` green.
- UI changes: screenshots light, dark, phone; "needs sign-off".
- No new npm packages; no new crates without the owner's approval.
- Every vendor fact and every security fact cited with source and read date.

---

## 6. Open questions, with the default to build

- **Q1. Platform row before a config is seen?** Card r163 ticked "F5 as a vendor and BIG-IP as a
  platform". The registry's precedent says a platform waits for a real config. Default: vendor now
  (F5-1), platform with F5-4. If Key Maker wants the row now, add it with a comment that no config
  has been seen, as `unifi-sw`'s comment does.
- **Q2. The sample config.** F5-4 needs a real tmsh `list` output (ideally `list` with
  `recursive` from `/`), with passwords, keys and communities removed, and ideally two devices in an
  HA pair. Default: F5-4 stays blocked until Key Maker provides one.
- **Q3. Which hardware first?** Default: whatever Key Maker's two F5s are; otherwise one current
  appliance model, chosen from F5's current data sheets.
- **Q4. HA pairs.** BIG-IPs usually run as an active/standby pair sharing floating self IPs and
  virtual addresses. Default: out of scope for F5-3 (each device stands alone, a floating address is
  drawn on one of them); the ADR names it as follow-up.
- **Q5. Route domains.** BIG-IP route domains look like VRFs. Default: map them to
  `RoutingInstance` in F5-4 if the sample uses them; otherwise leave out.
