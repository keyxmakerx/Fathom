# What is actually built

**Last confirmed:** prose brought up to main (9fbbfd5) on 2026-11-09; the canvas section trimmed and the newest entries added 2026-12-12. Test counts are not kept here: read them off a real run.

This page records what exists. It is not a changelog — history lives in `docs/archive/`.

---

## Working and keeping

**The Rust engine.** Schema toolchain, typed graph store, config ingest with the redaction gate, the
fragment-to-store weld, the finder, emitters, layout. Zero external dependencies on the client side,
deliberately. The schema is real and enforced; read counts off `fathom-schema-check`.

**Paste, eight platforms (engine).** The wasm shell holds every dictionary at once, keyed by platform
(Junos SRX, Junos EX, EdgeOS, OPNsense, and the four below with front ends of their own). The paste
frame and the "Which device is this from?" picker name all ten (2026-11-09). A paste names its platform (frame flag byte, bits 1-4) or the
engine detects it from lines only one dictionary binds; unsure is `ERR_PLATFORM_CHOICE` with the
candidates, never a guess. `OP_REDACT_TEXT` runs every set-form dictionary. A paste into a device reads as that
device's platform; otherwise, when the engine cannot tell, the card asks "Which device is this from?" once.

**Paste: MikroTik RouterOS (engine, 2026-10-10).** A RouterOS `/export` (v6 or v7) has its own front end,
`fathom-ingest/src/routeros.rs`, picked by an exact sniff; set-form detection never reads it. Secrets go by
name in every menu, script bodies whole (`corpus/dict/README-routeros.md`). Naming `routeros` in the paste
frame and the paste card's summary wait on the client.

**Paste: pfSense (engine, 2026-10-10).** A `config.xml` backup has its own front end,
`fathom-ingest/src/xml.rs`, picked when the root is `<pfsense>`. Its dictionary is an allowlist: every value
no entry describes is destroyed, because pfSense stores keys and passwords base64-encoded
(`corpus/dict/README-pfsense.md`).

**Paste: OPNsense `config.xml` (engine, 2026-10-25, card r29-pull-devices).** The same XML front end reads a
backup whose root is `<opnsense>`, with `corpus/dict/opnsense/config-xml.yaml` beside the rules CSV's entries;
the root decides, even when the device already names `opnsense`. An allowlist like pfSense's: hostname,
interface assignments and VLANs bind, everything else is destroyed (`corpus/dict/opnsense/README-config-xml.md`).
An encrypted backup binds nothing and is refused.

**Paste: Linux host (engine, 2026-10-16).** `ip addr` and `ip -d link` output (and their `-o` forms) has its
own front end, `fathom-ingest/src/iproute.rs`, picked by an exact sniff of the first record header. It binds
interfaces, admin-up, VLANs and addresses, and the host from a pasted shell prompt; only known attribute words
are shaped and every line is swept (`corpus/dict/README-linux-host.md`). Routes and `bridge vlan show` are
residue. Naming `linux-host` in the paste frame waits on the client.

**Paste: TP-Link switch (engine, 2026-10-16).** A JetStream or Omada switch's config text (`show
running-config` or Export Config) has its own front end, `fathom-ingest/src/blockcfg.rs`, picked by an exact
sniff (`!<model>` first, a `#` separator later). It binds VLANs with their names, interfaces with
description and `shutdown`, and the hostname. After a credential keyword the rest of the line is destroyed
whatever any detector says, and every line is swept (`corpus/dict/README-omada-sw.md`). Addresses (dotted
masks) and VLAN membership are residue. Naming `omada-sw` in the paste frame waits on the client.

**Paste: UniFi switch (engine, 2026-10-25, unverified).** A UniFi switch's `show running-config` is read by
the same front end in its `UNIFI` dialect, picked by the EdgeSwitch header with a UniFi model in it. It
binds interfaces, VLAN names and the hostname, on the EdgeSwitch CLI's syntax: no complete real UniFi
config was found (`corpus/dict/README-unifi-sw.md`). Naming `unifi-sw` in the paste frame waits on the
client.

**Paste: Arista EOS (engine, 2026-11-02, sign-off r96 round 1).** An EOS `show running-config` is read by
the same front end in its `EOS` dialect, picked by `EthernetN` ports beside a `Port-ChannelN` or
`ManagementN` and no `version` line. It binds the hostname, VLANs and names, interfaces with description,
`shutdown`/`no shutdown` and IPv4 address, Port-Channel links (`channel-group`), access, trunk and native
VLAN membership (ranges up to 256 VLANs; `1-4094` is not read), SVIs tied to their VLAN, and static routes
in the default table (`Null0` as discard). VRFs (r96 round 2): `vrf instance`, an interface's `vrf` and
`ip route vrf NAME …` bind, the route into that VRF's table. Indentation nests blocks (`router bgp` holds `vlan 11`); a paste that lost it reads by `!`.
Built against configs Arista's AVD generates (`corpus/dict/README-eos.md`).

**The server.** `crates/fathom-server` starts, answers a health check through a real PostgreSQL, shuts
down cleanly, and runs as the one plain-HTTP published port of a composed stack, behind the operator's
own TLS-terminating proxy. It stores identity and structure (accounts, organisations, memberships, the
organisation → network → building → rack tree), encrypted designs, and encrypted audit chains with a
spool that ships sealed entries for external custody.

**Encrypted design storage** (migration 0007). A master key (file, `command://` or `env://`;
ADR-0043 §3) wraps a random per-tenant key, which wraps a random per-design key. The design key
encrypts the payload whole with ChaCha20-Poly1305 and a fresh random 96-bit nonce. Per-design keys are
mandatory: the birthday bound on a random nonce is the whole safety margin, and one key per design
makes it irrelevant.
- The master key's non-secret id is stamped into the database, so restoring beside the wrong key file
  names both keys instead of an AEAD failure that reads like corruption.
- Every version appends an HMAC-SHA-256 sealed chain entry binding plaintext and stored bytes.
  Verification reports **verified**, **broken at entry N**, or **cannot verify under key epoch K**; a
  links-only run says *content not re-bound*.
- Rotation re-encrypts and writes `reencrypt` entries. Re-wrap is deployment-wide in one transaction
  (0010); re-wrap of one tenant is not built (§12.6 needs a tenant-level chain that does not exist).
  Re-wrap and rotation have separate columns and words. Custody switches by re-wrapping keys.

**Migrations** (design: `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md`, `docs/PHASE-2-STORAGE-DESIGN.md`):
- **0003:** every RLS policy split by command, so the branch that lets an account see its own
  memberships never serves a write.
- **0004, 0005: two custodies.** Operators hold the machine; stewards hold the data. A composite key
  onto `principals (id, kind)` makes an operator unrepresentable in an authority row, proved as
  superuser. The operator role has `SELECT` on eleven tables (`OPERATOR_MAY_SELECT` in
  `tests/planes.rs`), every policy for it `FOR SELECT`. The application's database password is
  generated at first start into the key volume, in neither compose file nor environment.
- **0006: roles.** The migration role owns the schema (`CREATEROLE`); the runtime role `fathom_app`
  has data privileges only and serves every request. The server refuses to start if its role is a
  superuser or bypasses row-level security (§15.0).
- **0008:** verification checks everything checkable first and reports a coverage gap beside the
  result (§12.6a); the storage pass is entry-driven both ways (a payload row no entry names is a
  break). A design with a sealed history, stored version or key cannot be deleted by anyone, superuser
  included. The chain master carries the stamped key id.
- **0009: chains at site, organisation and design level** (`chains` module). The `audit` module (§9)
  ships sealed entries as RFC 5424 syslog over TCP to an operator-configured destination, spooling in
  PostgreSQL when it is down. The append-only fence is a trigger and binds a superuser
  (`tests/append_only_fence.rs`). The `keys` module holds **organisation content keys**, wrapped under
  the tenant key, encrypting organisation-chain metadata. Organisation names and scope paths are still
  plaintext (storage §11.3 name encryption is not built).
- **0010:** an entry's type must belong to its chain kind. The spool is bounded (admin §9): past it
  design writes stop, reads continue. `tests/chain_vectors.rs` holds golden values from an
  independent Python assembly.
- **0011: the authority layer** (admin §3). Root-key identity, account signing keys, scope grants with
  signature columns, seconding, suspension and revocation (append-only), the authority head.
  `authority.rs` holds the signed-byte constructions, `grants.rs` the acts; ES256 software keys,
  verified at every use, nothing cached (`p256`, `ecdsa`: records under `deps/decisions/`). Genesis is
  real; Shamir shares, WebAuthn, the admin surface and groups are not built. Admin §3.2 lists eleven
  departures from the design text. Vectors: `tests/authority_vectors.rs`.
- **0012** (admin §3.8): the head's digest covers the whole authority state; every seconding is
  verified at use; granting is propose-then-sign; suspension cannot manufacture a sole steward; expiry
  is evaluated at use; the sole-steward flag is inside the signed grant bytes (`fathom/grant/v2`). It
  refuses to apply over a pre-release database with enrolled keys: recreate it.
- **0066: teams** (ADR-0081, `teams.rs`; attacked first in `docs/TEAMS-ATTACK-ROUND.md`). A team is a
  third principal kind; every change to one is a signed, append-only row in `team_acts`
  (`fathom/team/act/v1`) inside the authority head. A person's access is their own grants plus their
  teams' Read or Draw, resolved in the same per-request walk. Staffing a team is a root steward's act;
  a lead adds and removes others, never themselves. Routes under `/organisations/{o}/teams`. Screens
  (`client/src/components/teams/`): Steward › Teams and a team's page, Home › Teams for anyone in,
  leading or supervising one (a lead staffs it there), and "Through teams" on Steward › People › a
  person. Each act is signed in the browser, its bytes rebuilt there first. No operator suspend,
  approvals or work assignment yet.
- **0071: team roles** (ADR-0081 later item 3, brought forward by card r102 version 2; `roles.rs`). A
  role is a title and powers from a fixed list (assign, due dates, approve plans, members, history,
  emergency start). Lead, Supervisor (`overseer`) and Maintenance tech (`tech`) come ready-made; a
  root Steward renames them, changes their powers, adds roles or retires their own, each a signed,
  append-only row in `team_role_defs` (`fathom/team/role/v1`) inside the authority head. A lead's
  member acts now need a role with the members power at the act's chain position. No power reaches
  a folder. Steward › Teams has a Roles tab; a team's page lists who holds which role.
- **0072: plan approvals** (card r102 version 2; `plan_approval.rs`, schema 0.38 `MaintenancePlan.team`).
  A folder's Steward signs whether plans there, and in the folders inside it, must be approved
  before they start (`plan_rules`, `fathom/plan/rule/v1`, in the authority head). An approval is
  signed over `plan_digest` (title, window, team and every step's words; not the stage or a step's
  state), so any change to the plan leaves it behind. Approvers: a Steward of the folder, or a holder
  of approve plans on the plan's team (any team with access when it names none); never its maker,
  assignee or whoever asked. A holder of emergency start may start it with a reason; it stays flagged
  until approved after. A change, or a whole-version save, that moves a plan to doing or recorded is
  refused without one. Reasons and notes are sealed under the organisation content key. No email about
  plans yet (ADR-0085's work notices). Orders' stage sign-offs are ADR-0084's (decisions 17 and 20).
- **0013: sessions** (`sessions.rs`, `api.rs`; admin §4). A signed message on every request that
  reaches design payload or vault ciphertext, single-use nonces, a browser-held session key, a MAC
  under a site-scoped row key.

**The server can read design data, and says so** (`docs/PHASE-2-STORAGE-DESIGN.md` §2a). Encryption
protects the database, backups and disk, not the running process. `tests/no_key_protected_data.rs`
requires every table to declare whether it holds key-protected material and under which key, and a
marker written through the real write path must appear in no column of any table (a positive control
proves the sweep can find one). It walks every non-system schema, and the schemas must be exactly
`public` and `vault`.

**The password vault, part one** (ADR-0071): device logins sealed in the browser (ADR-0042 Mode A),
in the `vault` schema (`crates/fathom-server/src/vault.rs`, `client/src/vault/`,
`client/src/components/vault/`). Emergency Kit and passphrase (Argon2id in the engine), a recovery
sheet held by every login and logged on use, holder lists signed by the sharer, the Logins tab,
Inventory › Passwords, Home or Steward › Passwords, and the lock badge on the avatar.
`scripts/drive-vault.mjs` drives three people's own browsers against the real server and sweeps a
superuser `pg_dump` for every password, note, name, passphrase and recovery code.

**Part two, logins Fathom itself can use** (Mode B, migration `0043_vault_fathom.sql`,
`crates/fathom-server/src/vault_fathom.rs`): the owner signs a consent over the login's fresh
epoch, a second admin countersigns when it is shared, the server seals its copy under `vault.key`,
and `vault_fathom::use_login` opens it only for a marked device, writing `vault_read` to the
organisation's history first. The card and table say "Fathom can use it" or "Waiting for an
admin" and how often Fathom used it. 

**Part three, breach checks** (migration `0044_vault_breach.sql`, `src/vault_breach.rs`,
`client/src/vault/breach.ts`): the policy at three levels (a login marked critical, a kind of
login, the organisation), the check in a holder's browser against the Have I Been Pwned range API
with five hash characters and padding, paced, at unlock and at save, and the "Breach list" column.
**Part four, outside vaults** (migration `0045_vault_outside.sql`, `src/vault_outside/`,
`client/src/vault/outside.ts`, `components/vault/OutsideVaults.tsx`): a member connects their own
Vaultwarden with its personal API key; their browser opens the organisation key once; the server
seals the key and the organisation key under `vault.key`, checks the account (role User, one
collection, nothing personal) before every read, stops it on a failed check, and reads a pulled
login only for a marked device after filing `vault_outside_read`. Admins see, check, disconnect and
remove across everyone's. The server's one outbound HTTPS client is rustls over `ring`, C7's one
exception. `tests/vault_outside.rs` runs it against a stand-in; `scripts/drive-vault-outside.mjs`
drives it in browsers against a stand-in over HTTPS with a private CA. **Delinea Secret Server**
(`0047_vault_delinea.sql`, `src/vault_outside/delinea.rs`) is the second provider: an application
account's user name and password, one folder, two checks (exactly that folder; every secret it sees
is in it), the same stop, pull and use; tested and driven against a stand-in of its documented
shapes, not a real Secret Server. **Passbolt** (`0048_vault_passbolt.sql`,
`src/vault_outside/passbolt.rs`, ADR-0071 25–30) is the third and optional one: OpenPGP runs in a
separate helper (`helpers/passbolt/`, its own lockfile and gates, compose profile `passbolt`, no
network, a Unix socket), Curve25519 only for every private-key step. Fathom takes an invitation,
pins Passbolt's server key once the person confirms its fingerprint, makes its own key, waits until
one folder and the metadata key are shared, then binds; four checks before every read. The helper
is tested against GnuPG; the server against a stand-in helper; the drive with the real helper
against a stand-in Passbolt. Not tried against a real Passbolt. **Not built yet:** the chain verifier's check that a
`vault_read` names a login then in Mode B.

**Tenant isolation holds at two layers:** an application filter in every repository function, and
PostgreSQL row-level security driven by a transaction-local setting (never session-level: a pooled
connection would carry it to the next request).

**The engine seam.** The server depends on `fathom-schema`, `fathom-graph` and `fathom-id`, loads the
`schema/` tree once at startup and serves `GET /schema/kinds` from it. `fathom-graph` and `fathom-id`
have no caller yet.

**The dependency gate.** Six layers: approval records per crate; licence and source allowlisting with
duplicate-version bans; the RustSec check; lookalike-name detection; a publication cooldown; and
`scripts/osv-gate.sh`, which sends every (name, version) in the lockfile to OSV.dev because two real
advisories were missing from RustSec alone (storage §12.5). It fails closed when the API is
unreachable, as it is from this environment. Read the crate count off `./scripts/gate-zero.sh`.

**The operator plane (ADR-0055, amended by ADR-0057).**
- The address is the identity: first start creates an account for `FATHOM_OPERATOR_NOTICE_ADDRESS` and
  binds operator custody to it (`operator_account_bindings`). Sign-in is that address, a password
  (argon2id, 15 to 128 characters) and a verification code from an authenticator app (RFC 6238 TOTP,
  SHA-1, six digits), plus ten hashed recovery codes (`credentials.rs`, 0018).
- The setup password in `.env` opens setup once for 30 minutes after start and is spent when the first
  operator's password is set (0027).
- `FATHOM_SINGLE_OPERATOR` is retired. Quorum is `min(2, live independent operators)`, counted at
  every act, so a sole operator adds a colleague alone after the 24-hour delay (0019, `operators.rs`).
  With one live operator the server warns at every start and the console banners it; work is not
  blocked.
- Break-glass is `fathom-server recover-operator <address>` on the host: no delay, a sealed
  `operator_recovered_from_host` entry, a banner on every operator session for seven days.
  `reissue-bootstrap-token` is a deprecated alias.
- A deployment first started before ADR-0055 is adopted on first start (0026): the bootstrapped
  operator is bound to the install address, old keys and sessions retired, one sealed
  `operator_adopted` entry, same setup token file.
- The console can place itself on its own host (confirm-or-revert, five-minute default window), or
  from `FATHOM_ADMIN_HOSTS`/`FATHOM_ADMIN_SOURCES`, which win when set (0020, `placement.rs`).
  `fathom-server console-placement --reset` clears a placement that locked everyone out.
- SMTP is a console setting with a form and no client behind it; every start says so when unset. CSP
  and HSTS headers are on every response.
- **Sessions and Site access (ADR-0057, 0027-0028).** An account session survives a reload and
  expires after 1 hour idle or 12 hours at most. Site access needs the live account session and a
  fresh verification code when the last is over 15 minutes old. An address change ends the Site
  session, not the account session. The check (`FATHOM_SESSION_ADDRESS_CHECK`, default `site`)
  applies per IPv4 address or IPv6 /64.
- **The estate index (ADR-0079 decisions 2 to 4, 2026-10-27).** After each accepted save or live
  change the server rebuilds that design's rows (devices, cards, optics, power supplies, spares) from its
  own copy, five seconds after the design goes quiet (`estate.rs`, `design_api/estate_routes.rs`, migration
  0058). Rows are sealed under a key derived from the tenant key; search terms are keyed hashes of words
  and prefixes of three or more characters. `POST …/estate/search` and `…/estate/page` filter by the
  caller's Read on each design at the time of asking. Ctrl+K shows an **Other sites** group and
  Inventory has **Every site**; a hit opens its design the way a scanned label does.
- **Links between sites (ADR-0079 decision 5, schema 0.32, 2026-10-27).** `ExternalPeer` gains
  `far_design` and `far_element`. A free port's **Link to another site…** picks the far port from the
  estate index (device rows carry their ports); the tray, port and cable panels open the far design at
  that port; Trace offers **Continue in**. `POST …/estate/far` says whether each far port is there and
  where its own link points, and Checks add a warning (gone) or an idea (one-sided) from it.
- **Slimmer saves (ADR-0079 decision 6, sign-offs r53, 2026-10-28).** Each checkpoint keeps the
  newest 500 changes and the provenance still in use (`fathom_workspace::compact`), and the head in
  memory becomes it; Undo reaches those 500. `verify?deep=true` checks a slim checkpoint against one
  compaction of the whole replay. History pages from the server, newest first
  (`…/history?newest=N&before=SEQ`); the panel asks for 100 entries at a time.
- **The Work tab (ADR-0087, sign-offs r74, schema 0.35, 2026-11-02).** Home and the bar gain **Work**:
  maintenance plans, troubleshooting issues and spares on order, in repair or lent, from every design
  the caller may read, in **Now** and **Coming up and waiting**, with kind chips, a site filter, **Mine**
  and finished work behind a button (`components/work/`). The estate index gains plan and issue rows
  and gives each work row a Fathom number, `W-42`, per organisation and never reused (migration 0064,
  `work_numbers`). `POST …/work/page` answers the rows, account names and who is in each design now;
  the tab asks again every five seconds while it is shown. Plans, issues and spares gain `assigned_to`
  (an account id, picked from those holding Draw) and `ticket` (an outside link, only http and https
  open); issues gain `due`. Comments are notes on the item. On a phone the rows become cards.
- **Work that clashes, inside one design (sign-off r105 part 1, answered 2026-11-03 with every pick as
  recommended).** A plan's panel lists **Also on these devices**: another plan still planned or under way,
  or an open It's down issue, on a device the plan could touch (If paths too), when the windows overlap; a plan with
  no window, or an unreadable one, overlaps anything, and an issue is open now. A port or cable both touch is named
  in bold, with whose the other work is. Start the maintenance then asks once more, and **Start anyway** puts a note on
  the plan naming each clash, in the same undo step. It warns and never blocks. From the owner's note on r105, each
  side can manage its own part and offer the other a way out: **Move mine to …** (while planned) takes the first time,
  the same length, that no other open plan there takes; **Let them know** leaves a note on the other plan or issue,
  offering it a time after this one. It's down on a device with a plan under way puts the plan and its finished steps
  there at the top. The engine decides all of it: `fathom_inventory::work` (`plan_clashes`, `running_on`), asked
  through `OP_WORK_CLASHES` (faces 39 to 42), so the server's part 2 reads the same answer;
  `components/plans/clashes.ts` only words it. Across designs (part 2, ADR-0107 §1): the estate index keeps each
  open plan's and issue's reach (`open_reach`), sealed, found by keyed terms; `POST …/work/clashes` answers other
  designs' work for a plan (or for what an order holds), and the Work tab marks each row's clashes, "Sam is on W-40
  then", and a Clashes chip. A device is the same across designs by a link between sites or a serial; work in a
  design you can't open is one line on your own devices, never found by serial alone; sites in different time zones
  "may" clash within a day. What open orders hold (ADR-0084 decision 18) is in: the plan panel asks
  `GET /organisations/{o}/orders/holds` when a plan opens and passes this design's holds to `OP_WORK_CLASHES` mode 2,
  which answers an `order` row for each on the plan's devices (no window: like an open issue it meets any); the
  line names the order and job and offers no note, since an order is not in the design. An HA pair drawn as two devices is still missed by device-level matching. Per-folder opt-ins (ADR-0107 §2, §3; migration 0139): a Steward signs a hard stop on clashing work (`clash_stop`) or a change freeze (instants, zone, a sealed reason) as `plan_rules` rows over `fathom/plan/stop/v1`; `plan_stops::refuse_starts` sits beside the approval gate on the one write path, and only a counting emergency start lifts either. Steward › Folders has the switch and the freezes; the plan panel holds a plan with its reason, and the plan panel and Work tab mark a planned window that falls in a freeze. Drive: `scripts/drive-stops.mjs`.
- **Order types, read and checked (ADR-0084 piece 1 and decisions 14 to 17, sign-offs r103,
  2026-11-02).** `crates/fathom-orders` reads an order definition (`order-definition/1`) or a shared
  field set (`field-set/1`) through the YAML subset and returns every problem with its line: unknown
  keys, ids that resolve nowhere, a loop across stages, lanes and `needs`, `send_back` outside its
  lane, `move_on` on a job that isn't optional or behind a sign-off, field kinds and conditions.
  Starters in `corpus/orders/`: DIA, a new site build in two lanes and taking a service out (both
  drafts), and the Customer details field set. No server records, engine or screens yet.
- **The order engine (ADR-0084 piece 2 and decisions 18 and 19, sign-off r105, 2026-11-03).**
  `fathom_orders::engine` runs one order from its installed definition and the actions taken on it,
  and rebuilds it by replaying them: jobs move Waiting, Ready, Done, Cancelled or left out by `when`;
  stages wait for a sign-off by the stage's power and never by the opener or a worker; a send-back
  restarts its lane from the target stage; answers follow decision 16. A job's `holds` (a device or a
  `port` field) counts as busy from when it is ready until the order closes. No screens yet.
- **Faceplate templates and Cables lists on the server (migration 0076, sign-off r114; 2026-11-09,
  draft).** `faceplate_templates.rs`: one shared list per organisation, name, role and ports sealed
  under the organisation content key; anyone with `draw` saves, the maker or a Steward removes; at
  most 200. `cable_views.rs`: each person's own Cables list per design, sealed, 64 KB at most, read
  only by its owner. Neither is a design field or writes a chain entry. The browser sends up what it
  kept before, once, and clears its copy; with no organisation it keeps them as before.
- **Drawn equipment faces (ADR-0101; schema 0.43, migration 0240; 2026-12-12, draft).** Draw faces on a
  hand-typed box in jot mode: one face at a time at scale, palette of connectors, bays, marks and outline
  shapes, guides then a 1 mm grid, layout presets, the selection panel. `drawn_models.rs` keeps every
  version of a model sealed under the organisation content key, signed by a root Steward who did not save
  it; a box keeps the version it was drawn from and offers Update this box, Update all and See what changes.
  A box says vouched only while its faces equal the signed version; face marks are bounded on every write.
- **Orders on the server (ADR-0084 piece 2's server half; migration 0075; 2026-11-03).**
  `orders.rs` keeps order types (a Steward's, each save a new version, slugs matched to standing
  teams) and orders (any member opens one; W- numbers from the shared work counter). An order's
  history is its only record: one sealed row per action under the organisation content key, each
  an `order_event` on the organisation chain with ids and the action word only, replayed by the
  engine on every read. Who may act is the engine's answer from the caller's membership, roles and
  powers on the order's teams (`teams::order_people`). Every text in a type, answer or reason goes
  through the redaction gate's bare check. Routes under `/organisations/{o}/order-types` and
  `/organisations/{o}/orders`. The overdue clock (migration 0080, the `overdue` action) runs when an
  order is read or acted on, and on a timer every minute (ADR-0092, migration 0081). Each order
  keeps its next rule's due time in the clear (`orders.next_overdue_at`); the timer reads only that
  through its own read-only door (`app.order_clock_custody`), then opens each due order under its
  own organisation as the system account (`repo::open_clock_context`, the one `TenantContext` not
  built from a membership, with the design capability refused). Either way each rule is carried out
  once, in order, recorded by the engine at the time it fell due; the order's row lock makes the two
  take turns.
- **Orders on screen (ADR-0084 pieces 4 and 5 in part; 2026-11-14, draft).** Steward › Order types
  (`components/orders/OrderTypesPage.tsx`) lists the types, starts one from a starter in
  `corpus/orders/`, a blank one or a brought-in `.yaml`, and shows it three ways from the same file:
  the board (lanes as rows, stages as columns, job cards with team, steps, due, sign-off, waits-for
  and send-back), the File tab (line numbers; the server checks it as it is typed through
  `POST /organisations/{o}/order-types/check` and marks each problem's line) and Asks for. Each
  slug is matched to a standing team before Save; saving makes a new version; Download file gives
  the `.yaml`. The board is dragged too (r142, `boardEdit.ts`): a job to another stage or place, a
  stage along its lane, + Job and + Stage, or Alt and the arrow keys; each move rewrites only the
  lines that move, keeping comments and how each item is written, and the board redraws from the
  check. A move the text can't make alone (an item on a one-line stage, the last job of a stage) is
  refused with words saying why. `needs` and `send_back` show on the cards and are changed in the
  file, as are names and steps. The Work tab lists
  open orders above the rest of the work, each with where it is per lane and the job that is yours,
  opens a new one from its type's questions (a `device` or `port` field picked from the estate
  index), and opens an order's page: the track per lane, a sign-off box offered only to someone the
  engine would let sign, each job with its steps, its questions, Pick it up, Done (said why not
  before it is pressed), send back with a reason, cancel, a `makes: plan` job's plan linked from the
  plans the person can see, the answers (changed with a reason once their stage is done), what the
  order holds, its history, and cancelling the order. The order's JSON now carries its definition,
  the caller's standing on its teams (`you`) and the names of its people and teams, so the page
  offers only what the engine would take; the engine still decides each act. A `makes: plan` job is
  finished by the engine, as a sealed event, once the estate index shows its plan recorded, when the
  order is next read or acted on. A job past its `due` is marked Overdue with its type's rules, each
  ticked "done by Fathom" once the clock has carried it out: shown to the lead, handed back to the
  team's queue, handed to another team, or (an optional job) moved on. Whoever may sign a stage off
  may send it back instead, with a reason, to itself or an earlier stage in its lane; a stage waiting
  for your sign-off is in the Work tab's "For you" column; a Steward marks a stage as needing a
  sign-off on the board (ADR-0084 decision 20). Two open orders holding the same port, or a device
  one holds whole, are named on the order page, the Work tab's rows and the port picker, warned
  and never stopped (decision 21, `order_holds.rs`). `scripts/drive-orders.mjs` walks it against the real server.
- **The alpha network-model items, MOD-1 to MOD-7 (sign-off r-model-gaps, schema 0.42, 2026-12-09).**
  The connector's `whoami` lists each access level, whether the key has it and what it opens, and
  `keptFromAI` names the kinds no level opens; a reading's `hidden` counts what it left out by kind and
  why (`keptFromAI`, `needsLevel`, `notOfferedYet`), and a refused add says which. `read_ip_plan` (and
  `GET /ai/v1/ip-plan`) reads the IP plan store at the addresses level (`ai_ipam.rs`); overlay networks
  read at addresses; addresses-level fields may be proposed. A port sent as a number or as `80/tcp`
  is read as the stored spelling. Device.role gains `ups` and `pdu`; the device panel's Power section
  follows power cables to the UPS and lists what a UPS or PDU feeds, and the Power lens on the canvas
  greys what a selected UPS does not feed (`document/powerChain.ts`, `drive-power-lens.mjs`).
- **An AI's ideas for the IP plan (MOD-3's writing half; sign-offs r-model-gaps-build and
  r-ipam-ideas, 2026-12-11; migration 0133).** `suggest_ip_plan_entry` (and `POST /ai/v1/ip-plan/ideas`) sends one prefix,
  range, address, reservation, VLAN or ASN from a connection with the addresses level that may
  propose changes. It is made inside a savepoint that is always rolled back, so the store's own
  refusals answer now; one that stands waits, sealed (`ai_ipam_ideas`, `ai_ipam_ideas.rs`). A
  person accepts it (`…/ipam/ideas/accept`: the record is made in their name, every check run
  again) or dismisses it (sealed over with nothing), in a "For the IP plan" part of the AI ideas
  panel under every design, and behind AI ideas on Steward › IP plan. Never a holder, notes
  only at the notes level, ids where ids belong and no other text that reads as a key.
- **The IP plan store, server half (ADR-0083 decisions 1, 3, 4 and 5; schema 0.36, field keys
  562-636; migration 0065; 2026-11-02).** A fourth schema layer, `plan`, declares eleven kinds
  (`IpamVrf`, `IpamRouteTarget`, `IpamAggregate`, `IpamPrefix`, `IpamRange`, `IpamAddress`,
  `IpamReservation`, `IpamVlanGroup`, `IpamVlan`, `IpamAsnRange`, `IpamAsn`) that are records on the
  server beside the designs; the plain face refuses a design holding one, in Rust and the browser.
  `ipam.rs` keeps them per organisation, each sealed under a key derived from the tenant key
  (`fathom/ip-plan/v1`), every change an organisation-chain entry with its fields, and checks every
  value with the schema's own parsers. Read on a record's folder sees it; Draw plans in it, reserves
  and releases what one holds; Steward makes aggregates, VRFs, route targets, VLAN groups and ASN
  ranges and releases anyone's reservation. **Next free** (`POST …/ipam/next`) hands out the lowest
  free prefix of a length, address, VLAN ID or ASN under a transaction-level advisory lock on the
  parent, skipping what the plan holds, populated ranges and every address the estate index has
  drawn; the same allocation key gives the same answer, and from another parent is refused. A keyed
  hash of VRF and network, unique per organisation, refuses a duplicate in a VRF that enforces unique
  space and anything handed out twice. A reservation is held by a person or a piece of work, ends
  after 30 days unless told otherwise, and reads `lapsed` after its end. Routes: `…/ipam/list`,
  `…/create`, `…/update` (with the version read), `…/delete`, `…/next`. **The screen is Steward ›
  IP plan** (alpha, 2026-11-14; `IpPlanPage.tsx`, `ipPlanModel.ts`, `api/ipPlan.ts`): the address
  tree per VRF, nested by containment in both families, each block's use and its first free
  stretches as prefixes; VLAN groups, ASN ranges, VRFs and route targets; add, change, delete or
  release each, with the store's refusal shown as it is; next free and Reserve under a key; and
  **NetBox files out**, one CSV per import page in NetBox 4.7.5's columns. Proved against the real
  server by `scripts/drive-ip-plan.mjs`. **The difference checks** (decision 2, order step 4;
  `checks/ipPlanChecks.ts`): Checks on the canvas, Inventory and Sheet reads the plan and adds
  *configured differently* (length, or VRF), *configured but not planned* (one per drawn network,
  naming the block it would go under), *planned but not configured* (an active planned address whose
  Meant for names a device in this design), a VRF the plan does not have, and a BGP AS number in a
  planned range the plan does not hold. A reservation holding an address is In use, not a difference;
  an organisation with no plan gets none. *In use twice*: an address the plan holds in the global
  table (not one planned with a shared role such as VRRP) that the estate index finds on a device in
  another design the person may read (`api/estate.ts` search, at most 64 addresses, asked again while
  a design is still being indexed; the index keeps no VRF, so the finding says so). *Held by work*: a
  reservation whose work is a plan or issue in this design (by its W-number) is quiet while the work
  is open, a check once it is done with nothing drawn in it, and a warning once it is called off; both
  offer Release, through the store. **Adopt** makes
  the plan record from what is drawn (a prefix under the block it would go in, a VRF, an AS number)
  through the store's own create; **Ignore** hides a finding in this browser only, with "Show again"
  in the panel. **The canvas mark** (decision 7, `checks/PlannedMark.tsx`): a planned-but-not-drawn
  address is a dashed plan-colour tag on its device, off with the Checks layer. **NetBox files in**
  (decision 6, step 6; `import/ipPlanImport.ts`): Steward › IP plan › Read NetBox files takes CSVs,
  or JSON saved from NetBox's API (4.7.7 serializers), of route targets, VRFs with their import and
  export targets, aggregates, prefixes, IP ranges, IP addresses, VLAN groups, VLANs, ASN ranges and
  ASNs, passes every value through the redaction gate, previews each row as New, Match, Differs or Not
  read, and adds them through the store in dependency order (Differs only when asked). Not yet:
  a drawn VRF's route distinguisher and targets compared with the plan (no paster or editor sets them
  on a drawn routing instance yet), and reading a NetBox server over its API (decision 6 left it out).
- **Who did what on the console, from where (sign-offs r52, 2026-10-27).** Every console and sign-in
  request writes an `access` line with the client's address and the proxy it came through
  (`access_log.rs`), also sent to `FATHOM_ACCESS_SYSLOG` when set, best effort (`access_ship.rs`).
  Every site entry written during a request seals the same two addresses (`chains::append_site`).
  Admin › Activity lists those entries newest first, each checked before it is shown
  (`GET /admin/activity`, `ActivityPanel.tsx`).
- **Mail, part one (ADR-0085, migration 0079, 2026-11-14).** `src/mail/`: a sealed outbox written in the
  same transaction as what causes a mail, a worker every 20 seconds with retries (1, 5, 30 minutes, 2
  and 12 hours, then failed), and `lettre` for SMTP over the approved rustls (`mail/smtp.rs`, picked on Sign-offs card r141;
  STARTTLS never falls back to plain, `none` only to loopback). Two mails: the password reset, to an
  account whose sign-in is an email address, and an invitation link a Steward ticks to mail (link only,
  never the sign-in name). Links come from `FATHOM_PUBLIC_URL` only. The console's test send is real.
  Steward › Mail (`GET /organisations/{o}/mail`, `MailPage.tsx`) lists the organisation's mail with the
  relay's reply.
- **Mail, part two: notices (ADR-0106, migration 0136, 2026-12-12).** Work notices to the assignee from
  the estate rebuild (assigned, not to plan, started, done, due tomorrow; never about their own change),
  order receipt and finished, and security mails (a new place signed in, an AI key stopped by someone
  else, a changed notice address). Each person chooses per kind at once, daily digest or off, and may
  add an address confirmed by link (Your account › Mail, `account/MailSettings.tsx`, `/mail/me`). Work
  and order mails thread by `References` and carry one-click `List-Unsubscribe`. A root Steward turns
  titles out of notices on Steward › Mail. `mail/people.rs`, `mail/notices.rs`, `design_api/mail_routes.rs`.
  Reset by mail is refused for an account without a password and a confirmed app code. Not built:
  device approval by mail, team and mention notices, the order's "IPs added".
- **Passkeys (ADR-0100, migration 0100, 2026-12-11).** A passkey beside the app code, as the
  phishing-resistant second factor NIST SP 800-63B-4 asks AAL2 to offer. WebAuthn is hand-written
  (`src/webauthn.rs`: ES256 only, COSE key and DER parsed by hand and fuzzed, high-S normalised);
  `src/passkeys.rs` keeps sealed rows and spends registration challenges once. Account › Passkeys adds
  (code first, then the browser) and removes (code); the sign-in second step offers "Use your passkey"
  when the account has one. Scoped by `FATHOM_PUBLIC_URL`; off when it is unset. `recover-operator`
  retires them. Not built: passkeys at re-authentication and the console's Site step (app code only),
  and passwordless sign-in.
- **Shipping the trail to a log server (sign-off d49, migration 0150, 2026-12-11).** `src/log_ship/`: a Steward
  turns it on in Steward › Estate › Log shipping (`GET/POST /organisations/{o}/log-shipping`, `.../look`,
  `.../test`). Syslog over TLS (RFC 5425 framing, port 6514) or HTTPS JSON with a token login the Steward holds in
  the vault (`vault_fathom::use_login_for_shipping`). The server's certificate is pinned by SHA-256
  (`outbound_tls.rs`, rustls 0.23, no session resumption, no early data); the host must be on the operator's list
  (`FATHOM_LOG_SHIPPING_HOSTS`, `host` or `ORG=host`, `config.rs`), checked again before every send. Each entry carries
  who, when, which design, the kind of change and the thing's name; "names and values" adds layout and address
  values only (`log_ship/facts.rs`, `ai_reading::layout_or_address_field`). Notes, documents, login fields and files
  never leave. Entries spool sealed per organisation (`log_ship_spool`) and leave in order, narrowed at send to the
  level chosen then; only pointing shipping at another host or turning it off drops what waits, counted and said. On, off and elsewhere are chain entries (`LogShippingSet`). Not built: a Fathom client
  certificate; the console's view of the allow-list; IPv6 literal hosts (names only).
- **Trail reading per folder and putting back a colleague's change (sign-off d49).** A folder's Steward can hide
  the Trail panel of every design in it, and in the folders inside it, from view-only readers
  (`trail_reading.rs`, `scope_trail_reading`, chain entry `TrailReadingSet`); a design open to someone who can
  only view then carries `fathom-trail: hidden` and the client draws no Trail panel. The changes the drawing is
  built from still reach the browser: this hides the trail, it does not keep authorship secret. A Steward on the
  design's folder may put back anyone's change as a new change naming whose it reverses
  (`fathom-workspace` `Reversal::AnyAuthor`); a drawer still puts back only their own.
- **Second admin and setup code (ADR-0108):** a second admin signs open requests from Health or Accounts
  (`GET /admin/pending`), a request can be cancelled, and the admin who asked hands a new admin their setup code,
  shown once with its `/setup#op_…` address, never mailed. A code another admin issued sets a first password only.

---

## The browser client

`client/`: React, Vite, React Flow, plain CSS. Typecheck, tests, build and `gate-npm` are green.
Surfaces are specified in `docs/UI-SPEC.md` and `ADR-0060`/`0061`.

**The look** (#139; UI-SPEC "Look"): Hairline with the Blueprint finish. Square flat buttons with
spaced-capital labels, grouped buttons in one frame, frosted pop-overs, a selection as four corner
ticks, every duration a token and off under reduced motion. The bar folds as the window narrows
(search, then Docs/History/Share/Print into **More ▾**, then lenses and look into **View ▾**); each
breadcrumb does one thing. The open design's name ends in an ellipsis past 32 characters (whole in its
tooltip), and someone who may draw renames it in place: a pencil on hover, a double-click, or Rename… at
the top of its menu (Enter or leaving the field saves, Esc cancels). The bar shows five people, then one
**+N** that lists the rest; each name selects what that person has selected. Fathom's button, field and
focus styles stay inside the app, so a password manager's own controls keep their look. A rule that frosts
writes `-webkit-backdrop-filter` first and `backdrop-filter` second: written the other way round, the build's
minifier dropped the second line and the built app drew no blur in Chromium, while `npm run dev` drew it
(`styles/frost.test.ts` reads every stylesheet; `drive-fresh-install.mjs` reads the blur off the built app).
The wash behind Search and the shortcuts sheet comes in by its colour: while it faded as a whole and held the
end of that fade, the sheet inside blurred the wash alone and the drawing showed sharp through it, though the
blur was computed. So the drive also looks: it lays fine stripes over the drawing and takes two pictures of
the menu or sheet, the stripes moved between them (`seenThrough`, `scripts/drive-lib/kit.mjs`).

**Hints and leaving** (sign-off r147). A control in the bar, the tool row, the zoom pill or the dock shows a
card on hover or keyboard focus: its name, one plain sentence, its key (`shell/hints.ts`, `Hints.tsx`; the
words in `hintWords.ts`). After a press, a key or the wheel no card shows until the pointer has travelled,
so a tool that slides under a pointer at rest stays quiet. A closed menu, right-click menu or quick card leaves a still copy that fades out
the way it came (`shell/ghost.ts`): the real thing is gone at once, and the copy has no words, names, roles
or test ids in the page. Search, the shortcuts sheet, Share and the faceplate templates list leave the same
way (r149). Back opens the tool row for itself instead of pushing the tools along, the zoom
menu rises from its button, and Home's tabs have one line that slides between them.

**Dialogs arriving and leaving** (r149, r151). A dialog that once cut in arrives as a menu does, in `--m-pop`: the sheet, card or
panel fades and drops 4px (`fathom-pop-in`), and the wash behind it, or a whole page laid over the design,
fades in (`fathom-fade-in`, `styles/base.css`). That is the vault's sheets, Inventory's Paste rows and Import
file, the paste card and the suggestion cards over the canvas, Learn, the Print panel and its preview, the
labels preview and the phone's scan sheet. Each is still under reduced motion and keeps nothing of the
motion once it is in (`shell/arrive.test.ts`). Docs is a tab of the right-hand panel and slides in with it.
Closed, the importer, Learn, the paste card and the cards that take its box, the Print panel and the phone's
sheets leave a still copy that goes back the way it came in `--m-hover` (`shell/ghost.ts`,
`shell/leave.test.ts`). A thing closes at once and leaves no copy if it holds a box that gates its own paste
(Paste rows, whose box holds the paste unread until Apply), a password field or a camera picture, or if it has
more than 800 parts. A vault sheet never asks for a copy, since one would carry what was typed into its
fields, and the print and labels previews do not either: they are whole documents. The Print panel's copy
leaves out the hidden pass that counts its pages. A copy is never printed.

**Sign-in and the console**
- **Enrolment and sign-in, both planes.** A token's prefix names its door (`op_` operator, `inv_`
  invitation). Enrolment makes a non-extractable keypair before the request goes out. First run (ADR-0056)
  takes the setup token, address, password, authenticator app and ten recovery codes shown once;
  `SignIn.tsx` is address and password, then one code field when the account has an authenticator app (six
  digits or a recovery code; ADR-0065). Identities are not offered as buttons, and the fields are named so
  password managers find them. A browser key is evidence sent with a session, not the only way in. Opening
  someone else's `/invite#inv_...` link while signed in shows `InviteWhileSignedIn.tsx` (go back, or sign out
  and use it). Every server answer carries `Cache-Control: no-store`. CI redeems the first-operator token (`scripts/ci/first-operator-signin.mjs`).
- **Operator console** (`components/console/`), tabbed Accounts · Organisations · Operators · Settings
  (· Issued once this session has minted a token): account shells and invitations, organisation shells and
  claims, operators, console placement and the SMTP setting. The organisation claim signs the genesis grant in the
  browser, shows the recovery key once, then forgets it (ADR-0057). Not on the console: the two-person
  verbs (no assertion by the enrolled key yet), the site trail, an account list. ADR-0108 reworked it: Health
  first (six tiles, amber when it needs you, the Admin pill counts), a left-hand section list shared with Steward,
  Security's four switchable signals, History with filters and folded bursts, Engines under What it runs
  (`docs/ENGINES.md`).
- **First Home for the person who set the server up** (ADR-0069; sign-off r123): with no organisation yet, two
  cards side by side, under Home's tabs. **Open sample** makes the practice space and opens the sample home lab
  (r147: the card says what it opens; "practice lab" names only the sample with mistakes). **Start your own
  network** takes a name (filled in as Home network), shows the new organisation's recovery key once in the
  card, and on Start drawing makes the organisation by Admin's own two acts (shell, then claim from the
  account), a site of the same name and an empty design, and opens it. A failure part way keeps what was made
  and the next press carries on. Once the practice space exists the welcome is gone, so the rail keeps
  Start your own network on offer until the account has an organisation of its own (r147). No server change;
  `components/home/ownNetwork.ts`, `scripts/drive-own-network.mjs`.
- **Home** has tabs (ADR-0060 decision 7): Designs, Passwords, Steward (called Organisation until
  2026-10-27; admins and folder stewards; a rail of People, Waiting for you (N), Folders, Passwords, AI
  and AI rules), AI (someone named to connect AI apps who stewards nothing: the AI page alone), and
  Admin (the console, only where it answers). Each shows only to someone who may use it.
  **Folders say what kind of place they are** (ADR-0074 §1 and §2, migration 0050): a steward gives a site
  or building a kind of place (central office, datacenter, hut, street cabinet, headend, customer premises,
  other) and a role set by hand (Hub, Branch, Customer, Other; a hub has a double border), and a closet a
  kind of room (closet, data hall, UPS room, meet-me room, other). Both are optional, set when the folder
  is made or afterwards from its row (`POST …/scopes/{scope}/place`, steward only), plaintext beside
  `display_name` (OPEN-QUESTIONS V2). **Above the closet** (`components/places/`, `Shell.tsx`): the zoom
  stops start Every site, Site, Building, and zooming out past the closet goes up a stop. Each draws the
  folders the person may read as boxes over the canvas (which stays mounted): a building's closets, a
  site's buildings, every site, with counts, "You are here", a hub's double border, and more than eight
  branch or customer sites of one role folded into a counted stack. A box opens one level in; a closet
  opens its latest design. Rooms come from the building's floor plan (below). **Every site is the overview**
  (ADR-0095 decisions 7 to 11, card d44, `components/places/overview.ts`, `EstateOverview.tsx`, migration 0210):
  sites placed by hand (a steward's drag is kept on the folder, `POST …/scopes/{scope}/overview`; anyone else's
  lasts until they leave), joined by bundles counted once per link between designs (ADR-0079) and labelled with
  carrier and circuit, a diamond where each meets a site, routed round any box in the way. Customer sites fold
  behind the hub that serves them (named by hand in Folders' Kind and role, else the hub with the most links);
  many branches still fold. Filter: All, Our sites, Customers. **Connection points** opens the list
  (`/estate/connections`, estate rows of kind `connection`): every port marked as one
  (`PhysicalPort.connection_point`, `circuit`, `carrier`, schema 0.43, set in the port panel) or cabled to another
  design, searchable by circuit, customer or port, each opening our side or theirs; a far end in a design the
  person cannot read shows only its name. Proven by `scripts/drive-overview.mjs` and
  `tests/design_api.rs` (the_connection_points_list_shows_only_what_each_person_may_read). **A steward of both folders moves a design** into another
  (Home's Move on a design row, `POST …/designs/{design}/folder`), filed on the organisation chain as
  `design_moved` (design, from, to, actor; migration 0051). **Import from NetBox** on Folders (ADR-0074 §8,
  `import/estate.ts`, `EstateImport.tsx`): a NetBox rack or device export passes the redaction gate, then
  shows as a plan (sites to Sites, locations to Buildings, matched by name to folders already there); accepting
  makes the missing folders and, per location with racks, one "`<location>` racks" design with them in a row.
  A location that already has a design is skipped, so importing again makes nothing twice. Devices go in from
  that design's own Import. Proven by `scripts/drive-folder-place.mjs` (N1, N2). **The building's floor
  plan** (ADR-0051, ADR-0074 decision 4, schema 0.29, `components/places/BuildingPlan.tsx`,
  `document/rooms.ts`): the building stop draws it under the closets. A picture of the plan (PNG, JPEG,
  WebP, GIF; up to 25 MB, stored sealed as a doc file is and checked against its SHA-256) sits beneath at
  the phantom opacity, scaled by two points a typed distance apart; rooms are traced over it with
  right-angle snapping and snapping onto corners already drawn, closed on the first corner and named. A
  room named as a closet folder opens it. The plan is a design in the building folder ("`<building>`
  floor plan", made on the first save), so who sees or changes it follows the folder and every change
  is in its history; a save that lost a race says so and reloads. The CSP's `img-src` gains `blob:` for
  the picture. Not yet: a PDF page (needs a PDF reader argued through the dependency gate; export the
  page as an image), suggested rooms (ADR-0051: only if a real plan shows they beat tracing), DXF, room
  furniture and outlets. **Door labels** (#378): Print door labels on the plan, or Print door label on a
  room, prints each room with its building, floor and site and a code to the room
  (`/scan#<plan>/<room>`); scanning it opens the closet folder named as the room at its latest design,
  or says why not (no closet of that name, no design in it, room gone; `components/places/doorScan.ts`).
  Proven by the same drive (R1 to R6).
  The account menu holds Your account, Signed-in browsers, theme and Sign out; an amber "Admin" pill
  shows beside the initials where the console answers. "New design" goes in the first Site the person may
  draw in. Names start as "Untitled design", sealed under the organisation key (`designs.name_*`); Rename
  needs `draw`. **People and access** (client, `components/organisation/`, `api/invitations.ts`,
  `api/people.ts`): add a person (name, optional email, Read/Draw/Firmware/Steward, folder) and get a one-time link
  and a sign-in name to send. A Read or Draw person is a member at once (ADR-0065, migration 0039: state
  `added` until the link is used, no key-check code). A Steward is still invited: they open the link, get a
  key and a key-check code to read out, and the steward confirms everyone waiting with one signature action
  (up to 500, full list shown first, proposal checked against the rows before signing); steward requests one
  at a time, second-steward approval in the same screen, per-person page with Remove and Give more access.
  #50: Remove works on access given to the whole organisation, and Give more access makes an existing
  member a Steward (a day's wait for a sole Steward, otherwise a second Steward). Steward › Signed-in
  browsers (the organisation's Steward only) lists every browser that has opened the organisation, 50
  at a time with a search, and signs out one, one person's or everyone else's (ADR-0057 amendment
  2026-12-11, migration 0090). Disabling an account ends its sessions, AI app connections and view
  links. Share › Invite someone new adds a person to that design's folder only. **View links** (#50,
  pick A, migration 0091): once a Steward of the whole organisation allows them (Steward › View links),
  a Steward of a design's folder makes a read-only snapshot link from Share › View link, layout always,
  addresses and notes when ticked, 1, 7 or 30 days; someone with no account opens it at `/view#…`; every
  open is on the history, 60 an hour at most; it stops when ended, expired, switched off, or its maker
  stops being a Steward there. Steward › AI is now "AI and API", with a script example through the
  helper's signed `get` and `post`. Not built: the contact email after confirmation.
- **About Fathom** (You panel) lists every shipped library and licence; `scripts/licences-npm.mjs` fails
  CI when a package's licence is off `deny.toml`'s list or the list and lockfile disagree (`--write` fixes).
- **What a pasted Junos SRX config now records for the path trace** (ADR-0061 item 9, schema 0.17).
  Each policy set holds its zone pair (`PolicyScope::ZonePair`, zones as node ids), policies keep
  `then permit/deny/reject` and `match` any/names (address objects and sets from the global address
  book, applications by name), and static routes (`next-hop` address, interface unit, `discard`) hang
  off the one unnamed default routing instance. Not recorded: an OPNsense rule's interface and
  direction (a design call), zone-scoped address books, `dns-name`/`range-address`, predefined
  application ports, NAT. The five value types have shapes (`value.rs`); nothing builds NAT.
- **Path trace** (ADR-0061 item 9, schema shapes in 0.17). `fathom-inventory/src/trace.rs` walks cables and
  patch panels, VLANs at switches, a route lookup at each routed device (connected and static, longest
  prefix) and the firewall (zones, then every policy in device order with "matches / doesn't match /
  can't tell" and the reason). It stops at the first thing the design does not state. `OP_TRACE` (36) runs
  in the page; right-click a device, "Trace a path from here", then an address or device and an optional
  "TCP 445". Never a verdict. A pasted interface reaches a port only through a port tie (see Port ties); an
  untied one stops the trace at "not tied to a port". Since the routing audit (2 November): a connected
  route beats a static one of the same length; a static next hop leaves by the longest connected prefix on
  an interface that is up; an address two devices hold is refused as a start or end; two paths through a
  switch in one VLAN say "more than one path" instead of "none"; and VLANs are followed eight switches
  deep. Round 1 (r96): an SVI or irb is a gateway that leaves through its device's ports in its VLAN, and a LAG's links to one device are one way (to two devices, as in MLAG, still "more than one path"). Downstream through a splitter, the branch whose device holds the next hop is followed (a PON splitter lights every branch; the ONT it is for takes it). Round 2 (r96), VRFs: a flow uses the table of the unit it arrived on, sees only that table's connected and static routes, and a next hop resolves only in it, so two VRFs may hold the same network. A static route whose next hop is another table (Junos `next-table`) hands the flow across and the hop says so; a table not in the design, or more than three hand-offs, ends in "could not establish". A start with no interface on a device with VRFs asks for one. Route-based IPsec (r96 round 2): a route out of a tunnel interface (st0) crosses, as a `tunnel` hop, to the far end of the IPsec VPN bound to it, found from a Tunnel drawn in the design or from the two IKE gateways (this one's peer address is held by the far device, whose gateway names an address held here, or takes a dynamic peer). The hop says whether the tunnel is up is not read; the path between the gateways is a trace of its own. A peer nobody holds (NAT in front), an ExternalPeer, a dynamic peer seen from the hub, two candidates, or a policy-based far end end in "could not establish". An unnumbered st0 is not read (`corpus/dict/junos-srx/README-routing.md` §5). VPNs entered by hand (r96 round 2): on a device that is a member of an `OverlayNetwork` (Tailscale, WireGuard and the rest, Inventory › VPNs), another member's VPN address, or a subnet a member offers, is reached through the VPN as a `tunnel` hop, longest offer first, when the device's own table holds nothing more specific than a default route; when it does, the trace says which one is used is not in the design. A Tailscale subnet hop quotes Tailscale's own rule that Linux needs `--accept-routes` (tailscale.com/kb/1019, read 2026-11-02). An address in a VPN's range that no member holds, or two members offering one subnet, ends in "could not establish"; a trace may start from a VPN address. Not read: exit nodes (the design does not say a member uses one). NAT (r104, schema 0.39): the SRX reader binds `security nat source`, `destination` and `static` rule sets, rules and pools (`corpus/dict/junos-srx/security-nat.yaml`, Juniper's own examples, read 2026-11-02), and a firewall hop applies them in Juniper's order: static, then destination NAT before the route lookup (so the route and the policies see the translated address), reverse static and source NAT after the policies, each a line on the hop naming the rule; the end hop says "holds X (sent to Y)". An interface-scoped rule set outranks a zone-scoped one; two equal rules that translate differently, a rule whose match the design cannot settle, or a destination pool of several addresses end in "could not establish". NAT on traffic the start device sends itself is not read. On the rack canvas each hop has a numbered mark that keeps its size on the screen when the drawing is zoomed out: a rack row's stands at the row's left end, a cable's on the middle of its line, hops on one thing share a mark, and all are placed at once so none moves as the hops light (`trace/marks.ts`, read off the page by `trace/pathBoxes.ts`). A lit cable draws itself once (`drawing/restyledNodes.ts`), and a cable off the path is faded above the devices too (r149). Not built: learned routes, port right-click, the
  "Trace from here" offer from "It's down" (the Diagram look draws a trace since r101, below). `scripts/drive-trace.mjs` drives it.
  **Step through** (research-floor-walk, approved 11 Dec 2026; ADR-0047's walkthrough as a surface of the trace):
  the panel's "Step through" swaps the list of hops for one hop at a time. Next and Back (or the arrow keys) walk
  it, the camera frames that hop alone, and its canvas mark is filled. The card shows the engine's lines for the
  hop, its reason written out, and the explainer for what the device does there (`basics.switch`, `.router`,
  `.firewall-zones`, `.access-port` or `.trunk` by the cable's VLAN mode, `ipsec.phase-split` for a tunnel), with
  its Unreviewed mark; a start, an end, a stop, a pool and a patch panel have none yet. At a load balancer's pool
  every member is offered in no order, and the steps go on into that member's walk and, when it gets there, its reply (a walk that stops short, such as at a load balancer behind another, ends the steps at its reason). The page adds
  no words about the flow of its own (`trace/traceSteps.ts`, `trace/TraceSteps.tsx`). Escape leaves the steps
  first, then the trace. Not built: a lesson step kind ("Walk this path"). `scripts/drive-step-through.mjs`
  drives it.
- **Load balancers: virtual addresses and pools** (ADR-0093, proposed; schema 0.43; F5-0 to F5-3 and F5-5 of #393).
  `VirtualServer`, `LbPool` and `LbPoolMember` hang off a device; the device panel's Virtual addresses section
  (`drawing/VirtualAddressesSection.tsx`, `document/loadBalancers.ts`) adds and edits them on any device with the
  role load balancer, which draws as its own icon in the Diagram's Icons style. A trace to a virtual address stops
  at the load balancer with a `pool` hop, then walks from it to each member and back (`trace/lb.rs`,
  `Trace.members`, wire row 43); it never says which member gets the flow. Without source translation a reply that
  goes round the load balancer stops the walk. F5 is a vendor with the r2000 and r4000 series in the catalogue.
  Not built: pasting a BIG-IP config (F5-4, waits on a real config), HA pairs, route domains.
  `scripts/drive-load-balancer.mjs` drives it.
- **Sample home lab and the five first steps** (r15-start, round 10). Home's "Open the sample home lab" builds
  `corpus/samples/home-lab.json` (11 devices, 12 cables, VLANs 10 and 30) with the editor's own commands and saves
  it as the person's own design. A model the catalogue lacks is drawn as a sketch with the same port labels.
  Getting started (Home's right panel) ticks itself per account in this browser; a sample's own devices and
  cables do not count. A step not yet done says how when pressed, and the next one says it unasked; the first
  names the button that Home has (New design, or Start drawing on first Home); a step
  done since the last visit ticks itself on Home, once (r147). Hidden, it lives under Help. On the canvas the
  sample's "Try a question" card folds on a click on the drawing and has a Hide, and both last the visit:
  the card stays as it was left when a device or a trace is opened and closed (r147), and is not drawn over
  the site or building page above the closet (r149). A pressed question moves the camera to its path, marks
  included and clear of the trace's panel, the tool row and the small map, before the first hop lights; Esc
  puts the camera back unless it was moved meanwhile (`trace/pathFrame.ts`, `TraceCanvasBridge` in
  `trace/fade.tsx`; r149). Not built: tracing from a device on
  a wall, desk or shelf (the menu offers it on racked devices only). `scripts/drive-sample.mjs` drives it.
- **Explainers in the app** (ADR-0066 item 1.1). `GET /learn/explainers` serves every entry in
  `corpus/explainers/` (loaded once at startup with the rest of the corpus). A device whose `Device.platform`
  has a read-this-first explainer shows a Learn line in its Details tab (every Linux flavour goes to
  `linux-host`); Read more and Ctrl+K "Open Learn" open the explainer and the library, each marked
  Unreviewed while `reviewed_by` is a placeholder. `client/src/components/learn/context.ts`'s
  `useLearn().openExplainer(id)` is the one way in. **Learn notes** (Show menu, off by default; the
  r4-teach Learn switch) writes up to five dashed notes on the Diagram look, one per idea (the first
  firewall, router and switch by role, the first trunk and access link with their VLANs), from the
  `learn note` entries in `corpus/explainers/network-basics.yaml`; each opens its explainer. Like the other
  Show layers it draws on the Diagram look only. Glossary words with a basics explainer (VLAN, trunk, access
  port, zone) offer Learn more. Not built: faceplate brackets for port roles, explainers for Cisco and
  MikroTik. `scripts/drive-learn.mjs` drives it.
- **Guided lessons** (ADR-0066 item 1.3, round 10 lessons B). Home lists the lessons in `corpus/lessons/`
  (VLANs, single points of failure, firewall policy order); Start builds a fresh copy of
  `corpus/samples/small-office.json` (its SRX config pasted through the redaction gate) as the person's own
  design and opens it with the lesson panel beside the canvas (on the right in Inventory). Steps are Read,
  Click the answer, Trace (opens the trace on the canvas) and Change it and watch (Checks), each checked by
  the page's own engine, never marked by hand; progress is per account in this browser, and Continue reopens
  the copy. `client/src/engine/lessons.test.ts` holds every lesson to its sample; `scripts/drive-lessons.mjs`
  drives two lessons through. Inventory's Add network now joins a port that already has an interface
  through that interface, so a port can be moved from one VLAN to another by hand. Not built: the Run
  Ansible step.
- **Lesson builder** (ADR-0066 §2, schema 0.27). On a design of one's own, the search bar's Build a lesson
  opens a panel that writes a `Lesson` with ordered `LessonStep`s into the design: Read, Click the answer
  (from the canvas selection), Trace (ends from the selection, the expectation recorded from a trace run
  now) and Change it and watch (a Checks rule that should fire or clear). Steps move, edit and go; each
  says what it still needs. Publish writes a frozen copy named `Lesson: <title>` in the same folder; Home
  lists it under Lessons as Written here, and Start copies it again as `Practice: <title>` with the runner
  open. Lesson text is in the server's credential check. `client/src/engine/lessons.test.ts` runs a written
  lesson in its published copy; `scripts/drive-lesson-builder.mjs` writes, publishes and finishes one.
- **Cards and optics** (ADR-0073, schema 0.28). A `Card` sits in a slot of a chassis or of another card
  (`HasCard`); its ports stay on the chassis and point at it (`OnCard`). An optic is the port's
  `transceiver` value (type, vendor, part, serial, wavelength), Absent for an empty cage. The device's
  Ports tab fits, edits and takes out cards (with the catalogue's `card_slots` offered where a model lists
  them; none does yet) and each port panel fits, edits, takes out or moves its optic, by a drag onto a port
  on the plate or from a list. The plate frames each card's ports. Inventory's Parts kind lists every
  card, swappable supply and optic with where it sits and its serial. A pasted `show inventory` or `show
  chassis hardware` offers the parts it reports (`document/facts.ts`). A plan's Swap a part step changes
  a part's serial and model in place and backs out. Lesson `cards-and-optics` on sample `parts-lab`.
  It's down's link step and the path trace name the card and optic; neither shows a serial, nor does the
  AI reading. Spares are built since (ADR-0076, below).
- **Spares and stores** (ADR-0076, schema 0.29). `Store`, `StockItem` and `StockLevel` hang off the root.
  Inventory › Parts › On hand lists what is on hand, on order, away for repair, lent and retired, says
  which models are below the level kept, and holds the stores (each with its own page, bin by bin) and the
  levels. Add to stock takes one typed, a pasted list or `show inventory` (through the redaction gate), a
  CSV, or parts out of a drawn device. A Swap a part step picks its spare from stock and keeps it; Done
  fits it, and the old part goes into stock with where it came from (`document/stock.ts`). Custom fields
  apply to `part` (migration 0049); a starter set offers Price, Supplier, Order number and Warranty end.
  Check `stock.level.below-minimum`. It's down says whether a spare is on hand. The AI reading lists
  spares without serials, their custom fields only at the notes tier. Parts-lab has a cupboard; the Cards
  and optics lesson and the explainer `basics.spares` teach it. Bin labels and the phone's Scan
  button came with ADR-0075 (below). Not built: the firmware check on spares.
- **Inventory table with pages and shared custom fields** (schema 0.16, ADR-0062). Field definitions are an organisation-wide server store (migration 0035); a value is a `FieldValue` node in the design. Private fields are not built. A saved view is kept for "Just me" in the browser, or shared with everyone in the organisation (INV-1, migration 0105, `shared_views.rs`): name, kind, filter line and sorts sealed under the organisation content key; anyone with Draw shares, its maker or a Steward renames or removes it from the view's ⋯ menu, where a view of mine is also shared later. `scripts/drive-shared-views.mjs` drives it.
- **Docs and Maintenance in Inventory** (#375, INV-2). Two more kinds in the side list's third group, read from `document/docs.ts` and `document/plans.ts`, no new schema. Docs: title, what it is about (device, port, cable, rack, model or the design), files, links, last changed; a row opens the doc in the Docs panel. Maintenance: plan, state, window, steps done of all, assigned to (names from the design's work endpoint) and clashes (the engine's `workClashes`, counted only while the list is shown); a row opens the plan in its panel on the canvas, and Exit then the Inventory tab returns to the same list. `state:open window>2026-12-01` works; the Where bar hides a doc or plan whose things all stand elsewhere, and a design or model doc, or a plan touching nothing, stands everywhere. Drive: `scripts/drive-work-kinds.mjs`.
- **Shipments on spares** (#376, INV-3, ADR-0096 proposed, schema 0.45). A spare on order is marked Shipped (carrier and tracking number, both optional and typed; Fathom never looks a number up) and arrives into a store and bin as a spare; each is one undo step. An ordered device can arrive as a device to place: a sketch device pinned on the canvas with its model and serial, the order ended, in one step. On hand lists In transit; the shortfall and the level line say what is on order and in transit. Paste and file import read `carrier` and `tracking` columns. The AI reading never lists the tracking number or carrier (test in `ai_reading.rs`). Drive: `scripts/drive-shipments.mjs`.
- **Firmware on spares** (#377, INV-4, schema 0.45 shared with INV-3). A spare records the firmware it carries (`StockItem.version`) and the scheme it is read in (`StockItem.platform`, filled when the version is written from the model's chosen version or a device of that model). The On hand row says "Firmware 21.4R3-S5, behind 23.4R2", "up to date" or "not known"; a model's firmware page lists its spares under its devices, and the Firmware list's foot counts spares behind by model. Check `stock.spare.behind-chosen-version` (idea) flags the same spares; a retired spare, one with no version or no scheme is never flagged. Add to stock reads Firmware/Version columns, and Junos `show version` adds the box itself as a spare device with its version. Checks names a spare by its name and model, never its serial. Drive: `scripts/drive-spare-firmware.mjs`.
- **Device docs and runbooks** (#59, sign-off d59; schema 0.46). A doc has a kind (`Doc.kind`: Device page, Runbook, Incident, Overview, Note; absent reads as a note). Its body names things by id: `[[<node id>]]` is a link drawn as a chip with the thing's name now, and a line `[[facts <id>]]` or `[[facts:ports <id>]]` is a live fact block (model, where, management address, power, logins by name and "in the vault"; or the ports in use) read from the design each time it is drawn (`document/docRefs.ts`, `docFacts.ts`). Typing `[[` in the editor opens a picker of devices, racks, patch panels, cables, VLANs and docs. A device's panel has a Docs tab: its page drawn with its facts, or "Start this device's page", which writes a first draft (`document/devicePage.ts`); every thing lists the docs that link to it under "Mentioned in". A doc's History lists its versions from the design's own field history (newest 16 and the first), compares any two, and Restore writes an old version as a new one (`document/docHistory.ts`). Print prints the doc alone. Inventory > Docs gains Kind and Links to; `kind:runbook` filters. Not built: an organisation-wide doc library on Home. Drive: `scripts/drive-device-docs.mjs`.
- **IP and VLAN tables, file importer** (ADR-0067): Inventory Prefix and VLAN kinds derived from the drawing, and one importer (CSV, NetBox, Proxmox, nmap).
- **Links from addresses** (card research-engines-pastes, pick A; ADR-0046: suggestions, never facts). Separately pasted configs each land on their own device; Checks says when two describe two ends of one thing, from addresses alone (`checks/addressLinks.ts`): two interfaces alone together in a /30 or /31 are probably cabled ("Add the cable", one undo step "Cable from addresses", through `connectPorts` and the same port-pair checks as neighbour suggestions), a static route's next hop or an IKE gateway's peer names the device that holds that address, and one address on two devices is a warning. A wider shared network is not offered as a cable. Not read: IPv6 /127.
- **Suggestions from what a switch knows** (ADR-0046: suggestions, never facts; one undo step; the pasted text is never kept). A neighbour list (`show lldp neighbors` on Junos, Cisco, Arista; `lldpcli show neighbors`; Cisco `show cdp neighbors` and its `detail` form) suggests cables between drawn ports (`document/neighbours.ts`, round 15). A MAC table (`show mac address-table` on Cisco IOS and NX-OS, `show ethernet-switching table` on Junos non-ELS), with an optional ARP table (`show ip arp`, Junos `show arp`, `ip neigh`) or DHCP leases (ISC `dhcpd.leases`, `dnsmasq.leases`, Kea `kea-leases4.csv`) for addresses and names, suggests who is plugged in where: a port that learned one MAC is cabled to a drawn port carrying that MAC, or gets a new sketch device with that MAC and address; a port with several is left (`document/hosts.ts`, round 29, card r29-fill). A device's own report (`show version` on Junos, Cisco IOS and Arista; Cisco `show inventory`; Junos `show chassis hardware`) offers its serial and running version (`Device.os_version`) where the drawing has none, a difference unticked, and only says the model and hostname (`document/facts.ts`). Paste any of these onto the canvas, or right-click a switch. Not read: the Junos ELS table form. `scripts/drive-suggest.mjs` and `scripts/drive-hosts.mjs` drive them.
- **A folder of configs dropped on the canvas** (round 29, card r29-pull A: what a backup playbook saves). Every file goes through the same gate and reader as a paste and is matched to a drawn device by the hostname it names, or by its file name when it names none (`components/paste/configFolder.ts`, `FolderCard.tsx`). A drawn device with no config gets its first one, a hostname not drawn becomes a new device, both ticked; a device that already carries a config is only compared (new, gone and readdressed interfaces, running version), because a second capture is still refused; neighbour lists, MAC tables, binary and oversize files are left with a reason. Add writes the ticked rows as one change. One dropped file is an ordinary paste. Not built: replacing a capture, "last backed up" per device. `scripts/drive-folder.mjs` drives it.
- **Cable corrections from the floor.** Anyone with Read on a design's place sends "Traced ✓", "Label wrong" or "Not here" about a cable (`cable:` and a ULID); someone with Draw accepts or dismisses it. Corrections are their own server store (`cable_corrections`, migration 0036), sealed under the organisation content key, never graph nodes. Text is refused when the redaction gate's bare credential check fires (`enable secret cisco123` form), so ordinary prose with key or secret in it can be refused too. Accepting is the Draw user's ordinary edit as one undoable batch ("accepted <name>'s correction"; a not-here report becomes a note without the name); if the edit or its save fails the client reopens the correction (`POST .../reopen`, accepted only). Dismissing re-seals the body as empty text, so what was typed is not kept; a dismissed one cannot be reopened. The database binds sender and decider to the session account. A Read sender sees only their own; caps of 5 open per sender per cable, 20 per sender and 200 per design. Orphaned corrections (cable removed) list on the Corrections waiting page with Dismiss only. A send and a dismissal go on the organisation's chain (`correction_sent`, `correction_dismissed`, migration 0302); decided rows are cleared 365 days after their decision by a daily sweep (`corrections::sweep`, migration 0145; the period is the owner's to change).
- **Verify counts, the server store (ADR-0094; VER-1; server and client API; the screens are the next entry; migration 0082).** A count is one run of Verify over a room, rack, store or site (a site is its `premises:` node), with its scans: what a camera or a person read, the bucket the client put it in (found, elsewhere, unknown, repeat) and the node it matched. Two tables, `verify_counts` and `verify_scans`, sealed under the organisation content key like corrections and never graph nodes. Anyone with Read starts a count, adds scans (any reader may add to an open count, so two people can split a room, up to 2000 per count) and finishes their own; someone with Draw finishes any, and accepts or dismisses a finished one, their own included (r29 q2). A dismissal re-seals the note and every scan's text as empty. A Read starter lists and opens only their own counts; Draw sees every open and finished one and the newest 100 decided. `GET .../verified` gives, for each node, the newest found or elsewhere scan of an accepted count (when and who). Routes under `/organisations/{o}/designs/{d}/`: `counts` (GET, POST), `counts/{id}` (GET), `counts/{id}/scans`, `/finish`, `/accept`, `/dismiss` and `verified`; the client wrapper is `client/src/api/counts.ts`. The database binds starter, scanner and decider to the session account. Caps: 5 open per starter per design, 50 open and 200 open or finished per design. A scan's text is refused if it starts `WIFI:` or is a credential in device syntax, but it is NOT run through corrections' bare check, which refuses every Fathom label (`counts.rs`, `clean_read`): so a bare run of 24 or more letters and digits is accepted. Known limits: no chain entry for a count or decision, no retention clean-up of decided rows, no accepting of chosen rows yet.
- **Verify screens (ADR-0094; VER-2 and VER-3; client only, no server change).** On a phone, the Scan sheet has a count mode (`components/verify/`): each read is matched in the browser, in the decision-8 order (a Fathom label for this origin and design, then a serial on a Chassis, Card, PowerSupply, PassiveNode or StockItem), put in found, somewhere else, not in Fathom or already counted by the pure `classifyScan`/`makeCounter`, and posted with its bucket; a failed post says so and keeps nothing. Finish lists what the scope expected and the count did not see; a store expects only stock items with a serial, since a counted pack ("37 blue leads") cannot be scanned (sign-off r30). A count starts from Inventory's Where bar ("Verify here": the chosen rack, else the site), a rack's page, a store's page, or an offer beside a scanned rack, bin or door label (a door is "Verify this closet": a `site` count of the closet's own design); a person with a count open gets "Count it in <scope>" for a label opened from the Camera app. Scopes are rack, store and site; `room` is not used, as a Room lives in the building's design, not the closet's. Inventory has a **Counts** entry (third group): counts waiting for review, the person's own open counts (Keep counting, Finish) and recent decisions; a count's page lists Found, Somewhere else (where the records put it now, with Open it), Not in Fathom (the read text, staying listed until Unsorted exists) and Not seen (expected minus found or elsewhere, worked out at the desk: the server has no "missing" bucket). Someone with Draw ticks rows and picks Accept ticked, Accept all or Dismiss; a reader sees their own count read-only. Accepting writes notes as ONE undo step called "accepted the count of <scope>" ("Seen in <scope> on <date> by <name>" for somewhere else, which does not move anything because that would mean guessing a U position; "Not seen in the count of <scope> on <date>, counted by <name>" for a missing mark, until "queued for removal" exists), saves it, and only then calls the server's accept at the count's version; a count someone else decided first is not applied again. Notes hang off the Device, Rack, Cable, Port or stock item, a card or supply on its chassis's Device, a shelf or panel on its rack, and a store or a passive thing on a wall takes none, so its row cannot be ticked. **Last verified (VER-4)** is a column on Devices and Racks (offered in the column menu, not shown by default) and on each stock item, and the filter fields `verified<2026-06-01` and `verified:never`, read from `GET .../verified` once per design and again after a count is accepted here (`inventory/lastVerified.ts`, laid over the lists, never written to the design); a date field in the query language now takes `< > <= >=` against a `YYYY-MM-DD` date, custom date columns included, and a person who cannot read the counts sees a blank cell, never "Never". The screens are proved by `scripts/drive-phone.mjs` against the harness's in-memory stand-in for the counts routes, and the whole flow against the REAL server and PostgreSQL by `scripts/drive-verify.mjs` (a rack and two devices with serials; a count at 390 px with one read found, one not in Fathom and one repeat; Finish; accepting the Not seen row at a desk; the note, one Undo, the count listed as decided after a reload; Last verified and `verified:never`). That drive does not cover Somewhere else, which `drive-phone.mjs` does.
- **Receive and Unsorted (ADR-0094; VER-5; migration 0120; schema 0.44).** On a phone, Inventory's **Unsorted** entry (third group, after Counts) has "Receive into <the Where scope>", which opens the Scan sheet in receive mode (`components/receive/`): every read is kept at once as an Unsorted entry (what was read, where, who), and each row takes up to two photos and a note. Photos are redrawn in the browser through a canvas as a JPEG under 1 MB, so only the pixels are sent, not the camera's metadata, and the server takes only a JPEG and rewrites it without Exif, GPS, XMP, ICC, comments or anything after the image (`jpeg_clean.rs`, fuzzed), and the first one asks first: photos are sealed but not checked for passwords. "No label? Keep it by a photo" keeps an entry with no text. Accepting a count moves its Not in Fathom scans into Unsorted and re-seals the scan's text empty. At a desk, someone with Draw ticks entries and sorts them: all become one kind, or each row picks device to place, spare or part, with the serials filled from what was read; one undo step called "sort N from Unsorted" makes the devices (named, numbered if several, serial on the chassis, note, photos on a "Photo" doc, pinned on the canvas, no model yet) and the stock items (spare = part `device`, with model, store and bin), and only after the save does the server mark the entries sorted, empty their photos and record what each became. Discard re-seals what was read, the note and the photos empty. Server: `unsorted.rs`, two tables `unsorted_entries` and `unsorted_photos`, sealed under the organisation content key like counts, RLS forced, no DELETE, the database binding adder and decider to the session account; routes under `/organisations/{o}/designs/{d}/unsorted` (GET, POST), `/sort`, `/discard`, `/{entry}/note`, `/{entry}/photos` (POST raw bytes) and `/{entry}/photos/{slot}` (GET); client wrapper `client/src/api/unsorted.ts`. A Read user receives, adds photos and notes to their own entries and sees their own newest 200; Draw sees every waiting entry and the newest 100 decided. Caps: 500 waiting per design, 300 per person (an accepted count's Not in Fathom scans are not held to them, since its notes are already saved), 2 photos of 1 MB each, 200 MB of waiting photos per design, 100 per decision. Schema 0.44 lets a StockItem hold docs, so a spare keeps its photo. Proved against the real server by `scripts/drive-verify.mjs` R1 to R19. **An order arriving (VER-6, on INV-3's shipments):** an order on order or in transit offers "Scan serials as they come off", which opens Receive with the order (titled with it, "n of N scanned", into the order's store; `receive/useReceiving.ts`, `receive/receiveOrder.ts`); each entry keeps the order's `stock-item:` id inside its sealed body, and Sort takes a box from its order through `arriveAsDevice` (device to place, with the order's model) or `receiveStock` (spare or part, one off the order with its serial: `receiveStock` takes `count` and `serial`), all in the sort's one undo step; a box whose order has all arrived is made as any other. Proved by `drive-verify.mjs` O1 to O11. Known limits: no AI reading of a photo; Receive starts from the Unsorted page or an order, not the Where bar. **Scan on a phone with no barcode reader (VER-R, #400):** where the browser has no Barcode Detection API (Safari on iPhone), the Scan sheet, and so Receive, Verify's count and every Scan button beside a serial field, reads striped barcodes with Fathom's own reader: `crates/fathom-barcode` (no dependencies; Code 128, Code 39, EAN-13, UPC-A), compiled into the engine module as `OP_BARCODE` (about 21 KB of module), loaded without the dictionaries (`Engine.forReading`), fed the middle band of the camera frame at most 1280 wide (`components/phone/frameReader.ts`). A frame is untrusted: sizes are checked first, loops are bounded and one frame spends at most a fixed work budget; a read needs two lines to agree and passes each symbology's check, and refuses control and function characters, so GS1 box labels with several fields are typed. QR and Data Matrix are not read there; Fathom labels open from the Camera app. Proved by the crate's reference test (220 encodings from two independent encoders), its camera-like and fuzz tests (no wrong read), and `drive-verify.mjs` S1 to S4 (a canvas camera through the real video, frame grab and module).

**The canvas** (one canvas, detail by degrees; ADR-0060)
- **Racks and devices.** Opening a design reads the plain face (ADR-0049) and draws racks with rails,
  U numbers, hatched free runs, device boxes and ports that fade in toward the faceplate. Under 77.5%, where a
  number kept at 9px on the screen is taller than its row, only the even units are numbered (r149). Four camera
  stops: closet 87.5%, rack 100%, faceplate 200%, inside 300%. A stop picked from the zoom menu lands on what
  is selected, or on the nearest thing when the middle of the view is empty (`racks/zoomAim.ts`; r147), and
  the menu closes. Going in from the Closet stop with nothing selected, the Rack stop lands on the rack
  nearest the middle of the view: in the middle of the width, and of the room between the tool row and the zoom
  buttons, or with its top at the top of that room when it is taller (`cameraOntoRack`; r149).
  Ctrl+wheel or pinch zooms (max 400%), the
  wheel pans. They go out to 77.5%, or as far out as the camera has been on this visit, so a pinch from a
  fitted view starts where the drawing is (`geometry.ts` `wheelFloor`; r149). The opening fit and Fit to view
  keep what they frame, trays included, clear of the tool row, the zoom buttons and a sample's question card
  (`paddingClearOf`; r149). A design reopens where its camera was left (`design/resume.ts`), exactly, however far out, as
  long as that view still shows something drawn: a rack, a wall, a desk, a ceiling or a box on the open canvas
  (a rack only, before r149). From
  there the pill's + and − move the drawing (before r147 they changed the number only, for the whole visit;
  `drive-sample.mjs` checks it). Placing snaps to a unit and refuses an overlap with a shake. Every change saves: one in
  flight, the latest queued, a refusal shown and never rolled back. A rack's height is 42U, 24U, 12U or
  typed, refused below what is mounted.
- **Rear elevation** (ADR-0050): every rack has front and rear; supplies are parts in slots with their own
  serials; *single-fed* and *one fitted* are derived. Racks have a row and bay. A rack dragged by hand (with the
  Select tool, r167) keeps its
  place (its `LayoutPin`, saved as seen from the front, mirrored when the row shows the rear; undo returns it
  to its bay slot; ADR-0074 decision 5, `scripts/drive-rack-place.mjs`). A read-only viewer's drag lasts the session.
  A dragged rack carries its devices, shelves and cables at every frame, at the pane's edge too, where the
  view pans by itself: nothing else slides to its place while anything is dragged (`data-node-drag`,
  `drawing.css`), a node that has only moved keeps the size React Flow measured, so its cables are not taken
  off the page while it is measured again (`drawing/movedNodes.ts`; a dragged device's too), and the drag
  tells the settled view where the camera is, so the rack's own cables are not cut to stubs
  (`drive-sample.mjs` checks all three; before r149 the devices trailed the rack by up to 50px, and its
  cables blinked while it moved and were gone at the edge).
- **Spot unknown** (#295, schema 0.51). A device can be in a known rack at an unknown unit (`MountedIn` with no
  `position_u`; `commands.ts` `mountSpotUnknown`). It draws in a dashed "Spot unknown" strip under the frame
  (`geometry.ts` `spotStripTops`), takes no unit, and is kept apart in `RackView.spotUnknown`; `view.ts`
  `rackDevices` is everything in a rack and `rackSpot` says where. Dragging it into the frame sets its unit, one
  undo step. Import puts a row with a known rack and a missing, taken or too-small unit there.
- **Shelves, surfaces, sketches** (ADR-0051): shelves take units and slots; devices fix to a wall, floor,
  desk, ceiling or board. A closet's walls, desks and ceilings stand in columns beside its racks, tallest
  first, each at least as tall as the tallest rack there, or 42U with no rack (`drawing/rows.ts`
  `panelColumns`; r149). A device with no model carries ports typed by hand and says so. Outlet boxes and
  panels get pass-through pairs and a lit path.
- **Cables.** Bundles fan open on hover; a hovered or selected cable lights its whole path; a cable leaving
  the closet ends in a dashed portal tray. PSU inlets on the rail. Ports sit at catalogue row and column;
  cables leave a port's own edge. At 200%+ a bundle splits with port labels.
- **Free boxes, lines, areas** (ADR-0060 step 7, schema 0.13). Small ink circles on a selected free box
  draw a line or add a dashed box. Marquee select, copy, paste, duplicate, alignment guides, arrow-key
  nudge, an Align / Spread / Group / Label menu, labels and areas that carry what sits inside. Shelf grips
  set height and slots. Not built: line routing, a highlighted drop unit, touch marquee.
  A device whose rack spot is not known is a free box with its whole self (2026-11-02): an import row
  whose model is in the catalogue but whose rack or unit is missing, taken or too small keeps the model
  and its ports ("No rack spot"); every device an import or Inventory adds without a place is pinned on
  the canvas right of the racks (`racks/canvasSpots.ts`), so none is drawn nowhere; a racked device's
  menu has "Take it out, place it later"; and a free box's menu offers swap model, firmware, cards and
  ports like a racked one. Not built: "in this rack, spot unknown" (`MountedIn.position_u` is required).
- **Look switch** (ADR-0061): Rack (faceplates, dressed cables) or Diagram (plain labelled boxes, square
  lines in sheath colour, view-and-select). Kept per browser, account and design (`drawing/look.ts`). A
  cable whose far end is off screen draws as stubs ending in a tag that pans to it (`drawing/stubs.ts`).
- **Back button** (ADR-0068 §2, `components/racks/JumpTrail.tsx`, `jumpTree.ts`): one "Back to ..." button over the
  canvas, with a ▾ beside it that unfolds a tree of where you are inside the design (design, rack, shelf,
  device, close-up or open, port; each line a name and a kind word, the current one marked "you are here";
  past six levels the middle folds to "N more"). Containment, not history; no site or room line because
  the client document has none. No Forward button: Alt+Right and the mouse's forward button still go forward.
  Esc or a click outside folds the tree; a click on empty canvas only folds it and leaves the selection as it
  was (the next such click clears it as usual).
- **Equipment list** (the "Equipment" tab on the right edge; it opens by itself on a design with no
  devices only until the person closes it once on that design (kept per browser, account and design,
  `design/resume.ts`), after which opening that design leaves it shut; the empty canvas has an **Add
  equipment** button that still opens it, ADR-0068 §3): search, headings Common / On a wall / Exact models; click
  or Enter adds where there is room. Common devices arrive named (router-1) with a role.
  **Not here? Describe it** (r15-f1, `components/describe/`): rows of ports (copper, SFP, SFP+, SFP28,
  QSFP28, console, power; how many; which face), the faceplate drawn per face as you go. Faces are
  front, rear, left, right and top (schema 0.22, `PhysicalPort.face`; the catalogue format reads the
  same five). Use this model adds the device named from its description (nuc-13-1) with hand-typed
  ports, one undo step, and keeps it in this browser under **Your models** at the top of the list.
  A side or top port draws in neither rack elevation; the opened device shows every face, captioned.
  Not built: PoE marking (no schema field), a model kept on the server for the whole organisation.
- **Swap a device's model, keep its ports** (sign-off r28-swap, defaults pending the owner's pick).
  "Swap model…" on a device's Details tab (`document/swapModel.ts`) keeps the device and every port the
  new model has by name, same face first; a kept port keeps its cable, tie and notes. A port the new
  model lacks goes and its cable stays as a loose end in Missing links. The serial is cleared; in a rack
  the box keeps its bottom unit or refuses. Also gives a hand-typed box a catalogue model. One undo step.
- **Right-click menus** (sign-off r58): a device has one grouped list (Look, Work on it, Copy, then Remove
  apart), the same on right-click, in its panel's ⋯ menu, in Ctrl K and on Inventory rows; what cannot be
  used yet stays, greyed, with the reason, and keys come from the shortcuts table (Cmd on a Mac). It
  includes Show in Inventory, Swap model, Add a port, Open in Termix, Copy link and Print its label. A
  device on a shelf or a wall gets the same panel and menu as a racked one. A rack, a shelf and a wall
  always list Remove, greyed with what is still on them until they are empty (one undo step); Delete and
  Ctrl K's Delete do the same on a selected one. A wall clicked on its face opens a small panel (name,
  what is on it, cable runs). Empty canvas offers a 42U, 24U or 12U rack, or a wall. A reader gets Details.
- **Whose the arrow keys are** (`shell/keyOwner.ts`). The drawing listens on the whole page, so a thing picked
  with the pointer is nudged or removed with no press on the drawing first. An arrow key, Delete or Backspace is
  not the selection's when it is pressed on a button or a list outside the drawing that used the key itself (the
  Back list moves its own line) or that the keyboard reached with Tab, or while a menu or a dialog is open from
  one. A press with the pointer, or a thing picked in Search, gives those keys back to the selection, and so does
  closing the menu. Under a dialog that covers the page they are nobody's. The card beside a selected thing is
  the selection's own and does not count (`data-selection-card`). An opened device keeps its Delete the same
  way. With the focus on the drawing, or on nothing, the keys are as they were (`drive-undo-notes.mjs`,
  `drive-back-tree.mjs`, `drive-open-device.mjs`).
- **A pick is answered once** (`racks/focusRequest.ts`). A thing picked in Search, or shown with Show on rack,
  is selected and brought to the faceplate stop, and a device is opened. That answer is given once for each pick:
  a later change to the design, an Undo included, selects nothing and opens nothing again. Before, every change
  after a pick took the selection back to the picked thing and opened its drawer (`drive-undo-notes.mjs`).
- **Enter selects what the keyboard is on** (`drawing/nodeKey.ts`). React Flow puts every device, rack, shelf, wall
  and cable in the Tab order, and its own Enter marks a thing selected in its store only. Enter on one now makes
  the selection a press does and opens Details on it, as a pick in Search does; Shift and Enter adds a racked
  device to what is picked. Space is left alone: on the drawing it is held to pan. A band of several cables and a
  tray select nothing. Escape clears the selection and, for someone going through the page with Tab, leaves the
  ring on the thing, where React Flow took the keyboard off it. In the Diagram look Enter selects a box's device
  and a line's cable. The words read out after a thing's name say the key and nothing else (`KEYS_SAID`), in
  place of React Flow's, which offered Space, moving and deleting. A row, a band of several cables and the cables
  that leave the room, which Enter does not select, are read without them. The key is a row of the shortcuts
  table (`select-focused`). `drive-undo-notes.mjs` and `drive-sample.mjs` drive it.
- **The keyboard's way round the drawing** (r159). A device on a wall, a desk or a ceiling takes a Tab stop, right
  after its wall and left to right (`drawing/ownStop.ts`), and Enter selects it as a press does; a thing on a shelf
  was already a button. The row label and the cables that leave the room take none, since Enter does nothing on
  either; the buttons on them keep theirs. A thing inside a node that Tab lands on is brought into view clear of
  the tool row and the zoom buttons, as React Flow does for a node. **G** takes the keyboard to the drawing: to the
  selected thing when it is drawn, or else to the first rack (`drawing/toDrawing.ts`, `to-drawing` in the
  shortcuts table, so the sheet lists it). In the sample that is 1 press where the first rack was 25 from the top
  of the page. A pressed port stands on a square of ink, with a hairline of the page's colour round it
  (`drawing/PortPick.tsx`), whether its card or Details is showing; a selected cable's two ports keep their ring.
- **Things on the drawing say their names** (`drawing/thingSays.ts`). Everything on the drawing that takes the
  keyboard has a name for a screen reader, handed to React Flow as `ariaLabel`. A device says its name, what it is
  and where it is ("router-1, router, Rack 1 U10"); a rack its height and the units in use; a shelf and a wall
  what they hold; a cable its own label and its two ends by device and port ("Office run, switch-1 port 7 to
  switch-2 port 1"), with an end outside the room or not connected said as that; a band of several cables how
  many it stands for; a box, a label, a note, an area and a line on the open canvas their own words. The kind of
  thing is read in place of "node" and "edge" (`SAID_AS`). Before, React Flow's own words were no name at all for
  a device, a rack, a shelf or a wall, and "Edge from" and two ids for a cable. The Diagram look's boxes and lines
  have the same names. A device on a wall takes a Tab stop of its own (r159) and says its name and what it is; a
  thing on a shelf is a button of its own and says its name. A cable's two ends, a band's two devices and the things on a wall are
  read in name order, a number in a name by its value ("switch-2" before "switch-10"), an end outside the room
  last: the design keeps no order of its own for them, and read as it holds them, two things made in the same
  millisecond came out either way round, so a design and its copy named the same cable differently. A shelf's
  things are read in the order they sit. The names were read back from Chromium's accessibility tree, not
  listened to with a screen reader; an area and a line on the open canvas were not read back. `thingSays.test.ts`
  holds the words; `drive-sample.mjs` reads them in both looks.
- **A port says what it is, wherever it is drawn** (`drawing/faceplate.ts` `portSays`). A port's button has one
  set of words as its tip and as its name for a screen reader: the port, its connector, where it sits on the
  plate, an optic or an empty cage, and cabled or free. On a wall and on a shelf a port is drawn in a plain row,
  so where it sits is left out. Before, such a button had its label alone as a name ("1") and no tip. A wall
  port's tip follows its picture: the row is not drawn until the camera is past the Rack stop, and until then the
  port has no tip and is out of reach (the next entry), as a rack port is until its glyph is drawn. An inlet on a
  wall has its tip on the button too: its slot, and fed, fitted with no lead, or not fitted (`drive-sample.mjs`
  reads the wall's; the sample's shelf draws no ports, so the shelf's are held by `ShelfPlate.render.test.ts`).
- **A device on a wall answers as one in a rack does** (`drawing/SurfaceNode.tsx`, `drawing/ownPress.ts`). A wall,
  a desk and a ceiling keep a press on one of their things to themselves, and the quick card, which listens on
  the document, never heard it. Such a press is now sent on to the card by name (`ownPress`). The card says what
  a rack device's says: its kind, its name, the management address to copy, the model, where it is and how many
  of its ports are cabled (`quickCard.ts` reads the device's record wherever it sits, and the peek has the same
  rows). A double-click opens it, as it opens one in a rack, and the card says so. It once doubled the zoom: the
  device's box is now marked `nopan`, which keeps the canvas from taking the double-click as its own. A drag that
  starts on a device on a wall no longer moves the view for the same reason; one that starts on the wall itself
  still does. Selected, a thing on a wall has the four corner ticks; it had no mark. A device on a wall or a shelf that is picked in Search is brought into view
  at the faceplate stop (`Drawing.tsx` `showRequest`): the camera once went to that stop about the middle of the
  view and left the device off the screen. Until a wall thing's ports are drawn they are out of reach
  (`.drawing-surface__port-row--undrawn`): no Tab stop, no press, nothing read out, and a press there is a press
  on the thing. Each once took a Tab stop, and a press where one was selected the port and took the camera to
  the faceplate stop. The inlets of a thing on a wall are marked the same way, by the style sheet's rule; no
  design to hand has one, so that is not seen in a browser. `drive-sample.mjs` drives the card, the mark, Search
  and the ports.
- **A port answers when it is drawn, and only then** (`drawing/ChassisNode.tsx`; `drawing.css`
  `.drawing-chassis__ports--undrawn`). Below the 125% band a rack device's ports are not drawn, and they are now
  out of reach as well: a press, a pointer at rest, a right-click, a double-click or a drag where one lies is the
  device's. Each once took the pointer unseen: a press there got a port's card, a double-click the port's panel
  and the faceplate stop, and a drag from a free one drew a cable out of it. They keep their place, so every cable
  ends where it did (the cables' ends were read before and after and are the same). Drawn, a pressed port sends
  its press on to the quick card (`ownPress`), in a rack, on a wall and on a thing opened beside its shelf; it
  once kept the press. Far out, a cable's coloured end on a plate stands for its cable when pointed at (the entry
  after next); a press there is the device's.
- **On a wall a cable gives way to what it is drawn over** (`drawing/cableYield.ts`, `drawing/CablesYield.tsx`;
  `drawing.css` `[data-cables-yield]`). A wall, a desk or a ceiling is one node under every cable, and a cable
  ends on its own port, so a cable's wide unseen hit stroke took the pointer wherever it ran over a port, a device
  or a board's name there: pointing lit the cable and showed its peek, a press selected it, and a double-click
  opened its panel. While the pointer is on such a thing the cables now give way: the drawing is marked, the style
  sheet takes the pointer off what a cable draws and off its hit stroke, and the hover, the press, the menu, the
  double-click and the drag are the thing's, as in a rack, where a device is drawn over the cables. A cable's
  tags, badges and tie grips stay in reach. Along the rest of its run a cable is pointed at and pressed as before,
  and it lights as soon as the pointer leaves the thing. A press that no pointer movement came before (a finger, a
  click straight after the camera moved) lands on the cable, which passes it on to the thing under it as the same
  event at the same place (`passToWallThing`); the same for a double-click and a right-click. Not done: a band of
  cables over a wall thing does not fan out again until the pointer moves. `cableYield.test.ts` holds the rule;
  `drive-sample.mjs` drives a covered port of the desk's switch with the pointer, a right-click, a double-click
  and a tap.
- **Far out, a cable's coloured end stands for its cable** (`drawing/cableEndSpot.ts`; `ChassisNode.tsx`
  `CableEndSpot`). Below the 125% band each cable ends on a rack device in a coloured square where its port is.
  The square is part of the cable's drawing, which lies under the device, so pointing at one said only what the
  device is. The device now lays an unseen spot over each of its cabled ports while they are not drawn, beside the
  port and never in it. Pointing at a spot whose square is drawn lights the cable at once and, after the usual
  pause, shows the cable's peek: where it goes. In the Faded style that is its whole run. A press, a double-click,
  a right-click and a drag there are still the device's (`thingOf` does not know the spot; `targetOf` does), and a
  finger, which has no hover, lights nothing. A spot with no square (the cable is hidden, runs in a band, is cut
  to a stub, or is a power lead that goes to the rail) says what the device says. So does a spot whose square
  goes from under the pointer: off an open band and onto one of its ends, the band closes, the cable is no longer
  the one pointed at (`cableHover.ts` `cableGone`) and the peek is the device's (`PortPeek.tsx`
  `targetWhenShown`). `cableEndSpot.test.ts`, `cableHover.test.ts` and `ChassisNode.render.test.ts` hold it;
  `drive-sample.mjs` drives both kinds of spot and the way off an open band.
- **A shelf and the things on it answer like a device in a rack** (`drawing/ShelfPlate.tsx`; `Drawing.tsx`
  `onSelectOccupant`). A press on a shelf gets the shelf's card: where it is and what is on it. A press on a
  device on it gets the device's. Such a press selects and leaves the camera where it is. It once glided to the
  faceplate stop: far out the thing left the pointer, the second press of a double-click missed it, and nothing
  opened. A double-click now opens the device, on a shelf and on a wall (`doubleClick.ts` `holderDoubleClick`);
  anywhere else on a shelf's tray it steps into the shelf as before. At the faceplate stop the selected thing
  still opens beside its shelf. A passive thing on a shelf (a splitter, an outlet) has no card of its own.
  `keepInView.ts`, which panned to show the opened box after the glide, went with the glide.
- **Where the quick card hangs** (`drawing/quickCardPlace.ts`, pure; `QuickCard.tsx` reads the boxes). Right of
  the thing on a dotted line, or left of it when the canvas has no room on the right. A thing on a shelf hangs it
  off the end of the shelf. A port hangs it off the end of its device, with the line running back to the port, so
  the ports beside the one pressed stay in reach; where the device is wider than the canvas the card stays beside
  the port. The card is hidden only while the end its line starts from is out of view. A thing whose right end
  lay past the edge of the canvas once had its card placed on its left and then hidden. `drive-sample.mjs` drives
  the ports far out and close in, the shelf, both double-clicks and where the card hangs.
- **A press at the edges of things** (sign-off r167; `drawing/ownDoubleClick.ts`, `drawing/cableMeant.ts`,
  `drawing/dragLost.ts`, `buildDrawingNodes.ts` `racksStay`). Five things a double-click or a drag got wrong where
  one thing meets another. The line that says how many cables cross (`.drawing-cable-crossing`) sat at the height
  of the zoom pill, which lay over its middle; it sits above the pill now, as the empty design's note does. At a
  crossing a press showed the card of the cable the pointer picked and a double-click opened Details on the one
  on top; both now mean the one picked (`cableMeant`). The hover card there described the cable on top while
  another was lit; it is the picked cable's as well (`PortPeek.tsx` `cableShown`, read from the crossing line's
  `data-picked` and `data-among`). A double-click on a thing never zooms: React Flow zooms on
  a double-click wherever a drag would move the view, which is every thing that cannot be dragged (a Diagram box,
  a rack under the Pan tool, a device in a save from History), so the thing is marked `nopan` for that
  one event and no longer, and a drag that starts on it still moves the view. A wall's bare part is ground and
  still zooms, as bare canvas does. With the Pan tool, which the canvas opens with, a drag that starts on a rack
  moves the view and the rack stays; the pointer there is the hand bare canvas shows. A device in the rack is
  picked up under either tool, and the Select tool (V) moves the rack as before; its hint says so
  (`shell/hintWords.ts`). A dragged rack or rack device
  follows from where it was pressed: React Flow begins a drag at the first move past its threshold and measures
  from there, so the thing trailed the pointer by that first step, and far out, where the step is more than half
  a rack unit, a device brought back to where it was pressed landed one unit off (`dragLost` adds the step back).
  Not done: a drag that starts on a shelf or on a device on a wall moves neither the view nor the thing, and with
  Space held a drag that starts on a rack or a device moves the thing. The hover card follows the pick only where
  the cable under the pointer is one of those the crossing counts, so at the outer edge of a cable's unseen stroke,
  where `cablesUnder` no longer reaches that cable, the card is still the one under the pointer. The unit tests
  beside each file hold the rules; `drive-sample.mjs` drives all five and the hover card, and
  `drive-rack-place.mjs` picks the Select tool before its drag.
- **The arrow keys go through an open menu's rows** (`shell/menuKeys.ts`, wired in `shell/Popover.tsx`, so in every
  menu the bar opens: the design's, Sample, Doing, the account's, the lens's, Layers, Look, Views and the zoom
  stops; and in the ⋯ of the It's down panel, the one panel head that has rows). Down and Right step on, Up and
  Left step back, and both go round at the ends; Home and End go to the first row and the last. From the button
  that opened the menu Down goes in at the top and Up at the bottom, and no other key goes in. A field keeps its
  arrows. The right-click menu had Up and Down already (`drawing/ContextMenu.tsx`).
- **A menu, finished for the keyboard** (`shell/Popover.tsx`, `shell/menuKeys.ts`). Opened from the keyboard, a
  menu starts with the keyboard on its first row (`pressedByKey`: a click with no click count); opened with a
  press, the keyboard stays on its button. It closes when the keyboard leaves it and its button (`focusLeft`),
  where it once stayed open over the page; going nowhere, as on a press on the menu's bare edge, is not leaving.
  A greyed row is marked `aria-disabled` and not `disabled`: Tab and the arrows reach it, so the reason written
  in it is read, and a press or Enter on it does nothing and leaves the menu open (`pressRow`). It is drawn as
  before, faded to 45%; with the keyboard on it, it is drawn whole in the muted colour, so that its focus ring
  is whole (`shell.css`). Its words and its reason are read apart ("It's down, select a device first": `rowSaid`, the row's
  `aria-label`); read from the row itself they ran together. The ⋯ of a device in Details is a list of its own
  (`drawing/Editor.tsx` `DeviceMore`) and has the same three: first row from the keyboard, the arrows through
  its rows, shut when Tab leaves it. `drive-sample.mjs` drives Layers, Doing, Look, Views and the ⋯ list.
- **The shortcuts sheet and the keys agree** (`shell/shortcuts.ts`; `drawing/nodeKey.ts` `escapeClears`). The
  sheet says Esc clears the selection. In the Diagram look it did nothing; it now clears the selection there as
  it does on the Canvas. One Esc still puts away one thing: a menu or a dialog over the page, a hover card and
  the card beside the selection each go first, and a field keeps the key. The keyboard stays on the box it was
  on. Holding Space and dragging moves the view whichever tool is on. That is React Flow's own and worked
  already; it is now a row of the sheet (`pan-hold`, with no key spec, as the double-click to rename has none).
  `drive-sample.mjs` drives the Escape; `drive-shortcuts.mjs` drives the drag with Space held and reads the row.
- **One home for every control** (ADR-0091, sign-off r116, 2026-11-12). The bar is the same on Canvas,
  Diagram, Inventory and Sheet and holds Undo and Redo; the lens is in each view's tool row; the bottom
  pill is zoom only. One Back, first in the tool row, only when there is somewhere to go. Every right
  panel has one head (`shell/PanelHead.tsx`); the Trail is a tab inside History; Layers and Look are two
  pop-overs. A click gives the quick card when Details is folded and fills Details when it is open
  (`shell/clickAnswer.ts`); a double-click goes in (`drawing/doubleClick.ts`). Menus are shorter (device
  10 rows, rack 7, empty canvas 8) and ports, cables and portal trays have their own; Ctrl K still finds
  every action. The entries above and below describe r58 and r66 as first built; where they differ, this
  one is current. Inventory and Sheet have a Checks tab on the edge too (sign-off r120): the design's one
  engine and mirror live in `design/useDesignEngine.ts`, held by DesignPlace and shared by both places, so
  switching view never boots it again. There the panel stays folded until opened, has no Show, and a name in
  it opens that item's page (`inventory/elementRow.ts`). Firmware is a choice inside Plan a change (sign-off
  r120; see Maintenance plans) and stays in the panel's Firmware section and Ctrl K. The browser drive scripts were edited for the new layout but not run.
- **Quick card and peek** (sign-off r59, r66; `drawing/quickCard.ts`, `scripts/drive-quick-card.mjs`). A
  click on a device (or one of its ports), rack, shelf, cable or free box also puts a small card beside
  it on a dotted line: what it is, its name, the management address with Copy, model, place and ports,
  and Details, which shows the panel even when it was folded. A racked device, a rack, a shelf, a device on a
  shelf or a wall, a port once it is drawn and a cable get the card. A cable's line keeps its press to itself,
  so it sends the press on by name (`ownPress`), with the cable the pointer picked where two cross; a cable once
  got no card. In the Diagram look a box gets its device's card and a line its cable's (`PortPeek.tsx` `THINGS`);
  a box's card leaves out the double-click line, since a box has no inside there. A shelf's card ends
  "Double-click to open the shelf", as a device's ends "Double-click to open inside" (`quickCard.ts`
  `OPENS_HINT`). A passive thing on a shelf or a wall gets none. The card follows the camera and goes on Esc, a
  click on empty canvas, a double-click anywhere but on the card, or a drag. A double-click on a word in the card
  selects the word. One on a device's name puts the card away as the name box opens, so the first Esc after it
  closes the box: the name keeps its double-click to itself, so the card hears it on the way down. `drive-sample.mjs`
  drives the cable's card, the crossing, the Diagram look, the shelf's line and the name box. A pause over a thing shows a peek card. The pause has to
  be the person's: after a press, a key or the wheel nothing shows until the pointer has moved, so what a
  gliding camera brings under a resting pointer puts up no card (r149).
- **Shelves** (r56, `scripts/drive-shelf-room.mjs`). A shelf draws as a tray: hairline sides, an ink lip
  the things stand on 2px clear of, its name as a caption, names whole, what does not fit folded into one
  "+N". A double-click, **Open shelf** (right-click or panel) or the "+N" opens the shelf drawn twice,
  lined up (sign-off shelf-view, answer C, schema 0.40): a strip seen from above (at half depth, 300 mm
  deep) over the shelf seen from the front between the rack's posts, to scale. Dashed lines join each
  thing's two drawings and pointing at either lights both. Each thing sits at its `SitsOn.x_mm` and
  `SitsOn.y_mm` (back from the lip), or is packed by slot along the front until someone drags it; a writer
  drags it left or right in either view, or back and forward in the strip (snapping to neighbours and 10 mm
  steps, Alt to place freely, arrow keys too) and the slots follow the order. A box is the catalogue's
  `size_mm` when its model records one (solid edge: ten desktop models so far) or a guess from its ports
  (dashed edge). Cables hang from
  their ports with the restored physics (`drawing/cablePhysics.ts`) and swing after a move; one leaving
  the view runs up or down the nearer post to a tag. **Front, Right, Back and Left** walk round it (version
  3): from an end the shelf is 300 mm across, the strip turns with the view, and side ports show there.
  A writer runs a cable by clicking a free port, then the port at the other end on any side. An AI
  connection reads and may propose `SitsOn.x_mm`/`y_mm` (layout), and an AI idea the ideas panel shows is
  drawn on the shelf as it would leave it, in the plan colour, with dragging off until it is accepted. The bar's
  path and Esc lead back out. Each rack line is drawn once
  (a shared edge between stacked devices is one line) and a device's name sits level with its U number.
- **The panel** (r57, r60, r65). Its foot sits on the bottom edge on every tab; inside an opened device
  it says **Back** instead of Open inside. It ends with **Also in**: the plans that touch the device, its
  open checks and AI ideas about it. Details' sections after Device and Location can be hidden and
  reordered (kept in this browser; Management cannot be hidden). Connections lists six and Show all. A
  design reopens on the place and panel tab it was left on; Esc closes only the top thing (with Search, a
  sheet, a dialog or a menu from the bar over the page the Esc is that thing's, and a device's card behind
  it stays; r149. Before the menu was counted, Esc put away the card behind an open menu and left the menu
  open; `shell/clickAnswer.ts` `openAbove`, `drive-sample.mjs`). Names of
  devices, ports, racks and cables in Plans, Checks, History, It's down and Trace select the thing.
- **Model suggestion** (`document/guessModel.ts`, `scripts/drive-model-guess.mjs`). A box typed by hand
  is offered one catalogue model when its platform, notes, port names or cable labels name it, or a
  vendor hint fits with every typed port kept ("Looks like the Arista DCS-7050S-52", with the reasons);
  "See what changes" opens the swap preview, and nothing is written until the person swaps. The swap
  pairs a typed `Et49`, `eth49` or `Port 49` with the model's port 49.
- **Open a device, paste a config anywhere** (ADR-0060 step 8). Right-click Open or double-click enters
  "jot mode" (`components/jot/`): the device large with its ports, equipment dragged in, cables dragged
  port to port, Config and Inside buttons, Esc out. Ctrl+V or Paste config runs text through the wasm gate
  (`components/paste/`) and shows a card: hostname, platform, interfaces, what the gate destroyed by kind
  (never values), attach to the same-named device or add a new one. Nothing is stored until you choose.
  Not built: replacing a device's capture; a cable to a free box on the full canvas.
- **The bench** (ADR-0102, `components/bench/`). Pull out a rack, shelf, wall, device or a picked group
  and they open together; Bring in… adds more by name; Turn round shows rears, inlets and a free box's
  sides; a cable drawn there is recorded as on the rack. Where things sit is never kept; Delete pushes a
  plate back and a lead in hand from it springs back. Driven by `scripts/drive-bench.mjs`.
- **Config drawer and inside stop** (ADR-0052): the gate runs in the browser; a driven run proves seven
  device-length credentials absent from every save body. The drawer shows the six rules, a black block
  where a value was destroyed and a lit port per built line. Readers see text only. Inside shows a
  firewall's zones, interfaces, policy rail, routes and tunnels, never a verdict.

**Inventory, notes, undo** (ADR-0053, 0058, 0059)
- Two places over one document: Canvas and Inventory. Inventory has a rail of kinds, a device grid
  grouped per rack, the Gaps section, one page as the editor, and Show on rack. A column is at least as wide
  as its head needs, sort mark included, so no head is cut (`inventory/headRoom.ts`; r149). Networks kind: VLANs,
  subnets, Docker networks with containers and published ports. A trunk's native VLAN (`VlanMember.native`,
  schema 0.51; EOS `switchport trunk native vlan` sets it) sends that VLAN untagged; untagged hosts on one
  VLAN-aware switch's plain trunks share one subnet row (`networks-derive.ts` `untaggedPlanes`). About 0.5 s to
  derive at 500 switches of 24 ports (was 1.2 s).
- **Docker from a paste** (MOD-8, #412). `docker ps --format json` lines or a compose file pasted on the canvas
  open a card: which server, one tick per container with networks and ports, then Add in one undo step. The Rust
  reader `fathom-ingest/src/docker.rs` (`OP_DOCKER_READ`) keeps names, ports and networks and destroys the rest
  unread, counted; a name with a control, invisible or direction-changing character (`is_unsafe_char`) is
  neither kept nor quoted, and a note quotes a network by the name kept, not its key; a second paste only adds. A host's panel lists its containers read-only. `scripts/drive-docker-paste.mjs`.
- **Guards** (code-structure review M9). A guard refuses one write; one set of tables in `fathom-workspace/src/guards.rs`
  (a row and a function each), run by the server where a change is applied (`heads.rs`, via `change_guards.rs`) and
  on an AI idea's change when it is built, and by the browser through `OP_GUARD_CHECK` (40, face 48) and
  `document/guards.ts`. Four kinds of row (the fourth, MOD-12, is a field of an edge). Field guards (a value set): a Wi-Fi ssid is 1 to 32 octets, not blank
  and holds no control, invisible or direction-changing character (`is_unsafe_char`, the list every name is held
  to, now in `fathom_ingest::redact` and re-exported by the server's `field_defs`); a hostname needs its domain.
  Edge guards (an edge added): a DNS server may not forward to itself. Node guards (`NODE_GUARDS`, a node as the
  design will hold it after the change): a hostname needs a live `ServedBy` or `RoutedVia` to a live thing, and a
  Site holds one hostname of a name, compared ignoring capitals (the schema's `[owner(Site), name]`). The design after
  a change is made by `guard_change` itself, on a copy of `before`, and only when the change reaches something a
  node row watches (`Watch`), so callers pass the same two arguments as before. A refusal quotes nothing of what it
  refuses beyond 40 characters with the unsafe ones filtered out; a refused hostname is not quoted at all. Only
  what a change writes is judged, so a design saved before a guard existed still opens and saves: a node guard
  judges a node only when the change or save creates or revives it, sets a field of it its row watches, or adds an
  edge its row watches. Tombstoning a hostname's own anchor edge is judged only when the thing it pointed at is left
  standing (a person unlinking); when that goes too, in the same change or before, as it does in the editor's
  remove-a-device cascade, the hostname is not judged, so removing a container or a device is never blocked by the
  names that pointed at it. A whole-design save (`versions?base=`, used by the floor plan and the live
  fallback) is held to the same rows over what it writes that the head does not already hold (`guard_save`, in
  `designs.rs`); the head is read only when the save holds a guarded kind. A new design created with a payload (an
  import, a copy) is judged whole against an empty head. A tombstoned item is judged when its value is new, and
  brought back (a change's revive, or a save that makes it live) it is judged as new; an edge whose ends change is
  judged again. In the browser every command that writes a guarded kind goes
  through `checkedDocument` (`document/guards.ts`); the Wi-Fi and hostname commands are the first two, and
  `hostnames.ts` holds neither the duplicate nor the anchor rule. A guarded
  field whose new value does not decode (a hostname with an accent, a label of 64) is refused as
  `value-not-valid`, with the scalar's reason in plain words, so no rule is copied into TypeScript; a whole save
  cannot hold one, for the design is read through the same decode before `guard_save` runs. A batch label made from
  a person's text (`add hostname …`, `add container …`, `add Wi-Fi network …`) is cut with `truncateUtf8` to the
  engine's 60 bytes. `docker.ts`'s and `networks.ts`'s rules are the next to move.
- **Wi-Fi networks** (MOD-10, #414; schema 0.47). A network lives in the design on its Site (a design with none gets
  one when the first network is added) and is linked from each access point that broadcasts it. A device's panel has
  a Wi-Fi section (`WifiSection.tsx`; open for an access point, router or firewall or when it broadcasts one):
  tick to broadcast, untick to stop, edit, add, remove from the design; each is one undo step
  (`document/wifi.ts`, checked by the Rust guards through `document/guards.ts` before it is applied, wired by
  `useWifiActions`). The IP plan's Wi-Fi tab (`WifiTab.tsx`, read-only) lists every readable design's networks
  grouped by VLAN (number and the IP plan's name for it, as on the panel: sign-off r-mod10-wifi), from `wifi` rows of the estate index (`estate_wifi.rs`, migration 0125) through the existing
  `estate/page` route with `kind: "wifi"`, so what a person sees is their readable designs. There is no passphrase
  field and the note is not indexed. `scripts/drive-wifi.mjs`, on `scripts/drive-lib/realServer.mjs`.
- **Public hostnames** (MOD-11, #415; schema 0.47). A hostname lives in the design on a Site (the device's, else the
  first; one is made in the same batch when there is none), is answered by a container, a published port or a device
  (`ServedBy`) and routed through a proxy container or device (`RoutedVia`, with TLS that ends there or passes
  through). Under each container in the host's Containers section its names are listed (`photos.example.net · public
  · via caddy, TLS ends there`), a proxy says `Routes 12 hostnames`, and an editor adds, edits and removes with one
  small form; a device that answers or routes a name has a Hostnames fold (`HostnamesSection.tsx`), which appears
  only then or when a person starts one. Each command is one undo step (`document/hostnames.ts`, Site and tombstone
  helpers shared with Wi-Fi in `siteOwned.ts`; `useHostnameActions`). The name is kept lowercase, compared ignoring
  case, and refused in Rust's words if it is one label or is not a name; it is never looked up. Docker labels are
  still destroyed unread, and hostnames are not in the estate index or Ctrl K. `scripts/drive-hostnames.mjs`.
- **DNS servers** (MOD-12, #416). A device or a container can run DNS servers (`DnsServer`: software, role, outside
  forwarders, a note); one forwards to another in the design with a `Forwards` edge, for every name or one domain,
  and serves zones (`DnsZone`, held by a Site, `Serves`). The panel's DNS fold (`components/drawing/DnsSection.tsx`)
  lists a device's own servers, and a container's sits under it in the Containers section; each server shows
  "Forwards to ruby (Pi-hole) for everything", "Forwards lab.internal to ...", "Forwards to 1.1.1.1, 9.9.9.9 · outside
  the design", the zones it serves, and, on the target, a quiet "ruby answers forwards from painite". A person with
  Draw adds, edits and removes them with small forms; a reader sees the lists without them. Writes are in
  `document/dns.ts`, each one undo step, through `checkedDocument`. The rules are Rust rows in `guards.rs`: a server
  may not forward to itself, one server of a software per device or container, no forward or served zone repeated, a
  zone name once per Site (capitals ignored), and a forwarder must be an address (a fourth table, `EDGE_FIELD_GUARDS`,
  holds the edge's `domain`). Removing a container or a device takes its servers. OPNsense's `config.xml` binds Unbound
  and dnsmasq when they are on, and Unbound's forwarders for every name; a per-domain forward and the DoT hostname
  are destroyed (`corpus/dict/opnsense/README-config-xml.md` §9). The AI reads DNS only at the addresses level.
  Not built: a forwarding-loop check, removing a zone by itself, the other platforms' DNS. `scripts/drive-dns.mjs`;
  the paste's servers are checked in `scripts/drive-opnsense-paste.mjs`.
- **Fits a tablet and a phone** (INV-6). `scripts/drive-inventory-polish.mjs` opens every kind and its first
  page at 1440, 768 and 390 px, light and dark, and fails on anything that runs off the side, a control with no
  name, a label cut without an ellipsis, two controls over each other, or a sentence outside its box. On a phone
  the tool row wraps (Find on its own line), Filter shows, and a prefix's addresses take two columns; an empty
  list's sentence stays in view however wide the columns are. Timings at estate size are in
  `docs/plans/inventory-baseline.md`.
- **Coming back finds it as left** (owner, 2026-11-02). Leaving Inventory or the Sheet for the canvas and
  returning keeps the list, filter, sort, Where, scroll, the open page and its tab, and Parts' On hand. Only
  something newly picked on the canvas is carried back (r60), opened over the same list. The Work tab keeps
  its filters for the session. `scripts/drive-keep-place.mjs` drives it.
- **The Sheet stays a spreadsheet** (owner, 2026-11-12; sign-off r127). On the Sheet a click only selects a
  cell; double-click, Enter, F2 or typing edits any editable cell, the name too. A row's page opens only from
  the small ↗ in its first cell or Ctrl Enter. Inventory keeps its list, where a click on the name opens the
  page. After an edit closes, the keys go back to the grid. `scripts/drive-keep-place.mjs` step 5 drives it.
- **One edit of a cell is one change, and Esc writes nothing** (r151). Enter and Esc hand the keys back to the
  grid, which blurs the editor before the table has drawn again. That blur once committed a second time: on a live
  design an edit finished with Enter was written twice, so the first Undo after it took back nothing anyone could
  see, and Esc wrote what was typed (`inventory/DataTable.tsx` `closedRef`). `drive-inventory.mjs` drives Esc;
  `drive-first-design.mjs` drives one edit, one Undo, with a server behind it.
- **Notes** are nodes on a device, port or rack: pasted through the gate or stored as typed, and saying so.
- **Undo** is a new batch of reversing operations; only your own batches, and a colleague's later change
  refuses by name. The trail shows sealed and pending, with a comment on the next change. Each Undo goes one
  change further back and each Redo one forward; a new change leaves nothing to redo (`document/undo.ts`
  `undoSteps` reads both lists off the batches in order; `drive-sample.mjs` drags a rack to three places and
  undoes all three). Before r149 an undo was itself the next thing Undo took, so a design went back and forth
  between its last two states, and Redo could reach behind newer changes for an older undo. On a live design a
  field someone else has written since is left as it is and the press says so. That holds for a field the undo
  would write back, not for a thing it would remove: taking back an add once removed the thing with a colleague's
  later name or move on it and said only "Undone: device added", and is now refused by name (`conflict`,
  `removedByReversing`; `drive-first-design.mjs` drives it with two people). A step of which nothing could be
  taken back, or that was refused, is set aside while the design stays open (`stepsWithout`; r151): the press
  says why and that the next one goes a change further back, and the next press puts that sentence away. Before
  r151 the same step was tried at every press and nothing made before it could be reached. Both sentences name
  the person as every history does (`whoWord`) and the thing by its own name, never an id: a refusal reads
  "Nothing was undone: R1 was changed by Bob Roe since (added EX4300-48P to R1)" (`design/undoWords.ts`). A
  field left alone is called what its panel calls it, "the mgmt address" and "the name" (`panelLabel`).
  `drive-first-design.mjs` drives a skipped field and a refused step with two people on one design. The trail
  reads the same way: its Who column names people as `whoWord` does ("you", the name heard, "a colleague"), and
  What changed says the change and what it was made to, "Address changed · switch-2", "Cable connected · core-01
  and acc-01", "Undone: added sw-01" (`design/changeToast.ts` `historyPartsOf`). The whole account id and the
  label as recorded ("undo of set Device.management_address") show on hover, and a comment sits under its
  change. A press on a row opens the record behind it, for a keyboard and a touch screen: the whole moment with
  how far the clock is from UTC, the name or the reader's own address, the account id and the label as recorded
  (`racks/trail.ts` `recordLines`). The rows are one stop for Tab; the arrow keys, Home and End move between them
  and do not reach the drawing, which would move a selected device. A drag over a row still selects its words
  (`drive-undo-notes.mjs`). A save that drew nothing different is listed in those words, and one that edited one
  thing names it.
- **Trail filters, plan view and Put this back (sign-off d49).** The Trail panel filters by who, when, what kind
  (devices, cables, addresses, docs, plans, other), on which thing and under which maintenance plan
  (`racks/trailFilter.ts`); "N of M changes · Show on canvas" marks the matching things in the plan colour.
  A plan's view lists its steps with each step's window, the changes made under it, "Outside any step", and the
  outcome only as the plan's owner wrote it. A Steward on the design's folder sees "Put this back…" on a
  colleague's change, refused by name where later work depends on it (`document/undo.ts` `putBack`).
  Steward › Folders has "Hide the Trail panel from view-only readers" per folder, inherited below.
- **History trail follow-ups (r161).** A device with no name is told apart by where it stands, "an unnamed device
  in R1 U12" or "on Shelf A", in the trail, in Undo's sentences and on the "changed just after you" card
  (`document/liveDoc.ts` `ownName`; Undo's "taken by" leaves the place off, since the sentence says it). A refusal about a
  cable says what it joins, "the cable from core-01 to acc-01" (`elementName`'s `cableWords`). The trail
  draws 50 rows and "Show 50 older changes" adds a page (`racks/trail.ts` `trailRows` `limit`, `TRAIL_PAGE`); a row
  from another day shows its day (`rowWhen`). A greyed Undo or Redo is `aria-disabled`, so Tab stops on it and its
  hint says why; Search shows no keys beside a greyed one; the View only chip says an AI idea is on show when that
  is why; a refused Undo with the list of saves open is said in the live note and leaves the list. Undo's refusal is
  the narrower rule of ADR-0053 §3 (amended 2026-11-27): only what would take a colleague's work with it or write
  over it (`document/undo.ts` `laterHit`).
- **Tags** (schema 0.12): chips on devices, ports, cables, racks, premises, VLANs, Docker networks,
  containers; "Add tag" suggests existing ones; quick search finds by tag; tags are a Cables list group.
  Inventory has a Tags column and chip filter; typing `tag:edge` (or `Model:x`) in + Filter picks the column.
  Inventory › Tags (r111) lists every tag with its count, empty ones last as Not used, and renames or
  deletes one (one undoable change); suggestions and cable groups skip tags nothing carries.
  **Organisation tags** (sign-off d86, migration 0160, ADR-0059 as amended): Steward › Tags keeps the
  organisation's list, each tag with a one-line meaning and how many designs and things carry it (from the
  estate index), and lists tags found only in designs, to join the list or merge into one on it. Only the
  organisation's Steward changes the list; every member reads it. Add tag offers the list first, with each
  meaning, then the design's own, then "Add … to this design only". A rename, delete or merge reaches every
  design: one change each, built on the server (`fathom_workspace::tags`) and written in the Steward's name
  through the browser's own path; a design that refuses is named and keeps the old name. Inventory › Tags
  marks the organisation's tags and leaves their renaming to Steward › Tags. `tag:pci` in Ctrl K finds in
  the open design and, through the estate index, devices in every design the person may read.

**Saves, designs, scopes** (ADR-0054). A save names its base version; a stale base is refused naming both
numbers and nothing is written (the wash offers Reload). Draw can create a design, a steward of the parent
a scope. The server refuses credential-looking capture, note or doc text, re-checks the grant inside the
acting transaction, and caps a body at 1 MiB until the signature is checked.

**Checks** (ADR-0061 §5-6, #97, #103). The Rust engine runs in the browser (wasm) and checks the open
design against the written rules in `corpus/rules/` (addresses on a link, VLAN access and trunk,
cable media, link speed, one cable per port, single-fed power, single-cabled switches, and since
schema 0.41 telnet or plain-HTTP management, `sec.mgmt.plaintext`, read from Junos SRX and EX
`system services` and from EOS `management telnet`; EOS plain-HTTP eAPI is not read yet; and two
devices serving DHCP on one VLAN number, `ip.dhcp.two-servers-one-vlan`, read from Junos EX
`dhcp-local-server` with `vlans … l3-interface` and from EOS `dhcp server ipv4` under `interface VlanN`).
A rule binding may start from every node of a kind and walk on (`all:` with `via:`), which is how
that check sees every VLAN any server answers.
- A bar chip counts findings and opens a docked, draggable panel; severity is a word and a glyph, never a
  colour. Each finding has a **Why?** card: the plain reason, the fix, when it is acceptable, and a source
  note. A wrong drop is refused with a card naming the rule. Badges show for refuse and warn only.
- Checks load incrementally: about 19 ms per edit at 1000 devices against about 4.5 s reloading whole.
- Every rule's reviewer is `pending: Key Maker`, so Why? says "Source not yet checked by a person".
- The server runs no checks.

**Docs** (ADR-0061 round 7, #109, schema 0.14). A doc has a title, Markdown text and links, and is about a
device, port, cable, rack, catalogue model (shows on every unit) or the design. A "Docs" line in those
panels and a Docs button in the bar open the list. Markdown is a safe subset (no HTML, images as words,
http/https links with host). Pasted text goes through the gate; typed text is stored as typed; the server
refuses a credential in doc text. Files (PDF, image, text, 25 MB) hang off a doc: text is gated in the
browser and only the redacted copy uploaded; the server sniffs by content, refuses text still carrying a
password, seals bytes under the design key and serves downloads only. Images and PDFs (no PDF text
check yet) need a per-file confirm ("Add, it shows no passwords") and show "Not checked · image/PDF".
"Remove" takes a file off the doc (undoable); "Delete for good" (Draw) erases the sealed bytes, keeps
name, size and hash in the history, and fetch answers 410 (migration 0033). Not built: a Docs Inventory
kind, docs on maintenance plans.

**"It's down"** (ADR-0061, troubleshooting; schema 0.18, field keys 390-404): right-click a device, or the button on its page,
opens a side panel with the device's chain as a checklist (power, neighbours, link, port, address, gateway)
answered OK / Not OK / Can't tell, with Why? cards, an optional typed note, where the answers point and Also
affected. Plan a fix makes and opens a plan; Save as an issue puts it in the device's history and the
Inventory's Issues list (an Issue page per record). A saved, open issue can be picked up where it stopped
(r110): the checklist comes back with its answers, and each answer then saves to the issue as one undo step,
moving its "where the answers point" sentence with it. A read holder sees saved issues only; the server refuses
a credential in issue text. Logic: `components/troubleshoot/`, `document/issues.ts`,
`drawing/troubleMarks.ts`. Checked by `scripts/drive-troubleshoot.mjs`.

**Firmware** (ADR-0045, ADR-0064; schema 0.19, field keys 405-411; migration 0038). Inventory › Firmware
lists staged images (version, models, SHA-256, running, behind, plans) with upload; Inventory › Models sets
a model's chosen version and holds devices back with a reason. Check `fw.device.behind-chosen-version`
flags a device behind its model's version. "Plan a firmware upgrade" (Plan a change's Firmware upgrade
choice, the device panel's Firmware section, Ctrl K, or for every behind device) makes a maintenance plan with the vendor's steps for Junos, IOS XE, NX-OS or EOS; the
device fetches its image with a one-time link. The fetch step and the image page also offer **From Windows**
and **From Linux**: the same job by hand: over SSH (hash on the computer, `scp -O`, or for EOS the switch pulling
from you), on a USB stick, or by TFTP with a warning, each where the vendor documents it and each step
with its source (`firmware_by_hand.rs`). Fathom link is the default. On in compose by default; the download address and limits are set on Admin › Firmware (2026-11-01).
Upgrades Fathom has no image for (sign-off r55, schema 0.31, field key 542): the device page's Firmware
section takes the running version typed by hand, a **Numbering** (OPNsense, pfSense, RouterOS, Linux and the
image platforms) for a device no paste named, and for a device with no model target a version chosen for
the device itself (`Device.firmware_target`; a model's target wins). "Behind" now reads OPNsense, pfSense
(CE and Plus never ordered against each other), RouterOS and Linux (`version.rs`, each scheme with its
source; Debian's form is unsourced and says so). Such a device's plan carries written steps, picked by
platform or by **Steps for**: OPNsense, Debian, Ubuntu, TrueNAS, or Synology DSM (marked not checked:
Synology's pages would not load) (`components/firmware/kits.ts`). **Add to an existing plan…** puts an
upgrade into a plan still being planned; a plan is known as a firmware plan by its "Record <version> as
running" steps, not its title, so one plan can hold several upgrades, each fetch step with its own image.
Inventory › Firmware lists devices with their own chosen version under the images.
Hardening (sign-off r62, r70, r71; migrations 0059, 0060): each upload works out SHA-256, SHA-512 and MD5
in one pass (MD5 shown, never compared), and once an hour the server re-hashes any image not checked for
seven days, marking one that changed or went missing. Every download re-hashes the file and refuses one
that no longer matches. Uploads run one at a time per organisation and three per server (429 with
Retry-After), an upload idle for two minutes is dropped, and a declared size past the organisation's or
server's total is refused before any bytes arrive. Those limits start from the settings file; **Admin ›
Firmware** (`#admin/firmware`) saves any of them, sets each organisation's ceiling and can lock it with a
reason, and **Steward › Firmware** (`#steward/firmware`) sets the organisation's own total under the
ceiling and its download address; every row is sealed and every change filed with before and after. Uploading,
models, one-time links and retiring need the **Firmware** permission (sign-off r95, ADR-0064 amendment):
a folder level between Draw and Steward that includes Draw, granted to a person or a team; activity and
settings stay a Steward's. A file name with other characters is cleaned, not refused, and the original is sealed with the upload (migration 0070). A holder can **retire** an image: the file is deleted, links already given stop working, the act is
sealed. Asking for a link first lists what looks wrong (the image's models, an older version, not the
chosen one); "Get the link anyway" seals the warnings passed. The image page and the plan show the
organisation's firmware activity, flagging a download from an address that is none of the plan's devices'.
Plans compare IOS XE's `verify /sha512` with Fathom's own SHA-512, check Junos Veriexec after install,
and check an EOS image's signature with `verify-swi` before upload.

**Type it yourself** (sign-off card r30-nocopy; migration 0041, `teaching.rs`, `components/typing/`). A
teaching setting per person per organisation. While it is on, commands are shown to be typed: no copy
button on them, the text not selectable, each command in labelled parts (command, word, option, path,
file, value, link). Links and hashes still copy. A steward sets it either way on the person's page; a person
turns it on for themselves under Your account, and only a steward turns it off. Read with `GET
/organisations`, set with `POST /organisations/{o}/people/{account}/type-it-yourself`, each change sealed on
the organisation chain as `type_it_yourself_set`. It covers the firmware link box, by-hand steps and plan
step commands. It is a teaching aid, not a control: the page's text can still be read another way.

**View sharing** (ADR-0061 round 9, #102). A steward's **Share** button in the bar opens a panel with
PERSON / CAN rows: **View** (see everything, change nothing) or **Draw**. Only people already in the
organisation can be added. The grant is signed in the steward's enrolled browser and the server
re-derives every signed field. Shares do not expire and cover everything inside the scope. Outside
invites and view links (a read-only snapshot for someone with no account) came with #50.

**Print pack** (#39, round 10). Print lists pages with counts: This view (also a PNG drawn by the browser
from the canvas), Rack elevations, Cable schedule, Port map; "Make PDF" opens the preview and the browser's
own Save as PDF. A4 or Letter; cables none, all or as shown on screen; serials and management addresses
optional; black and white with colours as words; title block and page x of y. Port map also as .csv or
.xlsx. From Inventory the pack also prints the table as shown (its columns, filters and sort).

**Phone field view and labels** (ADR-0075, card r39-phone). Under 760px wide: tabs Scan, Find (Inventory)
Canvas (read-only) and Work (ADR-0088 §8), plus Ideas while an AI idea waits; desk chrome folded away; a
design opens on Find. Sign-off ui-r1-narrow (2026-12-11): Find is never the Sheet on a phone (one tab bar)
and shows Name and Where; Canvas fits whole on open up to 1024px; Home moves its side panel under the page
below 1200px and turns the organisations into a picker below 1000px.
A label's QR code is `/scan#<design>/<id>`; scanning it (phone Camera app, or Scan with `BarcodeDetector`
or typing) opens the item's Inventory page after sign-in. Same-server links only; other text goes to Find.
Add to Home Screen (manifest, no service worker). Inventory › tick rows › Print labels: devices, racks,
cables (two each) and ports on Brother TZe 36/24/18/12 mm, QL 62 mm or 29 × 90 mm, or A4 thirty a sheet.
Cables also print as a wrap (the name repeated round the cable, no code) or a flag (a code on each face),
on 24 mm tape sized to the cable: slim patch, Cat5e/Cat6 or Cat6A. Cables default to the wrap.
A store's bin label opens its page (Print bin label there); a Scan button fills serial fields on a phone.
Door labels print from the building's floor plan (above). Drive: `scripts/drive-phone.mjs`.

**Cables list** (#54). From the lit Cables lens: groups by VLAN, tag, type or device, a count each; a ticked
VLAN's trunks draw dashed; "Hide this cable" with a "n hidden · show" chip. Each person's own per design,
on the server and sealed (migration 0076, sign-off r114; draft), never in the design; both looks. Quick search also finds cables, VLANs and containers by name or tag.

**Show menu** (#110, #121, #123). Layers on the drawing: Checks (on by default), Addresses, VLANs, Docs,
Maintenance, Tags. Device style for the Diagram look: Boxes or Icons (outline router, switch, firewall,
server, access point). Per browser and design, never saved.

**Maintenance plans** (#98; schema 0.15). A plan is ordered typed steps. Plan (indigo, dashed, What it
touches with Why? cards via `OP_PLAN_PREVIEW`), Do (teal checklist, one live step, Done or Went
differently), Record (outcome, never edited again). Right-click "Plan a change". Steps apply through the
ordinary edit path; plan text is gated like notes.
The add-step form opens on **What kind of change?** (sign-off r120; `plans/AddStepForm.tsx`): one row per
kind, then that kind's fields, with Change to go back. Plan a change on a device or its chassis opens on
the question with the device filled in; on a port, cable or part it goes straight to the fields. With
Draw or steward the list also has **Firmware upgrade** (main line only, not an If path): pick the
device, it says the version it goes to, and Add firmware upgrade puts the same steps and three checks
the Firmware section writes into this plan. A device with no chosen version says so and offers its
model's Firmware page.
A **LAG** step (schema 0.25) picks a device, ticks two or more of its member interfaces (so the
config must be pasted first), names it (the next free ae, bond or Port-channel by platform) and sets
LACP; Done builds the AggregateInterface and its member edges in one undo step. The far end is its own
step. No VPN step yet.
**Back out** (sign-off r16-backout): once a step is marked, Back out stops the work (remaining steps not done,
recorded failed, naming the way back) and opens a new, separate plan from where things are now back to the start:
the reverse of every done step, newest first (a cable cut, a cut re-made, a move back, a field's old value, a LAG
removed), a check step for each that went differently, and room for steps of its own. A recorded plan that did not
succeed can be backed out too; it stays as written. `scripts/drive-backout.mjs` drives it.
**From a plan to the night itself** (sign-off r73-plan-flow; schema 0.33, field keys 545-551). Any main-line
step can carry one **If path**: a reason and a few steps, drawn dashed under it, numbered 3a, 3b; one level only.
It is off the line of work (and out of `OP_PLAN_PREVIEW`) until a step that went differently takes it, when its
steps come next. A plan holds **release notes** pasted through the gate, with the lines that name what it touches
marked (hostnames, interfaces, models, a version a step names). A step that went differently offers
**Troubleshoot**: It's down on its device, carrying the note; the issue saved names the step (`Issue.step`) and
the step names the issue (`PlanStep.issue`). Every plan ends with **After the work**: Fathom's Checks on what it
touched, then typed checks (a firmware plan writes three) answered OK, Not OK or Can't tell; Not OK offers
Troubleshoot, and Record waits until none is open. AI apps can propose all of it; release notes reach them at the
notes tier. Not built: a check answered by Fathom reading the device (waits on SNMP).
**Where a plan goes** (sign-off r94-plan-next; schema 0.37, no field key). The plan panel opens on the way it runs,
Plan, Maintenance (its window, or "No window set"), Checks after, Record, with where it is marked; the band says
"Maintenance next" and the window. While planning, **What happens next** offers Start the maintenance beside **Call
it off…**: Not needed, Done another way, or Troubleshooting first (which then opens It's down on the plan's first
device, carrying the note). A called-off plan (`MaintenancePlan.stage` `called_off`, the reason and note in
`record`) changes nothing in the design, draws no marks, is finished work on the Work tab, and can be planned again.
Once a step is marked it is Back out or Record, as before.

**Mesh VPNs** (sign-off r16-overlay; schema 0.26, field keys 479-485). An `OverlayNetwork` (Tailscale,
Headscale, NetBird, ZeroTier, WireGuard, Nebula or other) hangs off the root; `OverlayMember` edges to Devices
carry each member's VPN address, exit node, and subnet routes. Entered by hand in Inventory › Networks, under
VPNs; addresses, ranges and routes are refused unless they parse (IPv4 only), so a pasted key never gets in from
the form. The server's credential check reads a VPN's name, note and routes, and the redaction gate now knows
Tailscale's `tskey-` keys (detector `key-prefix`, source Tailscale "Key prefixes", read 2026-10-25). Show › VPNs
(off by default) draws, on the Diagram look, each VPN of three or more as a badge right of its members with a
dashed spoke to each, a two-member VPN as one dashed arc with its name, and each member's VPN address under its
box; a badge opens a card with range, members, exit node and routes. Not yet: pasting `tailscale status` or
`netbird status`, and the Rack look. `scripts/drive-vpns.mjs` drives it.

**Links lens on the canvas** (sign-off r109, borrowed from homelab-diagram's grammar in Fathom's theme; no
schema change). With the Links lens lit, the Diagram look draws an access line in its VLAN's colour
(`--vlan-1` to `--vlan-6` in `design/tokens.css`, then they repeat), a line carrying more than one VLAN hollow
(ink with a page core), and every line's weight by the slower end's `Interface.speed` (none set draws the
copper weight). A Networks key sits bottom left. Boxes are never coloured. In the Rack look the lens says it
draws in the Diagram look and offers to switch. `components/drawing/linksLens.ts`;
`scripts/drive-links-lens.mjs` drives it. A port's panel has a **Speed** field (r109 item 5; `document/portSpeed.ts`):
typed as `10G`, `2.5G`, `100M` or bits per second, stored as `Interface.speed` on the port's interface, which
it creates, named after the port, when a hand-drawn port has none. The Diagram look tags each set speed in
small mono where the line meets the box, in every lens; a second line meeting the box at the same spot puts
its tag on the other side.
**By network** (ADR-0095 decisions 1 to 6, card d42, `components/drawing/networkLayout.ts`,
`NetworkDrawing.tsx`): the Diagram's tool row has **By cable | By network**, kept in this browser. By network
hangs the same boxes from a band per VLAN, subnet with no VLAN, VPN mesh, and (short, under its host) Docker
network, one ink line per interface with a dot on each band it joins; a trunk is one line through several.
Boxes are placed by hand there only (`ArrangementPin`, schema 0.43; undoable), a new one landing under the
first band it is on. A band selected ticks, lights its members, fades the rest and opens its network's page in
the panel, the body Inventory › Networks opens under its row. Every lens works; Links is lit on arriving.
On a phone the Canvas tab keeps **Rack | Diagram** and the Diagram's switch at the top (the rest of the tool
row folds away, `shell/Segmented.tsx`), and each band's title is pinned to the screen's left edge above its
band. `scripts/drive-by-network.mjs` drives it, the line check and the phone included.
A device whose role is switch shows its **port strip** in the Diagram look (r109 item 4;
`components/drawing/portStrip.ts`): its data ports along the bottom of its box in faceplate order, two staggered
rows past 16, a cabled one filled ink. Each of its lines leaves the box under its own port and drops below the
box before it turns; a line from the box straight above meets the top edge over the port. Drawn as an icon, a
switch has no strip. `scripts/drive-port-strip.mjs` drives it.

**Routing lens on the canvas** (sign-off r101, option A; no schema change). With the Routing lens lit, the
Diagram look writes on the same boxes: a device that routes says `ROUTES · n TABLES`, a VLAN gateway says
`GW VLAN 11 · 10.10.11.1`, a host names its default gateway or says `NO GATEWAY` in caution, and a switch
with VLANs and no address says `SWITCHES ONLY`. A cable whose ends share a network carries the prefix in
ink; one in a VLAN is dashed with its VLANs. A key sits bottom left. The Rack look dashes switched cables
only. Read off the design, not a trace (`components/drawing/routingLens.ts`); `scripts/drive-routing-lens.mjs`
drives it. While the lens is lit the device panel opens on a Routing tab (`RoutingTab.tsx`, `routingTable` in
`document/routes.ts`): a table per routing table, default first, then each VRF; connected networks named by port
or VLAN, then static routes, each saying whether it came from a paste or by hand; Add route with the device
filled in; and a note that OSPF and BGP routes are not read yet. A path trace now shows on the Diagram look
too (`diagramTrace.ts`): what the walk touches stays, the rest fades, each hop is numbered on its box or line,
and a walk that stopped short dashes its last box in caution with a "Stopped here" box beside it giving the
engine's reason. When a device keeps a VRF, a Table picker sits above the key: one table lit, the rest at
the phantom fade (`tableLit` in `routingLens.ts`; a host behind a switch on a VRF's port lights with it), and a
trace started on a device with VRFs walks in the picked table (`trace_in`, the fourth line of `OP_TRACE`); a
start on an interface keeps its own table. A trace to an address this design does not hold asks the estate
index (ADR-0079) which other designs this person may read hold it, and the panel says "10.8.0.5 is on nas-01
in Branch · Open it there" (`trace/traceElsewhere.ts`). It does not carry the walk across: past this site's
edge is that design's own trace.

**Routes by hand** (sign-off r96, round 1; no schema change). Inventory › Networks, under Routes, lists every
static route on every device, pasted or typed, and adds one: a device, To (`default` for 0.0.0.0/0, or a
prefix) and Via (an IPv4 next hop, or `discard`). A device with no routing instance gets `default`; one with
several asks which. A pasted route is listed as "from a paste" and is not removed here. `document/routes.ts`;
`src/engine/routes.trace.test.ts` traces a drawn host past its router once it has a gateway.

**Live co-editing** (#98, ADR-0063 live). Changes are signed requests the server applies to its own
head through the engine, refusing what the engine or the credential check refuses, then numbers, chains,
encrypts and streams them to other browsers. Different fields merge; on the same field the later one
wins, and the overwritten person can **Put mine back**. That notice goes once the field is written again, by
them or anyone, since it would offer a value older than what is there (`liveDoc.ts` `overwriteStands`). Others
show as initials dots in the bar.
Since 2026-10-27 the dots and pointers cross server processes through `NOTIFY` on `fathom_presence`,
as changes already did, so several servers behind one load balancer need no sticky sessions
(`docs/RUNNING-IT.md`, "Running more than one server"). The audit feed is sent by whichever server
holds its advisory lock. Every console request and sign-in logs one `access` line with the client's
address and the proxy's (`access_log.rs`). How big a design goes, measured: `docs/SCALE.md`.

**History panel** (#124, #128). The bar's **History** leads with the chain check in words ("Checked:
every save is intact", "Broken at save N"), lists saves newest first, shows any save read-only with its
changes outlined, and **Restore this version** (Draw) makes a new save. It opens beside whichever view is on
screen, Inventory included. A past save is drawn on the canvas only: choosing one from another view goes there,
and leaving the canvas with one showing goes back to now. What each save changed is read off the open design's
own log between two saves' last batches (`design_payload.batch_tail`, migration 0146; a change's own batch id),
so a version is downloaded only when picked; versions saved before that, or a log that cannot say, are read the
old way (#140, `historyDiff.ts` `describeBatches`). The banner that names the save sits in the canvas bar
(`shell/CanvasBar.tsx`, the `canvas-note` slot): beside the tools where both fit on one line and under them where
they do not, so the tools never lie over it, and it stays solid while the tools fade in a drag (`drive-history.mjs`
checks it clear of the tools at two widths). The banner has its own **Back to now** beside its words
(`history/SaveBanner.tsx`), as the list of saves has: only the words are the status that is read out, a press on
the words still reaches the drawing, and the button stays whole where the words go over two lines. The field view
has no History (`DesignPlace.tsx`).
Undo and Redo follow the key: they are greyed while a save is on show, and not while the list of saves is open
with none chosen. Greyed, each says why, as its tip in the bar and beside its name in the folded More menu and in
Search: view only, the phone's Canvas, a save on show, or nothing to undo (`design/undoWords.ts` `notOffered`,
`shell/hintWords.ts` `EDITS_OFF`). The View only chip says the same while a save is on show. The note that
follows a change of your own shows with the list open as with it closed, and goes when a save comes on show: its
Undo or Redo would act on the design as it is now, behind the save (`design/ChangeToast.tsx`). For an undo or a
redo the note says the change behind it, as History does, and does not read its own label, which is cut at sixty
bytes and loses its end after a few rounds (`design/changeToast.ts` `reversalWords`; `drive-first-design.mjs`
drives both).

**Round 15 quality of life** (r15-qol; schema 0.21, field key 462). A sketch port's name field takes a
pattern (`ge-0/0/{0-23}` is 24 ports, `document/portPattern.ts`). A port has a MAC (`PhysicalPort.mac`),
edited on its panel or the Ports table; Find and Ctrl+K answer a MAC, or its start, with the port and
where it is plugged. A rack's panel and right-click offer **Close gaps** and **Copy rack, with its
cables** (R1 gives R2, names get -2; `document/rackTidy.ts`), one undo step each. A device panel shows
its **Photo**: the newest image on its own docs, added by drop or pick onto a "Photo" doc, shown as a
`data:` image (the CSP allows no `blob:`), confirmed as showing no passwords first.

**Missing links, for cables** (ADR-0068 rounds 26-27; schema 0.24, field key 478 `Cable.needs_finishing`).
A cable with only one end connected draws as a column leaving its port (`LooseCableNode.tsx`), in one of two
looks. **Unknown** (the default): the line fades out over its last ~110px, no motion, "Far end unknown" on
hover, not counted. **Needs finishing** (a person marks it: the cable's panel toggle or its right-click; one undo
step): that last stretch is slanted amber dashes crawling toward the far end, with a **?** in a circle that swings
like a bell every 3.2s; both stop under `prefers-reduced-motion`. A free port gets **Add a cable, far end open**
(starts Unknown); dropping a free port onto a one-ended cable's port plugs in its second end (`completeCable`;
clears the mark; the Checks guard does not run on that drop). The bar's **Missing links · N** counts Needs
finishing only and hides at 0; its list has a row per cable ("sw-01 3 → (no far end)") with **Go**, and a folded
**Unknown (n)** below. Detection is pure (`drawing/missingLinks.ts`); circuits join by handing it loose ends.
Not drawn yet: a one-ended cable on a shelf's or wall's port (listed and counted, no line); Sites and Inventory
do not list them yet. Drive: `scripts/drive-missing-links.mjs`.

**Cables: styles, runs and ties** (round 15; schema 0.23).
- **Cable style** (`drawing/cableStyle.ts`), picked per person in the Show menu and kept in this browser,
  never in the design: Physics (the default; cables hang and sway), Cable-tied, Right-angle, Faded.
- **Cable runs and ties** (`document/cableRuns.ts`, `drawing/PortalTrayNode.tsx`): a `CableRun` is a tray or
  lacing bar along one side of a rack or wall; a `CableTie` clips onto it and holds the cables it ties.
  Removing a run takes its ties; removing a cable drops it from any tie.
- **Suggestions from a neighbour list:** see "Suggestions from what a switch knows" above.

**Port ties** (`document/portTies.ts`, `components/ties/`). A pasted interface is joined to the drawn port it
sits on (`Occupies`). The person makes every tie; Fathom suggests only from a cited naming rule in
`corpus/dict/port-names.json` (Juniper EX, SRX on-board ports, EdgeRouter), never by name likeness. The tie
card opens after a paste onto a drawn device and from a trace or "It's down" stop that reads "not tied to a
port"; it offers jacks only, and shows and unties ties.

**Termix** (ADR-0078; `src/termix.rs`, `components/termix/`). With `FATHOM_TERMIX_URL` set, a
device's Management fold offers "Open in Termix": the browser finds the Termix host at the management
address with the person's own Termix API key (kept in the tab, never sent to Fathom) and opens its
terminal in a new tab, or adds the host first with no credentials. Inventory › Devices sends the ticked
devices at once ("Send N to Termix"), skipping hosts Termix already has. The server only names the origin
and adds it to `connect-src`; it never calls Termix. A steward turns it off for everyone in the organisation or
for one person (migration 0056, Organisation › People); the address is then not given out and the buttons are
gone. Proved against a real Termix 26.10.6 in CI (the `termix` job, `scripts/drive-termix.mjs`, ADR-0080
decision 1); that run found Termix refuses a new host without `authType` since 26.10.2, so Fathom now sends
`authType: none`.

**Device reading, part one** (ADR-0082 §4.3 and §4.4; migration 0067; `src/device_read.rs`,
`src/device_read_admin.rs`, `helpers/reader/`, `components/organisation/DeviceReadingPage.tsx`). The
switches and the reader's socket, no reads yet. The operator allows reading with `FATHOM_DEVICE_READ=on`
and the `reader` compose profile (its own image, network and gate, `scripts/gate-reader.sh`); Admin ›
Settings shows it, read-only. A Steward then turns it on per organisation and lists the management ranges
(Steward › Device reading, `device_read_set` on the organisation's history); loopback, link-local,
multicast and reserved addresses are refused whatever is listed. A vault login or SNMP entry can be marked
read-only (sealed in its details, shown on the Logins card). The reader answers a ping, proved through
its socket in CI (the `reader` job).

**Device reading, the reader's SNMPv3** (ADR-0082 §4.1 and §4.5; `helpers/reader/src/{ber,usm,snmp,purposes,address}.rs`).
Fathom's own SNMPv3, able to send only GetRequest, GetNextRequest and GetBulkRequest: authPriv
with HMAC-SHA-512, -256 or the older -96 and AES-128, no MD5, DES or Set anywhere. First contact
learns the engine id without sending a login; a read needs that id confirmed and stops if it
changes. It reads fixed lists only (system, entity inventory, interfaces, LLDP, MAC and ARP
tables) and signs each reading with a SHA-256 digest. Proved in CI against net-snmp's `snmpd` with
each protocol, and refused by name for a wrong password, a wrong privacy password, an unknown user
and MD5.

**Device reading, read on a device** (ADR-0082 §4.2, §4.4; sign-off r100, all A; migration 0073;
`src/device_reading.rs`, `src/design_api/device_read_routes.rs`, `components/reading/`). Read now in
the device panel's head, a "differs from drawing" chip and a Readings tab after Ports. Before any login
is sent, the agent a device answers with (its SNMP engine ID) must be confirmed: by someone with Draw
typing its last 8 characters, or by a Steward approving a range's new ones at once (Steward › Device
reading); a changed one stops reads and is approved alone. A read uses a read-only SNMP login marked on
the device, or one a Steward set for its range, opened from Fathom's copy. What the device said passes the
redaction gate's detector and is kept sealed under the organisation's key, the last 10 per device. The
browser compares it with the drawing: name, serial, firmware, and LLDP neighbours against cables. Accept,
Add and Add cable are ordinary edits; Accept all is one undo step; Dismiss holds until the device says
something else. MAC and ARP are read on request, with Find, what changed since the last, and CSV. Not
built: port descriptions (the drawing keeps none on a physical port), logins by folder, scheduled reads,
SSH (next).

**Device reading, a wait after a refused login and SSH key logins** (sign-off r117, findings 10 and 11;
migration 0078; draft). When a device refuses a login, Fathom will not send that login to that device
again for a minute, then 15 minutes after a second refusal in a row, then an hour each time after that
(`device_reading::WAITS_SECS`); a read that works, or the login changed in the vault, ends the wait, and a
run more than a day old starts again. While it waits nothing is opened, sent or filed, and the Readings tab
says until when. A vault login can sign in with an SSH key instead of a password: an Ed25519 key made in the
browser or an unencrypted Ed25519 or ECDSA key pasted (RSA and keys with a passphrase are refused), kept as
the login's sealed secret, with its public key shown to put on the device. The reader signs with it, so
the device is never handed a secret.

**Found and the monitor's up or down** (sign-off research-discovery-status, Discovery A and Status A; #56,
#58; migration 0180; `crates/fathom-http1`, `helpers/reader/src/source.rs`, `src/discovery.rs`,
`design_api/discovery_routes.rs`, `components/found/`; draft). Sources, the sweep and the Found tab
are the organisation's Steward's alone (`grants::is_steward`, root grant; a folder's Steward is refused,
proved in `tests/design_api.rs` and `tests/teams.rs`). The organisation's Steward lists a Zabbix 7.0+ source (address
inside a listed range, read-only API token from the vault) and can sweep a /24 of a listed range with
SNMPv3 first contact; the reader alone reaches either, and swept agents join the approval list. Each
design's Found tab lists what the reads already taken saw that the design lacks: LLDP neighbours, MAC
and ARP tables' new hosts, the source's hosts, swept agents; merged by address and MAC; Add (one undo
step, sharing the MAC-table card's `addSketchHost`), Hide, Ignore. Status: a dot on each box the monitor
knows, matched by management address then name, refreshed every three minutes while the design is in
view, held two minutes in server memory, never stored; grey when old, never "up" from an old read. Not
built: Prometheus and Uptime Kuma sources; matching by Zabbix `hostid` (no schema field yet, so a
renamed and re-addressed host is not followed); the reader's rustls packages await the owner's tick.

**Proxmox over its API** (ADR-0103, card d57; schema 0.49, field keys 710-719; migration 0220; draft).
A third way to read: a Proxmox VE node's HTTPS API, with an API token kept in the vault as an `api` login
ticked read-only. The reader (`helpers/reader/src/proxmox.rs`, rustls in the reader's own lockfile) learns
the node's certificate first and sends nothing; a person confirms it by its last 16 hex digits, and from
then on the reader refuses any other certificate before the token is sent. It sends only a fixed list of
GETs, copies named fields only (cloud-init passwords, SSH keys, descriptions and the rest are never
copied), gates every copied string, and holds every socket read to the deadline. One HTTP/1.1 crate
(`crates/fathom-http1`) serves the reader and the vault's outside client. Schema 0.49 adds `Guest` and
`GuestNic` owned by their node, the `bridge` interface form with `vlan_aware`, and `HasGuest`,
`HasGuestNic`, `VNicOn` and `BridgePort`. The Readings tab's Proxmox part opens the review
(`components/reading/proxmoxReview.ts`, `Proxmox.tsx`): New, Match, Differs, Moved and Gone, never ticked
for Gone, nodes by name and guests by number then MAC, written by `document/guests.ts` as one undo step;
another device the reading names is changed only through its own ticked row. A hypervisor's Inside stop
(`components/inside/HypervisorInside.tsx`) draws its bonds, bridges and guests from the design. Guest agent
reads are not built (ADR-0103 §2).

**Termix in the work** (ADR-0080 decisions 2 to 11; schema 0.34, field keys 552-554; migration 0063;
`components/termix/`, `components/plans/SeenBox.tsx`, `components/plans/checkSeen.ts`). Every part is
optional and has its plain way beside it (OPERATING.md, "Termix's add-ons"). A plan lists its devices with
Open in Termix and Connect with ssh lines; Do shows Open in Termix on the current step and Termix's up or
down (`GET /host/status`, on open and Refresh). A device's vault login pulled from Vaultwarden goes to
Termix as a `bw://` reference when Termix runs Secret Sources. Steps with commands go to Termix as snippets
(Snippets add-on). Start the maintenance opens a maintenance window per device (Automations add-on; ticked by default,
the plan's window, at most 10080 minutes) and Record ends it only where the reason is still the plan's;
the plan always says to pause your own alerting. A check step has a paste box: Fathom compares before the
redaction gate (version, image hash; only a full hash can say Matches), then keeps the gated paste in
`PlanStep.seen` and the verdict in `PlanStep.compared`. With Fetch from Termix turned on by a steward
(`organisation_termix.fetch_on`, sealed as `termix_access_set`), a check step can run its own command
through Snippets, only if it is on the platform's read-only list (`termix/readOnly.ts`: Junos, IOS XE,
NX-OS, EOS; EOS takes no output filters, unsourced), via a temporary snippet that is read back and
deleted; the answer goes into the paste box unkept. A console port records `PhysicalPort.console_baud` and
shows PuTTY, screen and picocom lines, and Open Termix with "choose Serial on its left rail" (Termix's
Serial has no direct link). Inventory › Devices has an In Termix column, read from Termix's host list.
Learn has the lesson "Doing a plan with Termix, or without it" on the practice lab.

**AI access** (ADR-0072; migration 0046; `src/ai.rs`, `src/oauth.rs`, `src/mcp.rs`, `components/ai/`). A
person a Steward names lets an AI app read designs they can read, in one organisation, at the tiers the
organisation allows (layout, which includes spares without serials; addresses; notes, which includes a
spare's custom fields, ADR-0076), and send ideas a person accepts or dismisses. Never
passwords or the vault. Two ways in, one grant row (`ai_keys`, kind `helper` or `connector`) and one set of
rules checked at every request: (a) the **connector**: with `FATHOM_AI_PUBLIC_URL` set, the server is its
own OAuth 2.1 authorization server and serves `/mcp` (Streamable HTTP, five tools; since ADR-0074 a design
says `where` it sits, site › building › closet with kind and hub role, as far as the person may read,
and `list_designs` takes a `folder`). Claude and Claude Code
are pinned by their published client ids and redirects; other apps register (RFC 7591) and are off until a
Steward allows them. S256 PKCE, one-minute single-use codes, one-hour access tokens, rotating refresh
tokens with reuse detection, hashes only. A Claude grant is used only from Anthropic's published range
(`FATHOM_AI_CLAUDE_RANGES`). The person signs in and chooses on the "Connect an AI app" page at
`/oauth/authorize`. (b) the **helper** (`client/public/fathom-ai.mjs`): an ES256 key pair on the person's
computer signs each `/ai/v1/*` request, and works with the connector off. The person downloads it from
Steward › AI › Connect an AI app › "It uses a key", runs the pair line shown, pastes the public half
and presses Make key; the page then gives the Claude Code line and an `mcpServers` block to paste
(`scripts/drive-ai-helper.mjs` drives it end to end). Steward › AI rules holds the policy (on/off, who, ceiling, apps,
longest, second-person folders) and every connection with narrow and turn-off; a named person who is not
an admin sees that tab with AI alone. Admin › AI turns AI off for the server and turns any connection off
with a reason. AI ideas are a side tab on the Canvas, Racks and Inventory; an Inventory row an open idea
names is marked. Accepting marks the idea; the change is the person's own edit. "Make it a plan" turns an
idea into a draft maintenance plan with no edits in it and accepts the idea (ADR-0072 decision 22). The
reading includes maintenance plans and "It's down" issues, without who wrote them or a step's stored edit.
Both connect pages warn against a personal AI account; Fathom cannot check which account it is (decision
23), so Allow and Make key ask for it, and Stewards and Admin › AI see it with the owner's sign-in address
(decision 24, migration 0049). ADR-0077 (amended 2026-10-27: an AI proposes, a person accepts): an AI connection never writes to a
design. With two ticks, Steward › AI rules' "AI apps may propose changes" and the connection's own "May
propose changes" (migration 0050), `POST /ai/v1/designs/{d}/changes` (the Claude tool `propose_change`,
the helper's `fathom_propose_change`) and `recommend`'s optional `change` check the operations as they
would be made (fields set, nodes and edges added and named with `as`, removals; kinds and fields the
reading shows at `layout` and `notes`; the version read; 200 operations, at most 20 things removed,
never a place still holding things or anything holding what the AI cannot see; the owner able to draw
there; every string through the server's gate) and keep them sealed in an AI idea, 10 a minute and 300
a day per connection. The idea carries `preview`; the ideas panel's Show on canvas draws it as an open
plan, in the plan colour with AI CHANGES / AI REMOVES / AI ADDS tags, removals greyed. Accept and apply
makes it on the current design as the accepting person's own edit. `whoami` is `readOnly: true` for
every connection. While an idea is shown, the canvas asks `GET .../ai-ideas/{i}/change` for the change
Accept would write, built on the design as it is and not written, and draws the design with it made,
read-only: what it adds sits where it would go (a chassis in its rack, a cable on its ports), tagged AI
ADDS, and what it removes stays drawn, greyed. A server without that route, or a change that no longer
fits, falls back to outlining what the idea names. An idea that adds a maintenance plan tags each device
its steps work on (AI PLANS · STEPS 1–7; from the steps' targets, or hostnames its text names) and lists
the steps on the idea card; it no longer offers Make it a plan, and Make it a plan on any other idea
clears the preview first so the plan lands on the design itself. `ai_design_changes` (migration 0051) holds only rows
from before the amendment. What an AI may do is set by kind of work
(editing the design, drafting plans, troubleshooting, working through a plan), each Off, Ideas or
Proposes, at three places whose strictest wins: Admin › AI's ceiling, Steward › AI rules and each
connection (migration 0057, card r47-ai-controls). A Steward also marks folders ideas-only or out of an
AI's sight, keeps it to a list of kinds and fields, and lowers the limits (proposals a minute and a day,
removals in one); 429 past a limit. All three show one grid (card r54-ai-layers): a read-only column for each
layer above, the page's own column, and In effect, naming the layer that holds a row back. Every
connection carries an access word, Safe, Medium, Critical or Full, from what it may see and do with all
three applied (`client/src/components/ai/Access.tsx`); Admin › AI's list takes it from the server's
`inEffect`.

**Device panel** (r14 A1, A2): Details, Ports and Notes tabs, actions at the foot (Duplicate the main one,
Remove device in red). Inventory's toolbar has a role filter, written into the filter line as `role:...`.

**Backups** (ADR-0070). Two files: a data file (the `pg_dump -Fc` archive and staged firmware,
sealed under `backup.key` in 1 MiB ChaCha20-Poly1305 chunks) and a keys file (the key volume, sealed
under a 26-character recovery phrase through Argon2id). `fathom-server backup`, `keys-file`,
`restore` (`--out` or `--check`) and `dump-from`; each file carries key ids, so a wrong keys file is
named before the phrase is asked for. In compose, a `backup` service makes one nightly (keep 14) and
tests a restore weekly; `backup-keys` makes the keys file by hand; the `offsite` profile copies data
files to S3-compatible storage with a pinned rclone. Admin › Settings › Backups shows the state, and
failures, staleness and an out-of-date keys file reach the console banner.

**Carried**
- The dependency-vulnerability gate needs egress to the advisory database (`scripts/osv-gate.sh`); the
  v0.1 tag waits on that run.
- The server's credential check is the detector only. Since 2026-12-12 it reads SNMPv3 `auth`/`priv`
  values (W7), first-hop text keys, typed `pw`/`pass:` notes, user/password pairs, a few tools'
  password flags, and text through hidden and fullwidth characters (`redact.rs`,
  `looks_like_credential_bare`). A second round the same day added short typed passwords (`pw Gw4k`,
  `wifi:Wq3zKEY`), Omada `cpwd`/`epwd` and UniFi `auth-sha`/`priv-des`, and the ingest gate now reads
  pfSense and OPNsense free-text values and lines with no statement (XML comments) with the bare
  check. Look-alike letters from other scripts, a password beside no word that names it, a password of
  digits or letters alone after `pw` (`pw 4821`), and a two-letter port name with a letter on the end
  read as a password when it ends a note (`pass Te1a`) are known limits. The server's re-check of a
  stored `Capture`, and the device reader, read the gate's markers (`<REDACTED:label>` for the gate's
  own labels, and `<REDACTED>`) as filled values (`looks_like_credential_after_gate`), so a redacted
  paste is no longer refused; every other field reads a marker as text. After a named marker only
  what that statement's device writes there is passed over (an ACL after `snmp-server community …
  RO`, an address after `crypto isakmp key … address`, a port after `tacacs-server host … port`),
  and its argument is judged; anything else is read as the value. An unnamed marker is read both as
  a filled slot and as absent, and refused if either reading is. A test puts every marker form at
  every word of every refused line in the corpus and the ingest crate, and requires each to stay
  refused unless the marker fills the value's own slot; another runs every fixture through the gate
  and the check. Accepted limits: a domain-shaped password after `hostname` (`p4ss.word.io`), an
  address-shaped one after `address`, an NTP key's one- or two-digit type, a letters-only ACL or view
  name after `RO`/`view` (`RO Abcdefgh`), and, as without a marker, a word no name points at
  (`<REDACTED> Pp4q`). A view or ACL name with a digit in it (`view V1`), and an `snmp-server host`
  whose address the gate redacted, are refused (the safe way). Issue #104's narrow redaction leaks are closed: #135 took its server items (id-shaped
  secrets in plan text, batch comments, history under undeclared keys, canvas-editor paste), #145 the
  quoting and wrapped tails, and #104's own PR the RouterOS and pfSense secrets that reached the note
  box. How EdgeOS quotes a value holding a space or `'` is still not shown by an EdgeOS source: the Vyatta
  lineage (`danos/vyatta-cfg` `ConfigLoad.pm`, read 2026-12-18) single-quotes every component and writes `'` as
  `'\''`; `quote_wraps.rs` proves the gate destroys such a secret either way (#179). PDF text check: reviewed,
  not built (`docs/surveys/pdf-text-check-2026-12-18.md`).
- People and access, residuals named: (1) an operator-issued token for an account can still be redeemed
  after a steward confirms that account (design section 4.4), so a second key could appear after confirm;
  (2) confirm checks that the account has exactly one live key, and nothing about a password or app
  code, which only the joiner can set today (revisit once a mail path exists); (3) the daily cap of 50
  invitations is per steward per organisation, not across organisations.
- Nothing exercises two genuinely concurrent saves (the row lock serialises them).
- Trail and notes: the sealed mark is an idle-time approximation; the comment box should attach to the
  next batch; a note's line count is taken before the gate; private notes arrive with the vault (W6).
- Wire shapes have no cross-language vector yet.
- Unbuilt: saved filters and grids for racks, cables and ports; unreachable-policy hatching; the
  assistant panel; a Proxmox dictionary. (Optics are built: ADR-0073.)
- The old Rust-assembled HTML client is gone: `crates/fathom-artifact` was deleted (#86); its corpus and finder tests live in `fathom-wasm`'s `tests/corpus_frame.rs`.

---

## Never built

Walkthrough view as a place of its own (ADR-0047 made it a surface: guided lessons, ADR-0066, and the path trace's Step through are built); Config view; a
room stop of its own (the building stop draws the floor plan and its rooms, ADR-0074); engine manager (how equipment types are registered and
kept current); automatic correlation across separately-pasted configs; anything that discovers a
network live (everything today comes from pasted text).

---

## Known limits worth remembering

**Compose, run end to end by CI.** `docker compose up -d` from the root with one variable in `.env`
(`docs/RUNNING-IT.md`) pulls the image `publish.yml` pushes to GHCR on every merge to `main`
(`deploy/Dockerfile`'s `server` stage, `ghcr.io/keyxmakerx/fathom-server`); `--build` builds the same
stage. The file is self-contained. The `db` container's start generates the four root keys
(master, chain, backup, vault) (since 2026-10-31; a one-shot `keys-init` container until then) and three database passwords into the `keys` volume. CI's `compose` job
checks health and the client on the published port, signs the first operator in, proves a restart
keeps its keys, and makes, restore-tests and opens one backup. The backup service's image,
`ghcr.io/keyxmakerx/fathom-backup`, is published beside the server's.

**The server serves the web client itself** (`crates/fathom-server/src/client.rs`,
`FATHOM_CLIENT_ROOT`, read into memory once at startup) on the one published port, plain HTTP. HTTPS is
the operator's reverse proxy's job; the browser's WebCrypto needs it for sign-in. The operator
console can be confined to host names and source ranges (`FATHOM_ADMIN_HOSTS`,
`FATHOM_ADMIN_SOURCES`); elsewhere its paths are 404.

**The client loads in pieces, compressed.** Sign-in, enrolment and the shell are the first file; Home, the
design canvas, the Admin console, Account and the AI connect page each load when first opened
(`React.lazy` in `client/src/App.tsx`). `npm run build` ends with `client/scripts/precompress.mjs`, which writes
`.br` and `.gz` beside every compressible file; the server sends them to a browser that accepts them
(`Accept-Encoding`) and never compresses anything itself. No package was added.

**A client's address is one rule for every route** (`client_address.rs`). `X-Forwarded-For` is
believed only from `FATHOM_TRUSTED_PROXIES`, across every line of the header: the client is the last
entry the trusted proxy appended, or the `FATHOM_FORWARDED_HOPS`-th from the right behind a further
hop. Nothing is trusted by default (the peer is the address and the server warns). A header named
with no proxy trusted refuses to start.

**The test suite needs a fresh database.** Tests against one database share global state: triggers,
rate-limit buckets, the site chain, settings rows (`docs/NEXT.md` rule 3 has the isolation
requirements). Reused, the suite fails intermittently.
- `past_the_bound_a_rotation_is_refused_and_drains_to_succeed` fails only on a reused database. Not
  fixed; it costs nothing under rule 3, and CI creates a database per run.
- `tests/operators.rs` leaves a `fathom_isolated_*` database behind per test. Harmless in CI; a slow
  leak elsewhere. Not fixed; the fixture is the place.

**The server refuses to start on a broken schema, deliberately.** `EngineState::load` runs every gate;
a failure is a startup failure naming the gate and file, exit 7. `deploy/Dockerfile` copies `schema/`
into the distroless runtime stage from the build stage. `FATHOM_SCHEMA_ROOT` overrides the path.

- **Typed values are not redacted.** The gate runs on paste only. A password typed by hand is stored
  and exported as written, with a warning mark. That is the decision, not a bug.
- **A paste creates no cables or ports.** Ports are drawn, described or made from a pattern by hand;
  cables are drawn, or added from a neighbour-list suggestion a person ticks.
- **Engines are signed packs the operator installs (ADR-0044 Phase 5 part one, card
  research-engines-pastes, 2026-12-11).** One file per engine (`engine_pack.rs`, label
  `fathom/engine/v1`, ES256 low-S), stored in `engines` (migration `0170`), every act a sealed site
  chain entry. Admin › Engines installs, enables, disables, removes and exports, and keeps the trusted
  author keys; anything signed by another key shows "unvouched" with its fingerprint. An older version
  needs the Downgrade tick, a different signer than the last one (kept through Remove) the Different
  signer tick; fewer secret shapes than any earlier version or the shipped one is refused outright, at
  install, Enable and image updates alike, and a platform whose engine is off or falls short gets the
  shipped dictionary, so the gate never drops below what shipped. The
  browser's gate gets its dictionaries from `GET /engines/dictionaries`, no longer from its bundle. The
  image's engines are built from `corpus/engines/` and `corpus/dict/` on start; they install unsigned
  until Fathom's own key exists. `fathom-server engine` builds, signs and inspects packs
  (`docs/ENGINES.md`). Pinned per design (2026-12-12): every version is kept, a design reads with
  the version its first paste read with unless a newer one destroys more, and a Steward moves it under
  Search › Reading engines, seeing what would change. The redaction-unproven refusal (2026-12-12): a paste read
  as a platform whose dictionary names no secret is refused in the gate and again by the server at the write; every shipped dictionary names some. The catalogue
  and teaching corpus are still read from `corpus/` at start. Every device fact is cited with its read
  date; every credential test uses the length the device accepts.
  - **Home-lab catalogue** (2026-10-10): MikroTik, TP-Link, Netgear, Netgate, Protectli, QNAP, Synology,
    Raspberry Pi, Lenovo and Intel models, plus UPS and rack makers (APC, CyberPower, Tripp Lite, Panduit,
    ICC); `ls corpus/catalogue` is the list.
  - **Juniper.** `junos-srx` is the one dictionary with real depth (a branch config binds about 57% of
    its lines). `junos-ex` binds VLANs, ethernet-switching membership, LAG membership and irb units;
    `interface-mode` is unbound on purpose. A virtual chassis has no schema representation. The
    catalogue covers the EX4300, EX2300, EX4100, SRX300 and SRX340 (1U; the vendor page wins over the
    design board).
  - **OPNsense.** The rules-migration CSV (26.1 and later) is the only readable export and the only one
    bound. Aliases export as JSON. `config.xml` needs an XML framer; the fields it must destroy are in
    `corpus/dict/opnsense/README-config-xml.md`. The dictionary declares no secrets and the core floor
    destroyed every credential driven at it. No catalogue entry: the catalogue has no form for "a box
    that runs OPNsense".
  - **Ubiquiti.** Catalogue: thirteen UniFi models (gateways, switches, access points). UniFi has no human-readable export, so no
    dictionary. EdgeOS binds hostname, interface description, disable and `vif` sub-interfaces; base
    addresses, static routes, DHCP server and NAT are unbound (`corpus/dict/README-ubiquiti.md`).
  - **Linux hosts.** Read by `iproute.rs` (above); `bridge` output is residue
    (`corpus/dict/README-linux-host.md`). A pasted WireGuard private key is still destroyed. Eight
    per-flavour explainers plus `linux-family-basics`, cited.
  - **Arista.** Two catalogue entries (720XP-48ZC2, 7050SX3-48YC8) and an EOS explainer; no dictionary
    (same shape gap). The safety net destroys every credential in a 120-line synthetic config
    (`crates/fathom-ingest/tests/arista_eos.rs`).
  - Every explainer carries `reviewed_by: <named human>`, which means unreviewed; the Learn screens
    say *Unreviewed* on each one (OPEN-QUESTIONS E2, ADR-0066).
  - **Engine gaps:** A credential typed into the free-text description cell of the
    OPNsense CSV is not caught (pinned in `opnsense_csv.rs`). The `<named human>` placeholder is a
    warning, not a build failure, because the shipping gate does not exist. A dictionary cannot bind
    `lacp_mode`, an interface form or a `NextHop` (`ValueTy` has no arm). The catalogue has a plain SFP
    port kind (1G) but no SFP28 kind. `secret_exempt` is honoured only for path shapes a core-held allowlist names;
    empty citations and reviewers are refused; every dictionary file carries a `source` header and a
    reviewer.
