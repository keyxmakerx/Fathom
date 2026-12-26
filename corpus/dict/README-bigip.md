# F5 BIG-IP — what the paste reader reads, and what it rests on

Platform `bigip` (`schema/platforms.yaml`), engine `f5` (`corpus/engines/f5/engine.yaml`), reader
`crates/fathom-ingest/src/bigip.rs`, dictionary `corpus/dict/bigip/`. Built for F5-4 (#391,
`docs/plans/F5-BIGIP.md`) on 2026-12-19.

## Read this first: no real config was read

The owner's BIG-IPs are production enterprise systems and their config cannot be shared. So every
path in `corpus/dict/bigip/` and the sample at `crates/fathom-ingest/tests/fixtures/bigip-synthetic.conf`
is written from **F5's tmsh reference**, whose pages give each property's syntax and print no `list`
output. Everything below marked *unreviewed* is a reading of that syntax, not of a config off a box.
The owner tests it on a work laptop against a local Fathom (below); what that test finds is what
moves a claim from unreviewed to seen.

## How to capture it

In tmsh, `list` prints objects in the nested-brace form this reader takes, one module and type at a
time (`list ltm virtual`, `list ltm pool`, `list net self`, `list net vlan`, `list net route`,
`list net interface`, `list sys global-settings`); `show running-config` prints the running config
in the same form (named on the `auth user` page's syntax, `show running-config user`). Paste the
output as it is, prompt lines and all: a prompt line is never read as config, and a command typed at
it (`modify auth user NAME password …`) has its credential destroyed.

What is **not established** (2026-12-19): the exact `list` output of any version (indentation,
property order, which defaults print); whether `list` inside `/Common` leaves the partition off
names (the reader takes both); the path and first line of `bigip.conf` (the sniff also takes a paste
starting `#TMSH-VERSION:`, a form not read on an F5 page); tmsh's `one-line` output, which this
reader does not take.

## Sources (all read 2026-12-19)

| What | Where |
|---|---|
| `ltm virtual`: `destination [ipv4:port \| ipv6.port]`, default `any:any`; `ip-protocol`, default `any`; `pool`; `source-address-translation { type [automap \| lsn \| snat \| none] pool NAME }`; `disabled \| enabled`; `vlans`, `profiles` | docs.f5.com/cli/tmsh-reference/17.0.0/modules/ltm/ltm_virtual/ |
| `ltm pool`: `members { node_name:port … }`, a member's `address`, `state`, `session`, `monitor`; the example `10.2.3.11:http` (a service name as the port) | …/modules/ltm/ltm_pool/ |
| `net self`: `address ip/netmask`, `vlan NAME` (required), `traffic-group`, `allow-service` | …/modules/net/net_self/ |
| `cm device-group`: `type [ sync-only \| sync-failover ]`; `cm traffic-group`: `unit-id` ("between 1 and 15"), `ha-order`, `auto-failback-enabled`; a floating self IP is "shared by all devices in a BIG-IP traffic group" (read 2026-12-21) | …/modules/cm/cm_device-group/, …/modules/cm/cm_traffic-group/, …/modules/net/net_self/; F5, BIG-IP Device Service Clustering: Administration 14.0, "Managing Failover" |
| `net vlan`: `interfaces { NAME { tagged \| untagged } }`, `tag`; "a list of tagged or untagged interfaces and trunks" | …/modules/net/net_vlan/ |
| `net route`: `gw`, `network ip/netmask \| default \| default-inet6`, `interface`, `pool`, `blackhole` | …/modules/net/net_route/ |
| `net route-domain`: "Using route domains, you can assign the same IP address to more than one device on a network"; `id` "required during creation", `parent`, `strict`, `vlans` (read 2026-12-21) | …/modules/net/net_route-domain/ |
| An address names its route domain as `A.B.C.D%ID` (`10.10.10.30%2`, `10.10.10.30%2:80`); "The BIG-IP system includes a default route domain with an ID of 0" (read 2026-12-21) | F5 techdocs, BIG-IP TMOS: Routing Administration 14.1.0, "About route domain IDs", techdocs.f5.com/en-us/bigip-14-1-0/big-ip-tmos-routing-administration-14-1-0/route-domains/about-route-domain-ids.html |
| Route domain 0 is partition Common's default; an address with no `%ID` takes its partition's default route domain (read 2026-12-21, from the fetcher's stored copy of 2026-10-09) | F5 techdocs, BIG-IP TMOS: Routing Administration 14.0.0, "Route Domains", techdocs.f5.com/kb/en-us/products/big-ip_ltm/manuals/product/big-ip-tmos-routing-administration-14-0-0/09.html |
| Secrets: `auth user` (`encrypted-password`, `password`), `auth radius-server` and `auth tacacs` (`secret`), `auth ldap` (`bind-pw`), `sys snmp` (`community-name`, `auth-password`, `privacy-password`, trap `community`, `trap-community`), `sys smtp-server` (`password`), `sys file ssl-key` (`passphrase`, and a `source-path` URL that can hold a user and password), `ltm profile client-ssl` (`cert-key-chain … passphrase`, `passphrase`, `proxy-ca-passphrase`), `ltm profile server-ssl` (`passphrase`, `c3d-ca-passphrase`), `ltm monitor http` and `radius` (`password`, `secret`), `net ipsec ike-peer` (`preshared-key`, `preshared-key-encrypted`, `my-cert-key-passphrase`), `net routing bgp` (neighbor `password`: no entry, because where it nests is not established; the keyword rule destroys it under `unknown`) | the module pages under docs.f5.com/cli/tmsh-reference/17.0.0/modules/ |
| SNMP `auth-password-encrypted` and `privacy-password-encrypted`, displayed beside the plain forms, deprecated since 14.1.0 | F5 bug 532181, cdn.f5.com/product/bugtracker/ID532181.html |
| tmsh shows a master-key-encrypted value as `$M$…` (`secret $M$Ti$Jh/EsK9GLFOp02s5m8kgjg==`) | F5 community thread "Hashing passwords/passphrases", community.f5.com/discussions/technicalforum/hashing-passwordspassphrases/208456 (a forum, not F5's documentation) |
| `$M$` is the BIG-IP prefix of a Secure Vault encrypted object string | F5 techdocs, BIG-IP 13.1.0 Secure Vault Administration, "Format of encrypted object strings", techdocs.f5.com/en-us/bigip-13-1-0/big-ip-secure-vault-administration/bigiq-considerations-secure-vault/about-secure-vault-bigiq.html |
| Containers whose values are free text: `sys application service` `variables` (with `encrypted yes`), `tables` (with `encrypted-columns`) and `lists`; `ltm data-group` `records … data`; `ltm monitor external` `user-defined [name] [value]` and `args`; APM free text (`variable-assign` expressions, form-based SSO `form-field`, AAA HTTP `headers { [name] { hname … hvalue … } }`); `sys application apl-script` | docs.f5.com/cli/tmsh-reference/17.0.0/modules/sys/sys_application_service/, …/ltm/ltm_data-group_internal/ and …/ltm/ltm_monitor_external/; docs.f5.com/cli/tmsh-reference/16.0.0/modules/apm/apm_aaa_http/; the other APM and apl-script names as the 2026-12-19 security review read them |

`docs.f5.com` is where `clouddocs.f5.com/cli/tmsh-reference/latest/` redirects (302, 2026-12-19).

## What is read

| tmsh | Fathom |
|---|---|
| `sys global-settings { hostname H }` | the device's hostname |
| `net interface 1.1 { disabled }` | an interface and its admin state |
| `net vlan V { tag T interfaces { 1.2 { tagged } } }` | a VLAN named V with id T; each listed interface's unit is a member |
| `net self S { address A/N vlan V }` | an interface named S whose unit holds address A (inet or inet6 by the address) and routes VLAN V (`L3Interface`, as an Arista SVI) |
| `net route R { gw G network N }` | a static route in the default table; `network default` is 0.0.0.0/0, `default-inet6` ::/0 |
| `ltm pool P { members { NAME:PORT { address A } } }` | a pool, and a member at A and PORT (a service name read by the dictionary's port map; `:any` is no port) |
| `ltm virtual V { destination A:PORT ip-protocol tcp pool P source-address-translation { type automap } }` | a virtual server: address, port, protocol, enabled, source translation, its pool (`UsesPool`) |
| `source-address-translation { type snat pool S }`, `ltm snatpool S` | source translation `snat_pool` and `SnatFrom` to a NAT pool named S |
| `net route-domain R { id 2 }` (#445) | a routing instance named R, as an EOS VRF; route domain 0 is the default table |
| `net self S { address 10.1.20.2%2/24 }`, `net route T { gw 10.1.20.1%2 network 0.0.0.0%2/0 }` | the self IP's unit, and the route, in route domain 2's table, named by its block; `%0` is the default table |
| `cm device-group G { type sync-failover }` (#444) | the device's HA group G: the pair is one device, whose units each paste their own config (a second unit's paste joins the first's device, #444 P2) |
| `cm traffic-group T { unit-id U auto-failback-enabled enabled }` (#444) | a redundancy group named T, numbered U, preempting when auto-failback is enabled; `traffic-group-local-only` is no group (it never fails over) |
| `net self S { traffic-group T }` (#444) | the self IP's unit floats in T (`FloatsIn`): its address is the pair's, never one unit's. `traffic-group-local-only` floats in nothing |

The F5-3 trace runs on what this reads: a trace to a pasted virtual address lists each member of its
pool and walks to it out of the self IP on the member's subnet, stopping where the paste stops
(no port is tied to hardware). `crates/fathom-wasm/tests/trace.rs` holds it.

## Only what is read is kept (#524, eighth round, 2026-12-22)

The gate is an allowlist (the director's call after eight rounds of finding secrets). A statement is
kept only when a dictionary entry that names no secret reads it, it binds with every value read as
its type (an address, a name, a number, an enum), and neither generic credential check fires on its
words. Since #540's final check (2026-12-22) the rule is also the other way round: a statement is
kept only when the binder used it, bound with every statement an entry reads, kept or not. It must
have made a node, given its node a field it did not have, or made an edge (written, kept pending,
or past a bound between nodes the paste makes). A line that repeats or contradicts an earlier one,
asks for an edge to a name past a bound, or reads a key that binds nothing
(`traffic-group traffic-group-local-only`, a virtual's `mask`) is destroyed whole. The words it was read from stay, with the spaces, braces and quotes around them, the
`/Common/` before a name and the `:` between an address and its port. Every other byte is destroyed,
and a line with nothing kept is not given the sweep's shape sketch, which keeps two words. `tests/bigip_generated.rs` checks that every word left
after the gate came from a kept statement, and `RESIDUAL` in `tests/bigip.rs` is 0.

What the reader loses by this, against the seventh round:

- **Unread objects whole**, names included: monitors, profiles, policies, iRules, data-groups, iApps,
  `ltm node`, `ltm virtual-address`, traffic groups, device groups, `sys` and `auth`
  settings other than the hostname, GTM, APM, ASM, AFM. Before, their lines were stored with the
  values destroyed and the names kept; now nothing of them is stored but the markers.
- **Unread keys inside read objects** (a virtual's `profiles`, `rules`, `persist`, `vlans`; a pool's
  `monitor` and `load-balancing-mode`; a member's `session` and `state`), and the tail of a statement
  that says more than its entry reads.
- **Every `description`** (the ninth round: no check can tell a note from a password written in
  one), and any other free-text field a dictionary entry might add (`untyped_captures`). A
  capture no field types (a route's or a pool member's name, which the schema keeps only as a
  key) is kept only if it reads as a name.
- **A VLAN member that is not an interface in its real shape** (`1.1`, `mgmt`) or a trunk the
  same paste defines (the tenth round: a hand-made `interfaces {` holding a secret). A name with
  a slot in front (`1/1.1`, as a chassis might print one) is not read: no F5 page was found that
  shows that shape, so it fails closed until one is cited.
- **A quoted word, or one that runs over a line break**, anywhere. An object whose name is
  quoted is lost whole. (Whether tmsh ever quotes a name the reader reads was not established:
  the synthetic sample quotes none.)
- **A key that takes one value, said again for the same object** (a second `hostname`, `tag`,
  `traffic-group`, `vlan`, `gw` or SNAT `pool`: `bigip::one_value_paths` lists them). The rule:
  once the reader has read a statement giving the key, every later one is destroyed, on a later
  line or the same one, in the same block or the block again, with the object's name quoted or
  not (`"/Common/f"` and `/Common/f` are one name). The first counts whatever it gave (nothing,
  `""`, a quoted or non-ASCII name, `{ }` when the key starts its statement, the device's own
  `traffic-group-local-only`). Past the rule, and failing closed, the reader also counts some
  firsts it did not read, such as a line destroyed as a long line's wrapped rest (#540's final
  check, #560, #566); the rule does not depend on them. tmsh prints each such key once per
  object.

  **What the rule leaves:** where no earlier statement giving the key was counted, the later
  value is the only one counted. That happens when whatever said the key was destroyed unread
  (typed at a prompt, in a credential's tail, in a block read whole, and the like), and when the
  key came after other words and opened a block (`address 10.0.0.2/24 traffic-group { }`), a
  line that is read but whose key is not counted. The later value is bound as the field and
  kept, as a paste holding that one line would be, and no more.
- **Everything after an object that opens while a block is still open** (`ltm profile http p {`
  then `net vlan v {`, or `sys global-settings {`: a module word and one more before the `{`):
  the paste was cut, or the object is inside the other; either way nothing more is read.
- **Comments and prompt lines**, always.
- **Everything after a state the scan cannot be certain of**, to the end of the paste (before: to
  the end of the object). A quote that never closes loses the rest of the paste.
- **A block whose path is too long to keep** (#540's check, 2026-12-22): a word over 255 bytes in
  its path, or more than 2 KB of names, and the block is read whole and destroyed, since nothing
  under it could be kept. Every line under a block is read with the block's whole path, so a
  100,000-character name over 150 KB of lines had cost 165 s.
- **Everything past a million words or 250,000 statements** (#540's check): the line cap does not
  bound a list on one line (`x { a a a … }`), which gives a statement per word. Words are counted
  wherever the tokenizer splits them: any whitespace, NBSP and vertical tab included, and any
  control character (`a\x01a\x01…` is as many words as `a a …`). The first line that reaches
  either cap, and every line after it to the end of the paste, is destroyed unread: the cap
  latches, because a skipped line's quotes and braces are not tracked. tmsh's multi-line form gives
  about one statement a line, so only a paste near the 250,000-line cap that is full of one-line
  lists reaches it. What the caps still allow is slow (measured in the security round on #540,
  release builds, 2026-12-22): a pool member list of 249,000 words just under the statement cap
  takes about 18 s, and the same list nested in further blocks about 79 s and 679 MB, against
  about 6 s for a real-shaped paste of 240,000 lines. That cost predates #540; #551 tracks it.
  One self IP of 240,000 `traffic-group` lines, each naming a group the paste never defines, took
  435 s in #540's final check, because each line was compared with every earlier one; it is
  compared with the same group alone now, and takes 11 to 23 s in release builds (11 s in this
  repository's container, 23 s on the director's, 2026-12-22).

The gate change shared by every platform: overlapping edits now fold into one, where before the
second was dropped and the bytes past the first one's end stayed in clear. A folded edit still
marks its own node, joins its detectors to the marker's, and quarantines its line when it reaches
past the edit it is folded into (one wholly inside a secret already destroyed leaves nothing on the
line to judge).

## What is not read (each line is destroyed)

- **In a route domain** (#445): a virtual server's destination or a pool member's address with a
  non-zero `%ID` (neither kind can say which table it is in yet, and its address alone could meet
  another table's); a route domain's `parent`, `strict`, `vlans` and `routing-protocol` (the trace
  never falls back to a parent's table); an IPv6 address with `%` (F5's pages give `A.B.C.D%ID`
  only, and an IPv6 `%` is also a zone); a partition's default route domain other than 0 (only
  `/Common` is read, and its default is 0). Since #539's check (2026-12-22): an address whose
  `%ID` no kept `net route-domain` block defines, a `%` standing apart from its address
  (`10.1.20.2/24 % 2`), and an `id` or `%ID` that is not a number are destroyed; a route
  domain's instance is keyed by its id and named only by its block.
- **HA** (#444): which unit is active (it is state, not config: a `cm device` block's
  `failover-state` and a traffic group's status are never read, and nothing claims a unit is
  active); a traffic group's `ha-order`, `ha-group` and `ha-load-factor`; `sync-only` device groups;
  config sync itself; `cm device` and `cm trust-domain` blocks.
- **Trunks** (`net trunk`): a VLAN's member that is a trunk is read as an interface of the trunk's
  name, not as an aggregate of its links.
- Health monitors, persistence, load-balancing method, profiles, policies, iRules (an iRule's body,
  and any `sys icall script`, `cli script`, `sys application template` or `sys application
  apl-script`, is **destroyed whole** wherever it opens: it is a script and can hold anything),
  certificates and keys (a `sys file ssl-key` block is destroyed
  whole), `ltm node` and `ltm virtual-address` objects, a virtual server's `vlans` list, SNAT pool
  members (a NAT pool holds one address), routes by `interface`, `pool` or `blackhole`, the
  management address (`sys management-ip`), partitions other than `/Common` (their names keep their
  path), GTM, APM, ASM, AFM, BIG-IP Next.

## Secrets

The reader destroys, whatever any detector says, the rest of any run of words after a credential
keyword: the block readers' own rule (`blockcfg::secret_from`) and every word the gate's list names
(`redact::names_a_secret`), so no BIG-IP-only list exists to drift. `bind-pw` was added to that shared
list (`redact.rs`, `SECRET_WORD_LIST`) when a BIG-IP config in a note kept it. A block whose opening
line holds one is destroyed whole, and so is the next line after a credential line long enough that a
terminal may have wrapped it (as `blockcfg.rs`), with its braces still counted so the blocks after it
read. `corpus/dict/bigip/secrets.yaml` names each form under its label. Every line also goes to the
gate's sweep.

Some values are destroyed by where they stand, because no keyword names them (the 2026-12-19
security review; the director's call, which Key Maker can override): every property's value under
an iApp's `variables`, `tables` and `lists`, a data-group's `records`, and APM; any `value`; an
external monitor's `user-defined` value. Their names were kept until the eighth round; now
nothing of these objects is. An `Authorization` header, or a
`Basic` or `Bearer` credential, inside a quoted string (an HTTP monitor's `send`) is destroyed from
there to the end of the string. Braces inside quotes do not count in a key block read whole, so
`passphrase "Ab}12"` cannot end it early. An unindented object line (`ltm rule … {`) ended whatever
block or quote an earlier line left open; since the ninth round it ends the reading instead. A
Secure Vault cryptogram (`$M$…`) is caught by the shared detector (`redact.rs`, `crypt_prefix`),
so the browser's gate and the server's refusal both catch it under any keyword. A BIG-IP config
pasted into a note goes through this reader first, then the set-form gates; a note is taken as
one if any line, indented or behind a list marker (`- `, `* `, `1. `), names a tmsh object and opens
its block.

The re-check at f4dd490 added: a monitor's `send`, `recv` and `recv-disable` strings and an HTTP
profile's `header-insert` are destroyed (a request body can carry a JSON or form password, an API
key, a client secret or a cookie); `value`, `user-defined` and `args` are found anywhere in a
flattened run; a word alone in a container is a value; a script is destroyed whole however its
opening line is written, its body on one line included (tmsh's `one-line` output); an object line
inside a credential's multi-line quote stays part of the credential; only a line of three words or
more before its `{` ends an earlier block; and `Basic`/`Bearer` count only when followed by a
credential-shaped word, so `description "Basic connectivity"` was kept (until the ninth round, which keeps no description). The fifth round (2026-12-21) added: `include` is destroyed wherever it stands (under `sys snmp`
and `sys syslog` it is net-snmp's and syslog-ng's own config, "not validate[d]" by the system,
tmsh reference 17.0.0, read from the fetcher's stored copies of 2026-12-18 and 2026-12-19); a quote
a long credential line's possible continuation leaves open is read as a credential's; a `(tmos)#`
inside a quote, or on a line begun inside one, is not a prompt; and the line a credential's
multi-line value closes on is destroyed whole, its braces still counted. The sixth round (2026-12-22) changed the structure rather than one more branch: one scan reads
every line's quotes and braces from the state the line before left, on every path (a wrapped rest,
a block read whole, a value over lines, an ordinary line), so a quote a line closes is closed and a
`}` inside a quote never counts; a wrapped rest is looked for only outside a quote; a prompt is
only `user@` and `(…)` groups before `(tmos)#`. Where the state is not certain, everything is held
to the end of the object. `tests/bigip_generated.rs` plants a secret under every credential key in
10,000 generated pastes (nested quotes, braces, long lines, prompts, prose) and none may survive.
The seventh round (2026-12-22) took out the tokenizer's own quote tracking: a line begun inside a
quote is that quote's to the close the scan finds, and only what follows is read as words (`" recv
S`, `" records {`). A `#` line inside a block is destroyed, and one holding a brace or a quote, or
long enough to have been wrapped, holds the rest of the object. A line typed at a prompt is
destroyed, and an object it opens (`create ltm monitor http m {`) is read whole. After a line long
enough to have been wrapped, a line at the margin inside a block is its rest and is destroyed, and a
credential's word split across the break (`proxy-ca-p` then `assphrase`) or ending the line marks the
next as its value. The generator added one-line objects whose quotes run over lines, terminal wraps
at 80, 100 and 132 columns, CRLF, tabs, `\"`, comments, typed `create` and `modify`, deeper nesting
and eleven more keys, and runs 10,000 cases from a seed drawn per run as well as the fixed 10,000.
Data-group record names were
kept until the eighth round; now the whole data-group is destroyed. The server's own check (`redact.rs`,
`keyed_credential`, shared by every platform) also refuses a JSON or form credential that reaches
it inside a quoted string: `"password":"…"`, `password=…&`, `client_secret`, `apikey=`, escaped
quotes included; the prose check (notes, plans, issues) refuses them too, so a typed
`password=changeme` in a note is refused. A bare `pass` key is not one (`pass=0 fail=0`). The
items left after the final re-check are issue #519.

Tested in `crates/fathom-ingest/tests/bigip.rs` both as tmsh prints them (`$M$…`, `$6$…`) and as
short clear values a person types or a device takes (CLAUDE.md rule 2: SNMP's passwords are "at least
eight characters", per `sys snmp`; the rest have no stated minimum, so two to four characters);
`bigip.rs`'s own unit test drives every `secrets.yaml` entry with the sweep left out and checks
it is destroyed under its own label, against a list written out in the test, so a missing or
mislabelled entry fails. `after_gate.rs` proves the server's own check refuses each un-gated line, and `fathom-wasm`'s
`platforms.rs` the paste door and the note door.

## Testing it on your own laptop, with nothing leaving it

The gate is Rust compiled to WebAssembly and runs in the page, so a paste is redacted before the
browser sends anything; the page's Content-Security-Policy (`crates/fathom-server/src/client.rs`)
lets it talk only to its own server (`connect-src 'self'`, plus the password breach check the vault
asks, which no paste uses). Run Fathom on the laptop itself and "its own server" is `localhost`:

1. While online, once: `git clone` the repository, `cp .env.example .env`, set the two variables
   `docs/RUNNING-IT.md` names, `docker compose pull`.
2. Then with the network off if you like: `docker compose up -d`, and open `http://localhost:8080`
   (a browser allows the sign-in key on `localhost` over plain HTTP; `docs/RUNNING-IT.md`).
3. New design, paste the `tmsh list` output on the canvas, check the card's "removed" line, Add.

`scripts/drive-bigip-paste.mjs` does this against a real local server with every request to any
other host blocked and recorded, and checks that none was made and that no credential is in any
request the page sent.
