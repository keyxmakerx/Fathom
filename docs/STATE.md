# What is actually built

**Last confirmed:** 2026-12-22 against main at #548, migrations through 0310. Cut to one short entry per feature on 2026-12-18. Each entry names its ADR and files; the full text of every entry, with dates and drive-script notes, is in `docs/archive/state-history-2026.md`. Test counts are not kept here: read them off a real run.

This page records what exists. It is not a changelog — history lives in `docs/archive/`.

---

## Working and keeping

**The Rust engine.** Schema toolchain, typed graph store, config ingest with the redaction gate, the
fragment-to-store weld, the finder, emitters, layout. Zero external dependencies on the client side,
deliberately. The schema is real and enforced; read counts off `fathom-schema-check`.

**Paste, eleven platforms (engine).** The wasm shell holds every dictionary at once, keyed by platform (Junos SRX, Junos EX, EdgeOS, OPNsense, and the seven below with front ends of their own: MikroTik RouterOS, pfSense, Linux host, TP-Link, UniFi, Arista EOS and F5 BIG-IP).

**Paste: MikroTik RouterOS (engine, 2026-10-10).** A RouterOS `/export` (v6 or v7) has its own front end,
`fathom-ingest/src/routeros.rs`, picked by an exact sniff; set-form detection never reads it. Secrets go by
name in every menu, script bodies whole (`corpus/dict/README-routeros.md`). Naming `routeros` in the paste
frame and the paste card's summary wait on the client.

**Paste: pfSense (engine, 2026-10-10).** A `config.xml` backup has its own front end,
`fathom-ingest/src/xml.rs`, picked when the root is `<pfsense>`. Its dictionary is an allowlist: every value
no entry describes is destroyed, because pfSense stores keys and passwords base64-encoded
(`corpus/dict/README-pfsense.md`).

**Paste: OPNsense `config.xml` (engine, 2026-10-25, card r29-pull-devices).** The same XML front end reads a backup whose root is `<opnsense>`, with `corpus/dict/opnsense/config-xml.yaml` beside the rules CSV's entries; the root decides, even when the device already names `opnsense`. See: `corpus/dict/opnsense/README-config-xml.md`.

**Paste: Linux host (engine, 2026-10-16).** `ip addr` and `ip -d link` output (and their `-o` forms) has its own front end, `fathom-ingest/src/iproute.rs`, picked by an exact sniff of the first record header. See: `corpus/dict/README-linux-host.md`.

**Paste: TP-Link switch (engine, 2026-10-16).** A JetStream or Omada switch's config text (`show running-config` or Export Config) has its own front end, `fathom-ingest/src/blockcfg.rs`, picked by an exact sniff (`!<model>` first, a `#` separator later). See: `corpus/dict/README-omada-sw.md`.

**Paste: UniFi switch (engine, 2026-10-25, unverified).** A UniFi switch's `show running-config` is read by the same front end in its `UNIFI` dialect, picked by the EdgeSwitch header with a UniFi model in it. See: `corpus/dict/README-unifi-sw.md`.

**Paste: Arista EOS (engine, 2026-11-02, sign-off r96 round 1).** An EOS `show running-config` is read by the same front end in its `EOS` dialect, picked by `EthernetN` ports beside a `Port-ChannelN` or `ManagementN` and no `version` line. See: `corpus/dict/README-eos.md`.

**Paste: F5 BIG-IP (engine, 2026-12-19, unverified, built from synthetic samples only).** A BIG-IP `list` or `show running-config` in tmsh syntax has its own front end, `fathom-ingest/src/bigip.rs`, picked by a `#TMSH-VERSION:` line or an unindented `ltm virtual`/`net self`-style block opener. It reads the hostname, interfaces, VLANs, self IPs, static routes, pools and their members, SNAT pools and virtual servers; iRules and other scripts are destroyed whole. See: `corpus/dict/README-bigip.md`.

**The server.** `crates/fathom-server` starts, answers a health check through a real PostgreSQL, shuts down cleanly, and runs as the one plain-HTTP published port of a composed stack, behind the operator's own TLS-terminating proxy.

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
- **0004, 0005: two custodies.** Operators hold the machine; stewards hold the data. A composite key onto `principals (id, kind)` makes an operator unrepresentable in an authority row, proved as superuser. See: `tests/planes.rs`.
- **0006: roles.** The migration role owns the schema (`CREATEROLE`); the runtime role `fathom_app`
  has data privileges only and serves every request. The server refuses to start if its role is a
  superuser or bypasses row-level security (§15.0).
- **0008:** verification checks everything checkable first and reports a coverage gap beside the
  result (§12.6a); the storage pass is entry-driven both ways (a payload row no entry names is a
  break). A design with a sealed history, stored version or key cannot be deleted by anyone, superuser
  included. The chain master carries the stamped key id.
- **0009: chains at site, organisation and design level** (`chains` module). The `audit` module (§9) ships sealed entries as RFC 5424 syslog over TCP to an operator-configured destination, spooling in PostgreSQL when it is down. See: `tests/append_only_fence.rs`.
- **0010:** an entry's type must belong to its chain kind. The spool is bounded (admin §9): past it
  design writes stop, reads continue. `tests/chain_vectors.rs` holds golden values from an
  independent Python assembly.
- **0011: the authority layer** (admin §3). Root-key identity, account signing keys, scope grants with signature columns, seconding, suspension and revocation (append-only), the authority head. See: `authority.rs`, `grants.rs`, `tests/authority_vectors.rs`.
- **0012** (admin §3.8): the head's digest covers the whole authority state; every seconding is
  verified at use; granting is propose-then-sign; suspension cannot manufacture a sole steward; expiry
  is evaluated at use; the sole-steward flag is inside the signed grant bytes (`fathom/grant/v2`). It
  refuses to apply over a pre-release database with enrolled keys: recreate it.
- **0066: teams** (ADR-0081, `teams.rs`; attacked first in `docs/TEAMS-ATTACK-ROUND.md`). A team is a third principal kind; every change to one is a signed, append-only row in `team_acts` See: `client/src/components/teams/`.
- **0071: team roles** (ADR-0081 later item 3, brought forward by card r102 version 2; `roles.rs`). A role is a title and powers from a fixed list (assign, due dates, approve plans, members, history, emergency start).
- **0072: plan approvals** (card r102 version 2; `plan_approval.rs`, schema 0.38 `MaintenancePlan.team`). A folder's Steward signs whether plans there, and in the folders inside it, must be approved before they start (`plan_rules`, `fathom/plan/rule/v1`, in the authority head). See: ADR-0085, ADR-0084.
- **0013: sessions** (`sessions.rs`, `api.rs`; admin §4). A signed message on every request that
  reaches design payload or vault ciphertext, single-use nonces, a browser-held session key, a MAC
  under a site-scoped row key.

**The server can read design data, and says so** (`docs/PHASE-2-STORAGE-DESIGN.md` §2a). Encryption protects the database, backups and disk, not the running process. See: `tests/no_key_protected_data.rs`.

**The password vault, part one** (ADR-0071): device logins sealed in the browser (ADR-0042 Mode A), in the `vault` schema (`crates/fathom-server/src/vault.rs`, `client/src/vault/`, `client/src/components/vault/`). See: `scripts/drive-vault.mjs`.

**Part two, logins Fathom itself can use** (Mode B, migration `0043_vault_fathom.sql`, `crates/fathom-server/src/vault_fathom.rs`): the owner signs a consent over the login's fresh epoch, a second admin countersigns when it is shared, the server seals its copy under `vault.key`, and `vault_fathom::use_login` opens it only for a marked device, writing `vault_read` to the organisation's history first.

**Part three, breach checks** (migration `0044_vault_breach.sql`, `src/vault_breach.rs`, `client/src/vault/breach.ts`): the policy at three levels (a login marked critical, a kind of login, the organisation), the check in a holder's browser against the Have I Been Pwned range API with five hash characters and padding, paced, at unlock and at save, and the "Breach list" column. See: `0045_vault_outside.sql`, `client/src/vault/outside.ts`, `components/vault/OutsideVaults.tsx`, `tests/vault_outside.rs`, `scripts/drive-vault-outside.mjs`, `0047_vault_delinea.sql`.

**Tenant isolation holds at two layers:** an application filter in every repository function, and
PostgreSQL row-level security driven by a transaction-local setting (never session-level: a pooled
connection would carry it to the next request).

**The engine seam.** The server depends on `fathom-schema`, `fathom-graph` and `fathom-id`, loads the
`schema/` tree once at startup and serves `GET /schema/kinds` from it. `fathom-graph` and `fathom-id`
have no caller yet.

**The dependency gate.** Six layers: approval records per crate; licence and source allowlisting with duplicate-version bans; the RustSec check; lookalike-name detection; a publication cooldown; and `scripts/osv-gate.sh`, which sends every (name, version) in the lockfile to OSV.dev because two real advisories were missing from RustSec alone (storage §12.5). See: `./scripts/gate-zero.sh`.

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
- **Sessions and Site access (ADR-0057, 0027-0028).** An account session survives a reload and expires after 1 hour idle or 12 hours at most. Site access needs the live account session and a fresh verification code when the last is over 15 minutes old.
- **The estate index (ADR-0079 decisions 2 to 4, 2026-10-27).** After each accepted save or live change the server rebuilds that design's rows (devices, cards, optics, power supplies, spares) from its own copy, five seconds after the design goes quiet (`estate.rs`, `design_api/estate_routes.rs`, migration 0058).
- **Links between sites (ADR-0079 decision 5, schema 0.32, 2026-10-27).** `ExternalPeer` gains `far_design` and `far_element`. A free port's **Link to another site…** picks the far port from the estate index (device rows carry their ports); the tray, port and cable panels open the far design at that port; Trace offers **Continue in**.
- **Slimmer saves (ADR-0079 decision 6, sign-offs r53, 2026-10-28).** Each checkpoint keeps the newest 500 changes and the provenance still in use (`fathom_workspace::compact`), and the head in memory becomes it; Undo reaches those 500.
- **The Work tab (ADR-0087, sign-offs r74, schema 0.35, 2026-11-02).** Home and the bar gain **Work**: maintenance plans, troubleshooting issues and spares on order, in repair or lent, from every design the caller may read, in **Now** and **Coming up and waiting**, with kind chips, a site filter, **Mine** and finished work behind a button (`components/work/`).
- **Work that clashes, inside one design (sign-off r105 part 1, answered 2026-11-03 with every pick as recommended).** A plan's panel lists **Also on these devices**: another plan still planned or under way, or an open It's down issue, on a device the plan could touch (If paths too), when the windows overlap; a plan with no window, or an unreadable one, overlaps anything, and an issue is open now. See: `components/plans/clashes.ts`, ADR-0107, ADR-0084, `scripts/drive-stops.mjs`.
- **Order types, read and checked (ADR-0084 piece 1 and decisions 14 to 17, sign-offs r103, 2026-11-02).** `crates/fathom-orders` reads an order definition (`order-definition/1`) or a shared field set (`field-set/1`) through the YAML subset and returns every problem with its line: unknown keys, ids that resolve nowhere, a loop across stages, lanes and `needs` … See: `corpus/orders/`.
- **The order engine (ADR-0084 piece 2 and decisions 18 and 19, sign-off r105, 2026-11-03).** `fathom_orders::engine` runs one order from its installed definition and the actions taken on it, and rebuilds it by replaying them: jobs move Waiting, Ready, Done, Cancelled or left out by `when`; stages wait for a sign-off by the stage's power and never by the opener or a worker …
- **Faceplate templates and Cables lists on the server (migration 0076, sign-off r114; 2026-11-09, draft).** `faceplate_templates.rs`: one shared list per organisation, name, role and ports sealed under the organisation content key; anyone with `draw` saves, the maker or a Steward removes; at most 200. See: `cable_views.rs`.
- **Drawn equipment faces (ADR-0101; schema 0.43, migration 0240; 2026-12-12, draft).** Draw faces on a hand-typed box in jot mode: one face at a time at scale, palette of connectors, bays, marks and outline shapes, guides then a 1 mm grid, layout presets, the selection panel. See: `drawn_models.rs`.
- **Orders on the server (ADR-0084 piece 2's server half; migration 0075; 2026-11-03).** `orders.rs` keeps order types (a Steward's, each save a new version, slugs matched to standing teams) and orders (any member opens one; W- numbers from the shared work counter). See: ADR-0092.
- **Orders on screen (ADR-0084 pieces 4 and 5 in part; 2026-11-14, draft).** Steward › Order types (`components/orders/OrderTypesPage.tsx`) lists the types, starts one from a starter in `corpus/orders/`, a blank one or a brought-in `.yaml`, and shows it three ways from the same file: the board (lanes as rows, stages as columns, job cards with team, steps, due … See: `boardEdit.ts`, `order_holds.rs`, `scripts/drive-orders.mjs`.
- **The alpha network-model items, MOD-1 to MOD-7 (sign-off r-model-gaps, schema 0.42, 2026-12-09).** The connector's `whoami` lists each access level, whether the key has it and what it opens, and `keptFromAI` names the kinds no level opens; a reading's `hidden` counts what it left out by kind and why (`keptFromAI`, `needsLevel`, `notOfferedYet`), and a refused add says which. See: `ai_ipam.rs`, `document/powerChain.ts`, `drive-power-lens.mjs`.
- **An AI's ideas for the IP plan (MOD-3's writing half; sign-offs r-model-gaps-build and r-ipam-ideas, 2026-12-11; migration 0133).** `suggest_ip_plan_entry` (and `POST /ai/v1/ip-plan/ideas`) sends one prefix, range, address, reservation, VLAN or ASN from a connection with the addresses level that may propose changes. See: `ai_ipam_ideas.rs`.
- **An AI changes and releases IP plan records, and a person accepts several ideas at once (sign-off ai-ip-plan, look A, 2026-12-20; migration 0305).** `suggest_ip_plan_entry` takes `action` add, change or release; a change or release must name its record and the version the AI read (no version is refused), a record or folder the key's folders do not reach gets the same status and sentence as one that is not there, and runs the same steps (not proven constant-time), and accepting a record that has moved on is refused as stale. A release lists what still uses the record (other plan records, devices drawn in designs the person may open). The AI ideas panel shows a change as before and after; `POST .../ipam/ideas/batch` accepts up to 50 ideas all or nothing in one transaction (preview without `confirm`), each its own history entry, naming ideas that clash. What is checked for overlap: in a VRF that keeps its space unique, two ranges or two reservations may not share addresses (within the batch and against the plan; IPv4 and IPv6); prefixes may nest and ranges may cross prefixes. A batch is applied in one pass, a change that clears a reference runs before the release it frees, and a refused batch costs about what a clean one does. Accepting a single idea runs the same overlap check as a batch, only when the addresses change; space a waiting release frees can be asked for. Devices on release cards are fetched once per panel (`POST .../ipam/ideas/devices`, up to 50 ids), and a release cannot be accepted or ticked until that answer is in. Prefixes and ranges carry an optional `name` (schema 0.53, keys 890 and 891) beside `role`, `vlan` and `note`; they have no gateway field. Up to 50 ideas can be sent in one call (`POST /ai/v1/ip-plan/ideas/batch`, or `ideas` on `suggest_ip_plan_entry`), all checked as if alone and kept all or none; a call is one tick of the per-minute limit, while the day limit and the 100 waiting cap count ideas. Several ideas can be dismissed at once, all or nothing (`dismiss: true` on the batch route, `dismiss_many`; a stale idea can be dismissed). An AI can also suggest a VLAN group to add (add only; migration 0306, `kind` `vlan_group`; never a change or release), and VLANs that name it as `group: "idea:<its name>"`; accepting makes the group first, and accepting a group needs a Steward in the person who accepts (the card says so and holds Accept for anyone else; select-all leaves it out). See: `ai_ipam_ideas.rs`, `PlanIdeas.tsx`, `scripts/drive-ai-ip-plan.mjs`.
- **Firmware downloads belong to a maintenance window (migration 0307).** Start on a plan opens a firmware window for it (`POST .../firmware/windows`, body `design`, `plan`, optional `hours` 1-168); Done or call-off closes it (`.../windows/close`); `GET .../windows/{design}` lists a design's open windows and `.../windows/{design}/{plan}` reads one. Both need `firmware` on the design's own folder and are sealed on the organisation chain in that person's name (`firmware_window_opened`/`closed`); more than 24 hours (the default) needs Steward. A window lapses on its own. A fetch URL can only be issued inside an open window (`window` in the issue body, else 409) and never outlives it; closing a window voids its unused URLs (`voided_at`). The unauthenticated fetch door still reads only its token row, never a design or window. A URL can also be limited to `allowed_sources` (1-64 addresses or ranges, v4 or v6): any other source gets the same 401 as a spent URL and does not spend it. The source is the peer, or the configured trusted-proxy header only from a trusted proxy; an IPv4-mapped IPv6 peer is read as IPv4. The plan panel shows "Firmware window open, closes 14:00" with Close it now. Not yet: SCP/SFTP. See: `firmware.rs`, `firmware/windows.rs`, `PlanFirmwareWindow.tsx`, `scripts/drive-firmware-window.mjs`. A link now needs a list: the server refuses an issue with no `allowed_sources`, refuses any entry wider than /16 (IPv4) or /48 (IPv6) and IPv4-mapped ranges, and the page sends the plan's devices' management addresses, editable, and shows them beside the link. A refused fetch (wrong address, used, voided, expired) is the same 401 but the operator's log names the link id (never the token), the source address and the real reason. **Done voids links not yet used; a download already under way finishes**, because cutting off an image helps nobody (the page's Close button says so). The window line shows whenever a window is open, whatever the stage, so a Done refused for lack of `firmware`, or an undone Start, is seen after a reload. The image's folder is read after the tenant context opens, so a holder of `firmware` on one folder can get links for that folder's images.
- **The IP plan store, server half (ADR-0083 decisions 1, 3, 4 and 5; schema 0.36, field keys 562-636; migration 0065; 2026-11-02).** A fourth schema layer, `plan`, declares eleven kinds (`IpamVrf`, `IpamRouteTarget`, `IpamAggregate`, `IpamPrefix`, `IpamRange`, `IpamAddress`, `IpamReservation`, `IpamVlanGroup`, `IpamVlan`, `IpamAsnRange` … See: `ipam.rs`, `IpPlanPage.tsx` … See: `ipPlanModel.ts`, `api/ipPlan.ts`, `scripts/drive-ip-plan.mjs`, `checks/ipPlanChecks.ts`, `api/estate.ts`, `checks/PlannedMark.tsx`.
- **Who did what on the console, from where (sign-offs r52, 2026-10-27).** Every console and sign-in request writes an `access` line with the client's address and the proxy it came through (`access_log.rs`), also sent to `FATHOM_ACCESS_SYSLOG` when set, best effort (`access_ship.rs`). See: `ActivityPanel.tsx`.
- **Mail, part one (ADR-0085, migration 0079, 2026-11-14).** `src/mail/`: a sealed outbox written in the same transaction as what causes a mail, a worker every 20 seconds with retries (1, 5, 30 minutes, 2 and 12 hours, then failed), and `lettre` for SMTP over the approved rustls (`mail/smtp.rs`, picked on Sign-offs card r141; STARTTLS never falls back to plain, `none` only to loopback). See: `MailPage.tsx`.
- **An AI reads the chosen firmware (2026-12-18, sign-off ai-drafts).** At the layout tier `read_design` shows each model's FirmwareTarget (model, version, platform, note) and a device's `firmware_hold` reason and `firmware_target`, so an AI can draft a firmware plan as an ordinary maintenance plan. The note and hold are typed text: an AI key reads them at layout like a cable label, a view link only with Notes. The image id and SHA-256 are not listed. The allowlist is also the write vocabulary, so an AI may propose FirmwareTarget nodes and these fields; a person accepts each. See: `ai_reading.rs`, `mcp.rs`.
- **An AI reads the work assigned to its person (ADR-0086 decision 1, 2026-12-18).** `my_work` lists the maintenance plans and issues assigned to the person the connection acts for, across every design it may read, each with its steps; `read_work` reads one. Checked against the live assignment at every call, cut to the key's tiers and screened as `read_design` is; the assignee is never shown. Not yet built: narrowing `read_design` itself to assigned work, `suggest_on_work`, the "Your work" kind of AI work and its setting, and the helper's copies. Tests: `ai_reading.rs` and `tests/ai_access.rs` (`my_work_is_what_is_assigned_to_the_person_who_signed_in_in_designs_they_may_read`). See: `ai_reading.rs` (`assigned_work`), `ai.rs` (`ai_my_work`), `mcp.rs`.
- **An AI reads the order jobs its person has picked up (ADR-0086 decision 5, 2026-12-20).** `my_work` also lists each open order's job that the person picked up and still holds: number, order type, job name, state, due time, steps, ticks, the keys it asks for, the stage track by name and state, and the answers of number, yes/no, date, choice and choices fields (the rest are counted as `answers_left_out`). `read_work` with no `design` reads one (`order:<order>:<job>`) straight from its order. Sign-off ai-drafts-2, tier A: the whole item is notes-tier, so a connection below the notes level, or one limited to some folders (an order has no folder), is shown none, and so is every connection in an organisation with any folder marked no-AI (a job can name a device in any folder). Who picked up anything is never shown. The orders read are those the person holds a job on right now, found in SQL from the plain `order_job_holds` rows (migration 0304, rewritten whenever an order's standing is stored; an order from before it is indexed, up to 200 a call, each under its own row lock, before the answer; while more remain a `still_indexing` notice says how many), at most 200 newest first; past that, and for an order that cannot be read, `my_work` carries a `Notice` entry instead of going quiet. Suggestions on an order are not built. Tests: `tests/orders.rs` (`an_ai_sees_*`, `a_job_held_on_the_oldest_order_*`), `ai.rs` (`order_jobs_need_every_folder_and_the_notes_level`), `order_jobs_are_shown_only_to_every_folder_notes_connections_*`, `tests/ai_access.rs` (`my_work_and_read_work_show_the_order_jobs_*`, through the connector). See: `orders.rs` (`ai_jobs`), `ai.rs` (`ai_order_jobs`), `mcp.rs`.
- **An AI leaves a few words on an order job its person holds (ADR-0086 decisions 1 and 5; sign-off ai-drafts-2, order mode A: words first; 2026-12-22).** `suggest_on_work` (work `order:<order>:<job>`, text up to 1000 characters over at most 12 lines) keeps a note sealed under the organisation key (migration 0310, `ai_order_notes`), refused with the same `NotFound` as `read_work` unless the person holds the job now and the connection is shown order jobs (notes level, every folder, no no-AI folder). A password-shaped note, or one with a control, invisible or direction-changing character, is refused whole. It needs the `doing` kind of work at Ideas or more, which is Off unless the server's administrator, the organisation and the key raise it. The limit is shared with the connection's other ideas; 5 waiting per job and 100 per organisation. Making, dismissing and closing a note are each filed on the organisation's chain, and a stopped or disabled key's notes are not shown. A note moves nothing: the engine never sees it. The person reads it on the job card in the order page (marked AI note, from the connection's label), and Dismiss seals it over with nothing; a stopped connection's waiting notes close with it. Only the person it was left for reads it. Applying a suggestion through the engine (mode B) is not built. Tests: `tests/orders.rs` (`an_ai_note_on_a_job_is_kept_sealed_*`), `tests/ai_access.rs` (`an_ai_leaves_words_on_a_held_order_job_*`, which checks the Off-by-default refusal), `client/src/api/aiOrderNotes.test.ts`; drive: `scripts/drive-orders.mjs` N1/N2. See: `ai_order_notes.rs`, `design_api/orders_routes.rs`, `OrderPage.tsx`.
- **An AI drafts runbooks (sign-off ai-drafts, 2026-12-19; migration 0303).** A fifth kind of AI work, `docs` ("Draft documents"), sits beside design, plans, issues and doing in Admin › AI, Steward › AI rules and each connection. The admin's default ceiling and a new connection hold it at Ideas; a row stored with four entries reads with `docs` at Ideas. At Proposes and the notes level an AI may add or set a `Doc` (title, body, kind, how) that a person accepts; the text is checked line by line as a person's doc is, and a view link never carries a doc. See: `ai_work.rs`, `ai_change.rs`, `ai_reading.rs`, `client/src/components/ai/WorkTable.tsx`.
- **Mail, part two: notices (ADR-0106, migration 0136, 2026-12-12).** Work notices to the assignee from the estate rebuild (assigned, not to plan, started, done, due tomorrow; never about their own change), order receipt and finished, and security mails (a new place signed in, an AI key stopped by someone else, a changed notice address, and since 2026-12-22 a changed password, app or passkey, to both addresses). See: `account/MailSettings.tsx`, `mail/people.rs`, `mail/notices.rs`, `design_api/mail_routes.rs`.
- **Passkeys (ADR-0100, migration 0100, 2026-12-11).** A passkey beside the app code, as the phishing-resistant second factor NIST SP 800-63B-4 asks AAL2 to offer. WebAuthn is hand-written (`src/webauthn.rs`: ES256 only, COSE key and DER parsed by hand and fuzzed, high-S normalised); `src/passkeys.rs` keeps sealed rows and spends registration challenges once.
- **Shipping the trail to a log server (sign-off d49, migration 0150, 2026-12-11).** `src/log_ship/`: a Steward turns it on in Steward › Estate › Log shipping (`GET/POST /organisations/{o}/log-shipping`, `.../look`, `.../test`). See: `outbound_tls.rs`, `config.rs`, `log_ship/facts.rs`. Turned off or pointed at another host, the log server that is left is still sent what waited for it for up to 24 hours, ending with an entry that says so (`log_ship_leaving`, migration 0308).
- **Trail reading per folder and putting back a colleague's change (sign-off d49).** A folder's Steward can hide the Trail panel of every design in it, and in the folders inside it, from view-only readers (`trail_reading.rs`, `scope_trail_reading`, chain entry `TrailReadingSet`); a design open to someone who can only view then carries `fathom-trail: hidden` and the client draws no Trail panel.
- **Second admin and setup code (ADR-0108):** a second admin signs open requests from Health or Accounts
  (`GET /admin/pending`), a request can be cancelled, and the admin who asked hands a new admin their setup code,
  shown once with its `/setup#op_…` address, never mailed. A code another admin issued sets a first password only.

---

## The browser client

`client/`: React, Vite, React Flow, plain CSS. Typecheck, tests, build and `gate-npm` are green.
Surfaces are specified in `docs/UI-SPEC.md` and `ADR-0060`/`0061`.

**The look** (#139; UI-SPEC "Look"): Hairline with the Blueprint finish. Square flat buttons with spaced-capital labels, grouped buttons in one frame, frosted pop-overs, a selection as four corner ticks, every duration a token and off under reduced motion. See: `styles/frost.test.ts`, `drive-fresh-install.mjs`, `scripts/drive-lib/kit.mjs`.

**Hints and leaving** (sign-off r147). A control in the bar, the tool row, the zoom pill or the dock shows a card on hover or keyboard focus: its name, one plain sentence, its key (`shell/hints.ts`, `Hints.tsx`; the words in `hintWords.ts`). See: `shell/ghost.ts`.

**Dialogs arriving and leaving** (r149, r151). A dialog that once cut in arrives as a menu does, in `--m-pop`: the sheet, card or panel fades and drops 4px (`fathom-pop-in`), and the wash behind it, or a whole page laid over the design, fades in (`fathom-fade-in`, `styles/base.css`). See: `shell/arrive.test.ts`, `shell/ghost.ts`, `shell/leave.test.ts`.

**Sign-in and the console**
- **Enrolment and sign-in, both planes.** A token's prefix names its door (`op_` operator, `inv_` invitation). Enrolment makes a non-extractable keypair before the request goes out. See: ADR-0056, `SignIn.tsx`, ADR-0065, `InviteWhileSignedIn.tsx`, `scripts/ci/first-operator-signin.mjs`.
- **Operator console** (`components/console/`), tabbed Accounts · Organisations · Operators · Settings (· Issued once this session has minted a token): account shells and invitations, organisation shells and claims, operators, console placement and the SMTP setting. See: ADR-0057, ADR-0108, `docs/ENGINES.md`.
- **First Home for the person who set the server up** (ADR-0069; sign-off r123): with no organisation yet, two cards side by side, under Home's tabs. **Open sample** makes the practice space and opens the sample home lab (r147: the card says what it opens; "practice lab" names only the sample with mistakes). See: `components/home/ownNetwork.ts`, `scripts/drive-own-network.mjs`.
- **Home** has tabs (ADR-0060 decision 7): Designs, Passwords, Steward (called Organisation until 2026-10-27; admins and folder stewards; a rail of People, Waiting for you (N), Folders, Passwords, AI and AI rules), AI (someone named to connect AI apps who stewards nothing: the AI page alone), and Admin (the console, only where it answers). See: ADR-0074, `Shell.tsx`, ADR-0095, `components/places/overview.ts`, `EstateOverview.tsx`, ADR-0079.
- **About Fathom** (You panel) lists every shipped library and licence; `scripts/licences-npm.mjs` fails
  CI when a package's licence is off `deny.toml`'s list or the list and lockfile disagree (`--write` fixes).
- **What a pasted Junos SRX config now records for the path trace** (ADR-0061 item 9, schema 0.17). See: `value.rs`.
- **Path trace** (ADR-0061 item 9, schema shapes in 0.17). `fathom-inventory/src/trace.rs` walks cables and patch panels, VLANs at switches, a route lookup at each routed device (connected and static, longest prefix) and the firewall (zones, then every policy in device order with "matches / doesn't match / can't tell" and the reason). See: `corpus/dict/junos-srx/README-routing.md`, `corpus/dict/junos-srx/security-nat.yaml`, `trace/marks.ts`, `trace/pathBoxes.ts`, `drawing/restyledNodes.ts`, `scripts/drive-trace.mjs`.
- **Load balancers: virtual addresses and pools** (ADR-0093, accepted; schema 0.43; F5-0 to F5-3 and F5-5 of #393). See: `drawing/VirtualAddressesSection.tsx`, `document/loadBalancers.ts`, `trace/lb.rs`, `scripts/drive-load-balancer.mjs`.
- **Sample home lab and the five first steps** (r15-start, round 10). Home's "Open the sample home lab" builds `corpus/samples/home-lab.json` (11 devices, 12 cables, VLANs 10 and 30) with the editor's own commands and saves it as the person's own design. See: `trace/pathFrame.ts`, `trace/fade.tsx`, `scripts/drive-sample.mjs`.
- **Explainers in the app** (ADR-0066 item 1.1). `GET /learn/explainers` serves every entry in `corpus/explainers/` (loaded once at startup with the rest of the corpus). See: `client/src/components/learn/context.ts`, `corpus/explainers/network-basics.yaml`, `scripts/drive-learn.mjs`.
- **Guided lessons** (ADR-0066 item 1.3, round 10 lessons B). Home lists the lessons in `corpus/lessons/` (VLANs, single points of failure, firewall policy order); Start builds a fresh copy of `corpus/samples/small-office.json` See: `client/src/engine/lessons.test.ts`, `scripts/drive-lessons.mjs`.
- **Lesson builder** (ADR-0066 §2, schema 0.27). See: `client/src/engine/lessons.test.ts`, `scripts/drive-lesson-builder.mjs`.
- **Cards and optics** (ADR-0073, schema 0.28). A `Card` sits in a slot of a chassis or of another card (`HasCard`); its ports stay on the chassis and point at it (`OnCard`). An optic is the port's `transceiver` value (type, vendor, part, serial, wavelength), Absent for an empty cage. See: `document/facts.ts`, ADR-0076.
- **Spares and stores** (ADR-0076, schema 0.29). `Store`, `StockItem` and `StockLevel` hang off the root. Inventory › Parts › On hand lists what is on hand, on order, away for repair, lent and retired, says which models are below the level kept, and holds the stores (each with its own page, bin by bin) and the levels. See: `document/stock.ts`, ADR-0075.
- **Inventory table with pages and shared custom fields** (schema 0.16, ADR-0062). Field definitions are an organisation-wide server store (migration 0035); a value is a `FieldValue` node in the design. See: `shared_views.rs`, `scripts/drive-shared-views.mjs`.
- **Docs and Maintenance in Inventory** (#375, INV-2). Two more kinds in the side list's third group, read from `document/docs.ts` and `document/plans.ts`, no new schema. Docs: title, what it is about (device, port, cable, rack, model or the design), files, links, last changed; a row opens the doc in the Docs panel. See: `scripts/drive-work-kinds.mjs`.
- **Shipments on spares** (#376, INV-3, ADR-0096 accepted, schema 0.45). A spare on order is marked Shipped (carrier and tracking number, both optional and typed; Fathom never looks a number up) and arrives into a store and bin as a spare; each is one undo step. See: `ai_reading.rs`, `scripts/drive-shipments.mjs`.
- **Firmware on spares** (#377, INV-4, schema 0.45 shared with INV-3). A spare records the firmware it carries (`StockItem.version`) and the scheme it is read in (`StockItem.platform`, filled when the version is written from the model's chosen version or a device of that model). See: `scripts/drive-spare-firmware.mjs`.
- **Device docs and runbooks** (#59, sign-off d59; schema 0.46). A doc has a kind (`Doc.kind`: Device page, Runbook, Incident, Overview, Note; absent reads as a note). See: `document/docRefs.ts`, `docFacts.ts`, `document/devicePage.ts`, `document/docHistory.ts`, `scripts/drive-device-docs.mjs`.
- **IP and VLAN tables, file importer** (ADR-0067): Inventory Prefix and VLAN kinds derived from the drawing, and one importer (CSV, NetBox, Proxmox, nmap).
- **Links from addresses** (card research-engines-pastes, pick A; ADR-0046: suggestions, never facts). See: `checks/addressLinks.ts`.
- **Suggestions from what a switch knows** (ADR-0046: suggestions, never facts; one undo step; the pasted text is never kept). A neighbour list (`show lldp neighbors` on Junos, Cisco, Arista; `lldpcli show neighbors`; Cisco `show cdp neighbors` and its `detail` form) suggests cables between drawn ports (`document/neighbours.ts`, round 15). See: `document/hosts.ts`, `document/facts.ts`, `scripts/drive-suggest.mjs`, `scripts/drive-hosts.mjs`.
- **A folder of configs dropped on the canvas** (round 29, card r29-pull A: what a backup playbook saves). Every file goes through the same gate and reader as a paste and is matched to a drawn device by the hostname it names, or by its file name when it names none (`components/paste/configFolder.ts`, `FolderCard.tsx`). See: `scripts/drive-folder.mjs`.
- **Cable corrections from the floor.** Anyone with Read on a design's place sends "Traced ✓", "Label wrong" or "Not here" about a cable (`cable:` and a ULID); someone with Draw accepts or dismisses it.
- **Verify counts, the server store (ADR-0094; VER-1; server and client API; the screens are the next entry; migration 0082).** A count is one run of Verify over a room, rack, store or site (a site is its `premises:` node), with its scans: what a camera or a person read, the bucket the client put it in (found, elsewhere, unknown, repeat) and the node it matched. See: `client/src/api/counts.ts`, `counts.rs`.
- **Verify screens (ADR-0094; VER-2 and VER-3; client only, no server change).** On a phone, the Scan sheet has a count mode (`components/verify/`): each read is matched in the browser, in the decision-8 order (a Fathom label for this origin and design, then a serial on a Chassis, Card, PowerSupply, PassiveNode or StockItem), put in found … See: `inventory/lastVerified.ts`, `scripts/drive-phone.mjs`, `scripts/drive-verify.mjs`, `drive-phone.mjs`.
- **Receive and Unsorted (ADR-0094; VER-5; migration 0120; schema 0.44).** On a phone, Inventory's **Unsorted** entry (third group, after Counts) has "Receive into <the Where scope>", which opens the Scan sheet in receive mode (`components/receive/`): every read is kept at once as an Unsorted entry (what was read, where, who), and each row takes up to two photos and a note. See: `jpeg_clean.rs`, `unsorted.rs`, `client/src/api/unsorted.ts`, `scripts/drive-verify.mjs`, `receive/useReceiving.ts`, `receive/receiveOrder.ts`.
- **Fathom's own AI, settings only (2026-12-25; ADR-0109 step 1; `crates/fathom-server/src/in_app_ai.rs`).** Admin › AI gains a form for the provider (Anthropic, OpenAI, Google Gemini, or an OpenAI-compatible server the operator listed in `FATHOM_AI_HOSTS`), the model (no default) and an API key (required for every provider), saved as the `ai` site setting through the §5.3 path (first save at once, later ones after the delay, cancellable by any admin, with a second signature where another admin can give one). A hosted provider's host is fixed in code and cannot be given; a compatible host must match a listed one exactly. Mistral is refused until its retention and training are established. A model name is plain (a `/` only for a compatible server), the co-signer's card says provider, host and model (never the key), a waiting change is listed with Cancel, and Remove takes the setup away. `GET /admin/ai/in-app` says what is saved and whether it would run (the server switch on Admin › AI, which stops this at once, decides), never the key. **No model is called yet.** See: `tests/placement.rs` (`the_ai_setting_is_checked_at_the_door_sealed_and_never_shown_back`), `tests/operators.rs`, `scripts/drive-in-app-ai.mjs`.
- **A design kept from every model (2026-12-25; ADR-0109 step 2, migration `0331`; `crates/fathom-server/src/design_ai_block.rs`).** Anyone who can Draw on a design can mark it "never to a model" (command palette: Keep this design from AI); only a Steward clears it. Both are filed on the organisation chain (`design_ai_blocked`, `design_ai_unblocked`), naming the design and the actor. A marked design is left out of the connected-app list, answers a read as *not found* exactly like a design never made, and while any design in an organisation is marked its order jobs stay hidden from AI too. This binds the connected apps already built, not only the in-app AI. **No model is called yet.** See: `tests/ai_access.rs` (`a_design_marked_never_to_a_model_is_not_listed_and_reads_as_not_found`), `scripts/drive-ai-block.mjs`.
- **Fathom's own AI answers a person's question about a design (2026-12-26; ADR-0109 step 4; migration `0334`; `in_app_ai_ask.rs`, `design_api/ai_ask_routes.rs`).** Command palette: *Ask AI about this design*. The route reads the design as the person (their own Read right; the organisation's AI setting and list of people; folders kept from AI and designs marked never-to-a-model read as "AI cannot read that design", the same words as a design that is not there), builds the layout reading (`ai_reading`, layout tier only: more than names, it holds OS and firmware versions, plan and issue wording and spares' bins), refuses a question that the strict secret check flags (some that only name a password too), counts the person's, the organisation's and the server's (`FATHOM_AI_DAILY_CALLS`) day caps in one transaction (`in_app_ai_asks`; defaults 20 and 200), files *attempted* on the organisation chain in the same transaction, commits, and only then sends. The answer is plain text; nothing in it is acted on; no tools. Sent: the instruction, the reading and the question. See: `tests/ai_access.rs` (`a_person_asks_about_a_design_and_only_the_layout_reading_and_the_question_are_sent`), `in_app_ai_ask.rs` tests, `scripts/drive-ai-ask.mjs`.
- **A documented, versioned API (2026-12-26; ADR-0116; migration `0340`; `ai_api.rs`, `crates/fathom-server/api-openapi-v1.json`, `docs/API.md`).** `/api/v1` reads and proposes through the same allowlist as the AI door; a key opens a door only if made for it (`audience`, sealed, filed on the chain); the API has its own site and organisation switches (off by default) and daily per-key and per-organisation counts held in the database. Held until the beta. See: `tests/ai_access.rs` (`a_key_opens_only_the_doors…`, `a_sql_edit_that_adds_the_api_door…`, `an_api_key_has_a_daily_ceiling…`, `the_api_shows_no_more_than…`, `the_openapi_description_matches…`).
- **Fathom's own AI can read addresses and notes where a Steward chooses (2026-12-26; ADR-0109 step 5; migration `0330`; `ai::set_in_app_tiers`, `design_api/ai_routes.rs`, `components/ai/InAppTiers.tsx`).** Layout always; addresses and/or notes only as a Steward ticked, within the organisation's ceiling, stored on the sealed AI policy row, filed on the organisation chain (who, which tiers), read fresh at every question (off applies at the next one), and named on the ask sheet for every question and answer. See: `tests/ai_access.rs` (`a_steward_chooses_what_fathoms_own_ai_reads_and_it_is_filed_shown_and_off_at_once`), `scripts/drive-ai-ask.mjs`.
- **Fathom's own AI: the first call, a connection test (2026-12-25; ADR-0109 step 3; migrations `0332`, `0333`; `in_app_ai_call.rs`, `vault_outside/https.rs`).** Admin › AI gains **Test connection**: one call to the saved model with a fixed one-word prompt and no design text. Stopped by the server switch; counted against `FATHOM_AI_DAILY_CALLS` (default 100 a day, `in_app_ai_usage`); every call, made or refused for the cap, is on the site chain (`in_app_ai_called`: provider, host, model, operator, outcome, tokens; never the prompt, answer or key). The client connects only at checked addresses (a hosted provider: all public; a listed host: never loopback, link-local, metadata, multicast or reserved), follows no redirect, and sends pinned headers (the key in one header, Gemini's `x-goog-api-key`, never the URL). A provider's own error text is never repeated. No design text is read or sent yet. See: `in_app_ai_call.rs` tests, `vault_outside/https.rs` tests, `tests/operators.rs` (`the_connection_test_calls_once_is_capped_and_is_on_the_chain`).
- **Every stored picture is cleaned on the server (2026-12-22; `crates/fathom-server/src/image_clean.rs`).** A doc's files, device photos and floor-plan pictures (`design_api::store_file`) and Receive's photos (`unsorted::add_photo`) go through one step. JPEG goes through `jpeg_clean`; PNG, GIF and WebP keep only the chunks that draw the picture (a PNG loses eXIf, tEXt, iTXt, zTXt, tIME, iCCP and any private chunk; a WebP loses EXIF, XMP and ICCP and the flags that name them; a GIF loses comments and every application extension but the loop, and its loop and graphic-control extensions are rewritten to their defined bytes). What is kept of the Exif is the Orientation tag alone, in a 26-byte block, so a photo taken sideways is not shown sideways; a bare Adobe APP14 is kept so an RGB JPEG keeps its colours. Any other picture format is refused, an SVG is refused (it is text that can hold script and metadata), and a picture behind a `%PDF-` header is refused. The server answers a stored picture with the kept bytes' SHA-256 and size (`{id} image {sha256} {size}`) and the client records those, since the kept bytes are not the bytes it sent; the new page posts to `.../files/v2`, and a page from before posts to `.../files`, where a picture is refused with a reload message. Pictures stored before this still carry what they came with. See: `tests/image_clean.rs`, `tests/photos/SOURCE.md`.

**The canvas** (one canvas, detail by degrees; ADR-0060)
- **Racks and devices.** Opening a design reads the plain face (ADR-0049) and draws racks with rails, U numbers, hatched free runs, device boxes and ports that fade in toward the faceplate. See: `racks/zoomAim.ts`, `geometry.ts`, `design/resume.ts`, `drive-sample.mjs`.
- **Rear elevation** (ADR-0050): every rack has front and rear; supplies are parts in slots with their own serials; *single-fed* and *one fitted* are derived. Racks have a row and bay. See: ADR-0074, `scripts/drive-rack-place.mjs`, `drawing.css`, `drawing/movedNodes.ts`, `drive-sample.mjs`.
- **Spot unknown** (#295, schema 0.51). A device can be in a known rack at an unknown unit (`MountedIn` with no `position_u`; `commands.ts` `mountSpotUnknown`). It draws in a dashed "Spot unknown" strip under the frame (`geometry.ts` See: `view.ts`.
- **Shelves, surfaces, sketches** (ADR-0051): shelves take units and slots; devices fix to a wall, floor, desk, ceiling or board. A closet's walls, desks and ceilings stand in columns beside its racks, tallest first, each at least as tall as the tallest rack there, or 42U with no rack (`drawing/rows.ts`
- **Cables.** Bundles fan open on hover; a hovered or selected cable lights its whole path; a cable leaving
  the closet ends in a dashed portal tray. PSU inlets on the rail. Ports sit at catalogue row and column;
  cables leave a port's own edge. At 200%+ a bundle splits with port labels.
- **Free boxes, lines, areas** (ADR-0060 step 7, schema 0.13). Small ink circles on a selected free box draw a line or add a dashed box. Marquee select, copy, paste, duplicate, alignment guides, arrow-key nudge, an Align / Spread / Group / Label menu, labels and areas that carry what sits inside. See: `racks/canvasSpots.ts`.
- **Look switch** (ADR-0061): Rack (faceplates, dressed cables) or Diagram (plain labelled boxes, square
  lines in sheath colour, view-and-select). Kept per browser, account and design (`drawing/look.ts`). A
  cable whose far end is off screen draws as stubs ending in a tag that pans to it (`drawing/stubs.ts`).
- **Back button** (ADR-0068 §2, `components/racks/JumpTrail.tsx`, `jumpTree.ts`): one "Back to ..." button over the canvas, with a ▾ beside it that unfolds a tree of where you are inside the design (design, rack, shelf, device, close-up or open, port; each line a name and a kind word, the current one marked "you are here"; past six levels the middle folds to "N more").
- **Equipment list** (the "Equipment" tab on the right edge; it opens by itself on a design with no devices only until the person closes it once on that design (kept per browser, account and design, `design/resume.ts`), after which opening that design leaves it shut; the empty canvas has an **Add equipment** button that still opens it, ADR-0068 §3): search …
- **Swap a device's model, keep its ports** (sign-off r28-swap, defaults pending the owner's pick). "Swap model…" on a device's Details tab (`document/swapModel.ts`) keeps the device and every port the new model has by name, same face first; a kept port keeps its cable, tie and notes.
- **Right-click menus** (sign-off r58): a device has one grouped list (Look, Work on it, Copy, then Remove apart), the same on right-click, in its panel's ⋯ menu, in Ctrl K and on Inventory rows; what cannot be used yet stays, greyed, with the reason, and keys come from the shortcuts table (Cmd on a Mac).
- **Whose the arrow keys are** (`shell/keyOwner.ts`). The drawing listens on the whole page, so a thing picked with the pointer is nudged or removed with no press on the drawing first. See: `drive-undo-notes.mjs`, `drive-back-tree.mjs`, `drive-open-device.mjs`.
- **A pick is answered once** (`racks/focusRequest.ts`). A thing picked in Search, or shown with Show on rack, is selected and brought to the faceplate stop, and a device is opened. See: `drive-undo-notes.mjs`.
- **Enter selects what the keyboard is on** (`drawing/nodeKey.ts`). React Flow puts every device, rack, shelf, wall and cable in the Tab order, and its own Enter marks a thing selected in its store only. See: `drive-undo-notes.mjs`, `drive-sample.mjs`.
- **The keyboard's way round the drawing** (r159). A device on a wall, a desk or a ceiling takes a Tab stop, right after its wall and left to right (`drawing/ownStop.ts`), and Enter selects it as a press does; a thing on a shelf was already a button. See: `drawing/toDrawing.ts`, `drawing/PortPick.tsx`.
- **Things on the drawing say their names** (`drawing/thingSays.ts`). Everything on the drawing that takes the keyboard has a name for a screen reader, handed to React Flow as `ariaLabel`. See: `thingSays.test.ts`, `drive-sample.mjs`.
- **A port says what it is, wherever it is drawn** (`drawing/faceplate.ts` `portSays`). A port's button has one set of words as its tip and as its name for a screen reader: the port, its connector, where it sits on the plate, an optic or an empty cage, and cabled or free. See: `drive-sample.mjs`, `ShelfPlate.render.test.ts`.
- **A device on a wall answers as one in a rack does** (`drawing/SurfaceNode.tsx`, `drawing/ownPress.ts`). A wall, a desk and a ceiling keep a press on one of their things to themselves, and the quick card, which listens on the document, never heard it. See: `quickCard.ts`, `Drawing.tsx`, `drive-sample.mjs`.
- **A port answers when it is drawn, and only then** (`drawing/ChassisNode.tsx`; `drawing.css` `.drawing-chassis__ports--undrawn`). Below the 125% band a rack device's ports are not drawn, and they are now out of reach as well: a press, a pointer at rest, a right-click, a double-click or a drag where one lies is the device's.
- **On a wall a cable gives way to what it is drawn over** (`drawing/cableYield.ts`, `drawing/CablesYield.tsx`; `drawing.css` `[data-cables-yield]`). See: `cableYield.test.ts`, `drive-sample.mjs`.
- **Far out, a cable's coloured end stands for its cable** (`drawing/cableEndSpot.ts`; `ChassisNode.tsx` `CableEndSpot`). Below the 125% band each cable ends on a rack device in a coloured square where its port is. See: `cableHover.ts`, `PortPeek.tsx`, `cableEndSpot.test.ts`, `cableHover.test.ts`, `ChassisNode.render.test.ts`, `drive-sample.mjs`.
- **A shelf and the things on it answer like a device in a rack** (`drawing/ShelfPlate.tsx`; `Drawing.tsx` `onSelectOccupant`). A press on a shelf gets the shelf's card: where it is and what is on it. See: `doubleClick.ts`, `keepInView.ts`.
- **Where the quick card hangs** (`drawing/quickCardPlace.ts`, pure; `QuickCard.tsx` reads the boxes). Right of the thing on a dotted line, or left of it when the canvas has no room on the right. See: `drive-sample.mjs`.
- **A press at the edges of things** (sign-off r167; `drawing/ownDoubleClick.ts`, `drawing/cableMeant.ts`, `drawing/dragLost.ts`, `buildDrawingNodes.ts` `racksStay`). Five things a double-click or a drag got wrong where one thing meets another. See: `PortPeek.tsx`, `shell/hintWords.ts`, `drive-sample.mjs`, `drive-rack-place.mjs`.
- **The arrow keys go through an open menu's rows** (`shell/menuKeys.ts`, wired in `shell/Popover.tsx`, so in every menu the bar opens: the design's, Sample, Doing, the account's, the lens's, Layers, Look, Views and the zoom stops; and in the ⋯ of the It's down panel, the one panel head that has rows). See: `drawing/ContextMenu.tsx`.
- **A menu, finished for the keyboard** (`shell/Popover.tsx`, `shell/menuKeys.ts`). Opened from the keyboard, a menu starts with the keyboard on its first row (`pressedByKey`: a click with no click count); opened with a press, the keyboard stays on its button. See: `shell.css`, `drawing/Editor.tsx`, `drive-sample.mjs`.
- **The shortcuts sheet and the keys agree** (`shell/shortcuts.ts`; `drawing/nodeKey.ts` `escapeClears`). The sheet says Esc clears the selection. In the Diagram look it did nothing; it now clears the selection there as it does on the Canvas. See: `drive-sample.mjs`, `drive-shortcuts.mjs`.
- **One home for every control** (ADR-0091, sign-off r116, 2026-11-12). The bar is the same on Canvas, Diagram, Inventory and Sheet and holds Undo and Redo; the lens is in each view's tool row; the bottom pill is zoom only. See: `shell/PanelHead.tsx`, `shell/clickAnswer.ts`, `drawing/doubleClick.ts`, `design/useDesignEngine.ts`, `inventory/elementRow.ts`.
- **Quick card and peek** (sign-off r59, r66; `drawing/quickCard.ts`, `scripts/drive-quick-card.mjs`). A click on a device (or one of its ports), rack, shelf, cable or free box also puts a small card beside it on a dotted line: what it is, its name, the management address with Copy, model, place and ports, and Details, which shows the panel even when it was folded. See: `PortPeek.tsx`, `quickCard.ts`, `drive-sample.mjs`.
- **Shelves** (r56, `scripts/drive-shelf-room.mjs`). A shelf draws as a tray: hairline sides, an ink lip the things stand on 2px clear of, its name as a caption, names whole, what does not fit folded into one "+N". See: `drawing/cablePhysics.ts`.
- **The panel** (r57, r60, r65). Its foot sits on the bottom edge on every tab; inside an opened device it says **Back** instead of Open inside. It ends with **Also in**: the plans that touch the device, its open checks and AI ideas about it. See: `shell/clickAnswer.ts`, `drive-sample.mjs`.
- **Model suggestion** (`document/guessModel.ts`, `scripts/drive-model-guess.mjs`).
- **Open a device, paste a config anywhere** (ADR-0060 step 8). Right-click Open or double-click enters "jot mode" (`components/jot/`): the device large with its ports, equipment dragged in, cables dragged port to port, Config and Inside buttons, Esc out.
- **The bench** (ADR-0102, `components/bench/`). Pull out a rack, shelf, wall, device or a picked group
  and they open together; Bring in… adds more by name; Turn round shows rears, inlets and a free box's
  sides; a cable drawn there is recorded as on the rack. Where things sit is never kept; Delete pushes a
  plate back and a lead in hand from it springs back. Driven by `scripts/drive-bench.mjs`.
- **Config drawer and inside stop** (ADR-0052): the gate runs in the browser; a driven run proves seven
  device-length credentials absent from every save body. The drawer shows the six rules, a black block
  where a value was destroyed and a lit port per built line. Readers see text only. Inside shows a
  firewall's zones, interfaces, policy rail, routes and tunnels, never a verdict.

**Inventory, notes, undo** (ADR-0053, 0058, 0059)
- Two places over one document: Canvas and Inventory. Inventory has a rail of kinds, a device grid grouped per rack, the Gaps section, one page as the editor, and Show on rack. A column is at least as wide as its head needs, sort mark included, so no head is cut (`inventory/headRoom.ts`; r149). See: `networks-derive.ts`.
- **Docker from a paste** (MOD-8, #412). `docker ps --format json` lines or a compose file pasted on the canvas open a card: which server, one tick per container with networks and ports, then Add in one undo step. See: `fathom-ingest/src/docker.rs`, `scripts/drive-docker-paste.mjs`.
- **Guards** (code-structure review M9). A guard refuses one write; one set of tables in `fathom-workspace/src/guards.rs` (a row and a function each), run by the server where a change is applied (`heads.rs`, via `change_guards.rs`) and on an AI idea's change when it is built, and by the browser through `OP_GUARD_CHECK` See: `document/guards.ts`, `designs.rs`, `hostnames.ts`, `docker.ts`, `networks.ts`.
- **Wi-Fi networks** (MOD-10, #414; schema 0.47). A network lives in the design on its Site (a design with none gets one when the first network is added) and is linked from each access point that broadcasts it. See: `WifiSection.tsx`, `document/wifi.ts`, `document/guards.ts`, `WifiTab.tsx`, `estate_wifi.rs`, `scripts/drive-wifi.mjs`, `scripts/drive-lib/realServer.mjs`.
- **Public hostnames** (MOD-11, #415; schema 0.47). A hostname lives in the design on a Site (the device's, else the first; one is made in the same batch when there is none), is answered by a container, a published port or a device (`ServedBy`) and routed through a proxy container or device (`RoutedVia`, with TLS that ends there or passes through). See: `HostnamesSection.tsx`, `document/hostnames.ts`, `siteOwned.ts`, `scripts/drive-hostnames.mjs`.
- **DNS servers** (MOD-12, #416). A device or a container can run DNS servers (`DnsServer`: software, role, outside forwarders, a note); one forwards to another in the design with a `Forwards` edge, for every name or one domain, and serves zones (`DnsZone`, held by a Site, `Serves`). See: `components/drawing/DnsSection.tsx`, `document/dns.ts`, `guards.rs`, `corpus/dict/opnsense/README-config-xml.md`, `scripts/drive-dns.mjs`, `scripts/drive-opnsense-paste.mjs`.
- **Fits a tablet and a phone** (INV-6). `scripts/drive-inventory-polish.mjs` opens every kind and its first page at 1440, 768 and 390 px, light and dark, and fails on anything that runs off the side, a control with no name, a label cut without an ellipsis, two controls over each other, or a sentence outside its box. See: `docs/plans/inventory-baseline.md`.
- **Coming back finds it as left** (owner, 2026-11-02). Leaving Inventory or the Sheet for the canvas and
  returning keeps the list, filter, sort, Where, scroll, the open page and its tab, and Parts' On hand. Only
  something newly picked on the canvas is carried back (r60), opened over the same list. The Work tab keeps
  its filters for the session. `scripts/drive-keep-place.mjs` drives it.
- **The Sheet stays a spreadsheet** (owner, 2026-11-12; sign-off r127). On the Sheet a click only selects a cell; double-click, Enter, F2 or typing edits any editable cell, the name too. See: `scripts/drive-keep-place.mjs`.
- **One edit of a cell is one change, and Esc writes nothing** (r151). Enter and Esc hand the keys back to the grid, which blurs the editor before the table has drawn again. See: `inventory/DataTable.tsx`, `drive-inventory.mjs`, `drive-first-design.mjs`.
- **Notes** are nodes on a device, port or rack: pasted through the gate or stored as typed, and saying so.
- **Undo** is a new batch of reversing operations; only your own batches, and a colleague's later change refuses by name. The trail shows sealed and pending, with a comment on the next change. See: `document/undo.ts`, `drive-sample.mjs`, `drive-first-design.mjs`, `design/undoWords.ts`, `design/changeToast.ts`, `racks/trail.ts`, `drive-undo-notes.mjs`.
- **Trail filters, plan view and Put this back (sign-off d49).** The Trail panel filters by who, when, what kind (devices, cables, addresses, docs, plans, other), on which thing and under which maintenance plan (`racks/trailFilter.ts`); "N of M changes · Show on canvas" marks the matching things in the plan colour. See: `document/undo.ts`.
- **History trail follow-ups (r161).** A device with no name is told apart by where it stands, "an unnamed device in R1 U12" or "on Shelf A", in the trail, in Undo's sentences and on the "changed just after you" card (`document/liveDoc.ts` See: `racks/trail.ts`, ADR-0053, `document/undo.ts`.
- **Tags** (schema 0.12): chips on devices, ports, cables, racks, premises, VLANs, Docker networks, containers; "Add tag" suggests existing ones; quick search finds by tag; tags are a Cables list group.
- **Organisation tags** (sign-off d86, migration 0160, ADR-0059 as amended): Steward › Tags keeps the organisation's list, each tag with a one-line meaning and how many designs and things carry it; only the organisation's Steward changes it. Add tag offers the list first, then the design's own. A rename, delete or merge reaches every design as one change each, in the Steward's name; a design that refuses is named. `tag:pci` in Ctrl K also finds devices in every design the person may read. See: `fathom_workspace::tags`, `drive-org-tags.mjs`.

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

**Docs** (ADR-0061 round 7, #109, schema 0.14). A doc has a title, Markdown text and links, and is about a device, port, cable, rack, catalogue model (shows on every unit) or the design.

**"It's down"** (ADR-0061, troubleshooting; schema 0.18, field keys 390-404): right-click a device, or the button on its page, opens a side panel with the device's chain as a checklist (power, neighbours, link, port, address, gateway) answered OK / Not OK / Can't tell, with Why? cards, an optional typed note, where the answers point and Also affected. See: `document/issues.ts`, `drawing/troubleMarks.ts`, `scripts/drive-troubleshoot.mjs`.

**Firmware** (ADR-0045, ADR-0064; schema 0.19, field keys 405-411; migration 0038). Inventory › Firmware lists staged images (version, models, SHA-256, running, behind, plans) with upload; Inventory › Models sets a model's chosen version and holds devices back with a reason. See: `firmware_by_hand.rs`, `version.rs`, `components/firmware/kits.ts`.

**Type it yourself** (sign-off card r30-nocopy; migration 0041, `teaching.rs`, `components/typing/`). A teaching setting per person per organisation. While it is on, commands are shown to be typed: no copy button on them, the text not selectable, each command in labelled parts (command, word, option, path, file, value, link).

**View sharing** (ADR-0061 round 9, #102). A steward's **Share** button in the bar opens a panel with PERSON / CAN rows: **View** (see everything, change nothing) or **Draw**.

**Print pack** (#39, round 10). Print lists pages with counts: This view (also a PNG drawn by the browser from the canvas), Rack elevations, Cable schedule, Port map; "Make PDF" opens the preview and the browser's own Save as PDF.

**Phone field view and labels** (ADR-0075, card r39-phone). Under 760px wide: tabs Scan, Find (Inventory) Canvas (read-only) and Work (ADR-0088 §8), plus Ideas while an AI idea waits; desk chrome folded away; a design opens on Find. See: `scripts/drive-phone.mjs`.

**Cables list** (#54). From the lit Cables lens: groups by VLAN, tag, type or device, a count each; a ticked
VLAN's trunks draw dashed; "Hide this cable" with a "n hidden · show" chip. Each person's own per design,
on the server and sealed (migration 0076, sign-off r114; draft), never in the design; both looks. Quick search also finds cables, VLANs and containers by name or tag.

**Show menu** (#110, #121, #123). Layers on the drawing: Checks (on by default), Addresses, VLANs, Docs,
Maintenance, Tags. Device style for the Diagram look: Boxes or Icons (outline router, switch, firewall,
server, access point). Per browser and design, never saved.

**Maintenance plans** (#98; schema 0.15). A plan is ordered typed steps. Plan (indigo, dashed, What it touches with Why? cards via `OP_PLAN_PREVIEW`), Do (teal checklist, one live step, Done or Went differently), Record (outcome, never edited again). See: `plans/AddStepForm.tsx`, `scripts/drive-backout.mjs`.

**Mesh VPNs** (sign-off r16-overlay; schema 0.26, field keys 479-485). An `OverlayNetwork` (Tailscale, Headscale, NetBird, ZeroTier, WireGuard, Nebula or other) hangs off the root; `OverlayMember` edges to Devices carry each member's VPN address, exit node, and subnet routes. See: `scripts/drive-vpns.mjs`.

**Links lens on the canvas** (sign-off r109, borrowed from homelab-diagram's grammar in Fathom's theme; no schema change). See: `design/tokens.css`, `components/drawing/linksLens.ts`, `scripts/drive-links-lens.mjs`, `document/portSpeed.ts`, ADR-0095, `components/drawing/networkLayout.ts`, `NetworkDrawing.tsx`, `shell/Segmented.tsx`.

**Routing lens on the canvas** (sign-off r101, option A; no schema change). With the Routing lens lit, the Diagram look writes on the same boxes: a device that routes says `ROUTES · n TABLES`, a VLAN gateway says `GW VLAN 11 · 10.10.11.1`, a host names its default gateway or says `NO GATEWAY` in caution, and a switch with VLANs and no address says `SWITCHES ONLY`. See: `components/drawing/routingLens.ts`, `scripts/drive-routing-lens.mjs`, `RoutingTab.tsx`, `document/routes.ts`, `diagramTrace.ts`, `routingLens.ts`.

**Routes by hand** (sign-off r96, round 1; no schema change). Inventory › Networks, under Routes, lists every static route on every device, pasted or typed, and adds one: a device, To (`default` for 0.0.0.0/0, or a prefix) and Via (an IPv4 next hop, or `discard`). See: `document/routes.ts`, `src/engine/routes.trace.test.ts`.

**Live co-editing** (#98, ADR-0063 live). Changes are signed requests the server applies to its own head through the engine, refusing what the engine or the credential check refuses, then numbers, chains, encrypts and streams them to other browsers. See: `liveDoc.ts`, `docs/RUNNING-IT.md`, `access_log.rs`, `docs/SCALE.md`.

**History panel** (#124, #128). The bar's **History** leads with the chain check in words ("Checked: every save is intact", "Broken at save N"), lists saves newest first, shows any save read-only with its changes outlined, and **Restore this version** (Draw) makes a new save. See: `historyDiff.ts`, `shell/CanvasBar.tsx`, `drive-history.mjs`, `history/SaveBanner.tsx`, `DesignPlace.tsx`, `design/undoWords.ts`.

**Round 15 quality of life** (r15-qol; schema 0.21, field key 462). A sketch port's name field takes a pattern (`ge-0/0/{0-23}` is 24 ports, `document/portPattern.ts`). A port has a MAC (`PhysicalPort.mac`), edited on its panel or the Ports table; Find and Ctrl+K answer a MAC, or its start, with the port and where it is plugged. See: `document/rackTidy.ts`.

**Missing links, for cables** (ADR-0068 rounds 26-27; schema 0.24, field key 478 `Cable.needs_finishing`). A cable with only one end connected draws as a column leaving its port (`LooseCableNode.tsx`), in one of two looks. See: `drawing/missingLinks.ts`, `scripts/drive-missing-links.mjs`.

**Cables: styles, runs and ties** (round 15; schema 0.23).
- **Cable style** (`drawing/cableStyle.ts`), picked per person in the Show menu and kept in this browser,
  never in the design: Physics (the default; cables hang and sway), Cable-tied, Right-angle, Faded.
- **Cable runs and ties** (`document/cableRuns.ts`, `drawing/PortalTrayNode.tsx`): a `CableRun` is a tray or
  lacing bar along one side of a rack or wall; a `CableTie` clips onto it and holds the cables it ties.
  Removing a run takes its ties; removing a cable drops it from any tie.
- **Suggestions from a neighbour list:** see "Suggestions from what a switch knows" above.

**Port ties** (`document/portTies.ts`, `components/ties/`). A pasted interface is joined to the drawn port it sits on (`Occupies`). The person makes every tie; Fathom suggests only from a cited naming rule in `corpus/dict/port-names.json`

**Termix** (ADR-0078; `src/termix.rs`, `components/termix/`). With `FATHOM_TERMIX_URL` set, a device's Management fold offers "Open in Termix": the browser finds the Termix host at the management address with the person's own Termix API key (kept in the tab, never sent to Fathom) and opens its terminal in a new tab, or adds the host first with no credentials. See: `scripts/drive-termix.mjs`, ADR-0080.

**Device reading, part one** (ADR-0082 §4.3 and §4.4; migration 0067; `src/device_read.rs`, `src/device_read_admin.rs`, `helpers/reader/`, `components/organisation/DeviceReadingPage.tsx`). See: `scripts/gate-reader.sh`.

**Device reading, the reader's SNMPv3** (ADR-0082 §4.1 and §4.5; `helpers/reader/src/{ber,usm,snmp,purposes,address}.rs`). Fathom's own SNMPv3, able to send only GetRequest, GetNextRequest and GetBulkRequest: authPriv with HMAC-SHA-512, -256 or the older -96 and AES-128, no MD5, DES or Set anywhere.

**Device reading, read on a device** (ADR-0082 §4.2, §4.4; sign-off r100, all A; migration 0073; `src/device_reading.rs`, `src/design_api/device_read_routes.rs`, `components/reading/`). A range's login is withheld where the address is also drawn in a design the reader cannot open (`withhold_range_login`; `estate_addresses`, migrations 0308 and 0309).

**Device reading, a wait after a refused login and SSH key logins** (sign-off r117, findings 10 and 11; migration 0078; draft).

**Found and the monitor's up or down** (sign-off research-discovery-status, Discovery A and Status A; #56, #58; migration 0180; `crates/fathom-http1`, `helpers/reader/src/source.rs`, `src/discovery.rs`, `design_api/discovery_routes.rs`, `components/found/`; draft). See: `tests/design_api.rs`, `tests/teams.rs`.

**Proxmox over its API** (ADR-0103, card d57; schema 0.49, field keys 710-719; migration 0220; draft). A third way to read: a Proxmox VE node's HTTPS API, with an API token kept in the vault as an `api` login ticked read-only. See: `helpers/reader/src/proxmox.rs`, `crates/fathom-http1`, `components/reading/proxmoxReview.ts`, `Proxmox.tsx`, `document/guests.ts`, `components/inside/HypervisorInside.tsx`.

**Termix in the work** (ADR-0080 decisions 2 to 11; schema 0.34, field keys 552-554; migration 0063; `components/termix/`, `components/plans/SeenBox.tsx`, `components/plans/checkSeen.ts`). See: `termix/readOnly.ts`.

**AI access** (ADR-0072; migration 0046; `src/ai.rs`, `src/oauth.rs`, `src/mcp.rs`, `components/ai/`). See: ADR-0076, ADR-0074, `client/public/fathom-ai.mjs`, `scripts/drive-ai-helper.mjs`, ADR-0077, `client/src/components/ai/Access.tsx`.

**Device panel** (r14 A1, A2): Details, Ports and Notes tabs, actions at the foot (Duplicate the main one,
Remove device in red). Inventory's toolbar has a role filter, written into the filter line as `role:...`.

**Backups** (ADR-0070). Two files: a data file (the `pg_dump -Fc` archive and staged firmware, sealed under `backup.key` in 1 MiB ChaCha20-Poly1305 chunks) and a keys file (the key volume, sealed under a 26-character recovery phrase through Argon2id).

**Carried**
- The dependency-vulnerability gate needs egress to the advisory database (`scripts/osv-gate.sh`); the
  v0.1 tag waits on that run.
- The server's credential check is the detector only. Since 2026-12-12 it reads SNMPv3 `auth`/`priv` values (W7), first-hop text keys, typed `pw`/`pass:` notes, user/password pairs, a few tools' password flags, and text through hidden and fullwidth characters (`redact.rs`, `looks_like_credential_bare`).
- How EdgeOS quotes a value holding a space or `'` is still not shown by an EdgeOS source: the Vyatta lineage (`danos/vyatta-cfg` `ConfigLoad.pm`, read 2026-12-18) single-quotes every component and writes `'` as `'\''`; `quote_wraps.rs` proves the gate destroys such a secret either way (#179). PDF text check: reviewed, not built (`docs/surveys/pdf-text-check-2026-12-18.md`).
- People and access, residuals named: (1) an operator-issued token for an account can still be redeemed after a steward confirms that account (design section 4.4), so a second key could appear after confirm; (2) confirm checks that the account has exactly one live key, and nothing about a password or app code, which only the joiner can set today (revisit once a mail path exists) …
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
