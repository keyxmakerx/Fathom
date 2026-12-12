# `config.xml` — what it carries, what would bind it, and what the core needs to read it

> **Status, 2026-10-25:** the reader exists. `crates/fathom-ingest/src/xml.rs` (built for pfSense)
> reads a `config.xml` whose root is `<opnsense>` with `config-xml.yaml` and `secrets-xml.yaml`
> beside this file; the wasm shell picks it by the root element, even when the device already
> names `opnsense`. As for pfSense, the dictionary is an allowlist: every value no entry describes
> is destroyed, so §3's list only names what was destroyed. Bound: the hostname, interface
> assignments (port, description, `enable`), VLANs. Sources for that build are §5.
>
> **2026-12-12, MOD-9 (#413):** the reader now also binds interface addresses (v4 and v6), static
> routes with the gateway they go through, port forwards, outbound NAT, and filter rules (the
> legacy `<filter>` and the MVC `//OPNsense/Firewall/Filter`), and destroys with a label the
> credentials listed in `secrets-xml.yaml`. What it reads, from what, and what it does not read
> are in section 8.
>
> **Written 2026-09-19, data not code (ADR-0044 §2 rule 1).** This file exists so the
> next session can build an XML framer without repeating this survey. Nothing here is a
> dictionary entry — there is no XML reader yet (§4), so nothing here can be tested against a
> real capture, and every field-to-kind mapping below is a **proposal**, marked as such.

## 0. What this is, restated from `README.md` §6

OPNsense's full configuration is one plain-text XML file, `/conf/config.xml` on the box,
retrievable whole through System → Configuration → Backups (`raw.githubusercontent.com/
opnsense/docs/master/source/manual/backups.rst`, read 2026-09-19: a download button, an
optional password, optional RRD statistics folded into the same file). `schema/platforms.yaml`
already declares the OPNsense platform on exactly this basis — *"whole config is one plain XML
file, /conf/config.xml … Read at opnsense/core commit ae0088be, 2026-08-09"* — so this is not a
new finding; it is the first time anyone has gone through the file section by section.

**`crates/fathom-ingest` cannot read it today.** `frame.rs` and `csv.rs`, read this session:
the pipeline reads line-shaped `set`-form text and delimiter-separated tables. There is no XML
front end. §4 states what one would need.

## 1. Confirmed sections, read directly this session

`raw.githubusercontent.com/opnsense/core/master/src/etc/config.xml.sample` (2026-09-19) is the
shipped **default-install** template — an unconfigured box, so it does not exercise every
plugin-carried section, but it fixes the base ones beyond doubt:

```
<opnsense>
  <system>          -- hostname, domain, timezone, webgui, <group>, <user>, ssh, ...
  <interfaces>       -- physical/vlan/etc interface assignments
  <dnsmasq> / <unbound>
  <nat>
  <filter>           -- the same rule data the CSV export flattens (README.md §5)
  <rrd>
  <ntpd>
  <OPNsense>          -- namespace root for plugin-carried model data, e.g. netsnmp (below)
```

`<system><user>` carries `name`, `descr`, `scope`, `groupname`, `password`, `uid` — `password`
holds a **hash**, not plaintext (`config.xml.sample`, same read; a second source, a GitHub
issue thread on password import behaviour, corroborates the field name `password` rather than
pfSense's `bcrypt-hash`, read via search synthesis 2026-09-19 — noted as synthesis because the
issue thread itself was not fetched directly, only summarised by search).

**Sections named in the work order but not present in an unconfigured install's template — real,
but not directly observed this session, and said as such rather than guessed:** `vlans`,
`gateways`, `staticroutes`, `dhcpd`, `openvpn`, `ipsec`. OPNsense is pfSense-lineage software
(both descend from m0n0wall's config format) and every community migration guide describes
these as real top-level `config.xml` sections that appear once the corresponding feature is
configured — but no guide fetched this session is a primary vendor source for the tag names, so
they are **could not establish directly**, carried here only as the names the work order itself
used, pending a real capture.

**Plugin-carried sections, confirmed by reading the plugin's own model, not the base file** —
this is the mechanism, not a guess about naming:

| Section (proposed root path) | Confirmed by | Read |
|---|---|---|
| `ipsec` — pre-shared keys, key pairs | `raw.githubusercontent.com/opnsense/core/master/src/opnsense/mvc/app/models/OPNsense/IPsec/IPsec.xml` — fields `Key` (a `PreSharedKey`'s secret), `keyType`, `ident`, `remote_ident`, `privateKey` (a `KeyPair`'s private key material) | 2026-09-19 |
| `openvpn` — TLS/static keys | `raw.githubusercontent.com/opnsense/core/master/src/opnsense/mvc/app/models/OPNsense/OpenVPN/OpenVPN.xml` — `tls_key` (relation to a `StaticKeys` list), `StaticKey.key` (the key material itself, `TextField`), `mode` (auth/crypt), `auth-gen-token-secret` | 2026-09-19 |
| `OPNsense.netsnmp.general.community` — the SNMP community string (**not** a base `snmpd` section; the work order's guess at the tag name was corrected by reading the real one**) | `raw.githubusercontent.com/opnsense/plugins/master/net-mgmt/net-snmp/src/opnsense/service/templates/OPNsense/Netsnmp/snmpd.conf` (`rocommunity {{ OPNsense.netsnmp.general.community }}`) and `.../models/OPNsense/Netsnmp/General.xml` (`<community type="StrictTextField"/>`, no length constraint declared) | 2026-09-19 |

**WireGuard — could not establish the exact field name this session.** The model file the
naming convention above predicts (`.../models/OPNsense/Wireguard/General/General.xml`, note
the vendor's own lower-case `Wireguard`, confirmed from a real 404 against the upper-case guess
and a second search hit naming a sibling `Wireguard/Menu/Menu.xml`) returned 404 through the
proxy. Every setup guide corroborates that a private key field exists per server and per peer
and is either operator-entered or auto-generated — at least three independent guides agree on
this, none a primary vendor source for the raw tag — so **a WireGuard private key field is
real; its exact XML tag is not established here** and needs one more direct read.

## 2. Which kinds each proposed section would bind — a proposal, not an entry

None of this is buildable without §4's framer, so nothing below is a dictionary path; it is
the mapping the next session would write once one exists, following `README.md` §4's own
finding that `AddressValue`, `L4Spec`, `PolicyScope`, `NatScope` and `NatAction` are still
empty structs — so `interfaces`, `filter`/NAT matches, and IPsec/OpenVPN *tunnel* topology
hit the same wall the rules CSV already hit, for the same reason, and would land on the
residue list the same way.

| Section | Proposed kind | Blocked by |
|---|---|---|
| `system.hostname`/`domain` | `Device.name` / a DNS suffix fact | nothing — buildable now |
| `interfaces.<if>` (name, IP, subnet) | `Interface` fields | the address types, same as the CSV path |
| `filter` (the same rules the CSV export flattens) | `SecurityPolicy` | README.md §4's empty-struct finding, identically |
| `ipsec` | `SecurityAssociation`/tunnel kinds, if the schema has one — **not checked this session** | needs a schema read the work order did not ask for |
| `openvpn` | a VPN-server/client kind — **not checked this session** | same |
| `OPNsense.netsnmp.general` | an SNMP-config fact on `Device`, if one exists — **not checked** | same |

## 3. Credential fields to destroy — the redaction gate's table for this platform, stated once

Every field below must never reach a stored fact, a log, or a reply, the moment an XML framer
exists. This is the list the dictionary's `secret:`/`secret_pos` machinery
(`crates/fathom-ingest/src/dict.rs`, read this session for the CSV entries) would need per path:

| Field (proposed XML path) | What it is | Source, read |
|---|---|---|
| `system.user.password` | a **hash** of the local admin/user password, not plaintext, but a hash is still a credential the gate must destroy — cracking is an offline attack against exactly this string | `config.xml.sample` |
| `OPNsense.IPsec.preSharedKeys.*.Key` | an IPsec pre-shared key, plaintext | `IPsec.xml` model |
| `OPNsense.IPsec.keyPairs.*.privateKey` | an X.509 private key, plaintext | `IPsec.xml` model |
| `OPNsense.OpenVPN.StaticKeys.*.key` | an OpenVPN TLS static/auth key, plaintext | `OpenVPN.xml` model |
| `OPNsense.OpenVPN.Instances.*.auth-gen-token-secret` | a generated-token signing secret | `OpenVPN.xml` model |
| `OPNsense.netsnmp.general.community` | the SNMP community string — read access to every OID on the box | `snmpd.conf` template + `General.xml` model |
| WireGuard private key (exact path **could not establish**, §1) | a WireGuard interface's private key, plaintext | corroborated, not confirmed |

**Two the work order named that this session did not confirm a field for:** `system.user`
carries no separate "password hashes, plural" list beyond the one `password` field per user —
restated correctly above rather than left as the work order's looser phrasing. `snmpd` as a
section name is **wrong**; corrected to `OPNsense.netsnmp.general` above, with the citation
that corrects it.

## 4. What the core needs to read XML — argued through the gate, ADR-0044 §2 rule 1

An XML framer is new code in `fathom-ingest`, not new data, so it is not something this dict
builder's session may add — it is a contribution to the core, same standing as `csv.rs` itself,
and ADR-0044 §2 rule 1 is explicit that an engine (this pack) may declare no code. This section
is the argument the next session that *does* own `fathom-ingest` core would need to make, so
that it does not have to re-derive it:

1. **A fourth front end beside `set`-line and CSV, same shape as `csv.rs`'s own argument
   (README.md §2, restated here):** a cell's meaning there was `(row identity, column name,
   value)`, all three real bytes of the file. An XML element's meaning is analogous —
   `(element path from the document root, the element or attribute name, the text or attribute
   value)` — and the same three things are real bytes of the operator's file. One statement
   synthesised per leaf value, exactly as `csv.rs` synthesises one per cell, keeps every
   downstream stage — dictionary trie, redaction gate, binder, deferred-edge resolver, ledger,
   residue list — unmodified, which is the whole reason the CSV front end could be a front end
   rather than a second parser, and the same reasoning applies unchanged.
2. **What existing `ByteSpan`/ledger machinery this reuses, and what is new:** reuse — the
   `LineLedger`/`LedgerEntry`/`ResidueEntry` types and the redaction `Edit`/gate pass, all of
   which operate on byte spans into the capture and know nothing about CSV or Junos syntax
   specifically. New — an XML tokeniser/path-walker to replace `frame.rs`'s physical-line
   splitter and `csv.rs`'s cell splitter, and a decision about what "one logical line" means
   for XML (candidate: one per leaf element/attribute, mirroring the CSV cell choice) so that
   `LineOrdinal` and the ledger's one-entry-per-line contract keep meaning what they mean.
   `14`'s six stages are frame → lex → shape → redact → bind → resolve; an XML framer would
   need its own frame+lex+shape (structurally different from both existing front ends, since
   XML nests arbitrarily where CSV does not) but could hand off to the *same* redact/bind/
   resolve stages `csv.rs` already hands off to, which is most of the pipeline.
3. **No new crate.** `14`'s dependency ceiling (ADR-0044 §2 rule 1, "the dependency ceiling is
   therefore untouched by any number of engines") means this needs a hand-rolled XML tokeniser
   at the same trust level as the hand-rolled `lex.rs`/`csv.rs` already in the crate, not a
   third-party XML library — the same posture that kept `csv.rs` dependency-free.
4. **The password-hash question needs an owner decision before it needs code.** `system.user.
   password` is a hash, not the plaintext a person typed. Whether the gate destroys a hash the
   same as a plaintext secret (this session's view: yes — a hash is still crackable and the
   product's stated posture is "credentials never arrive," not "credentials arrive hashed") is
   worth one explicit ADR line rather than an implementer's silent choice, because it is the
   first credential-shaped value this project would read that is not, itself, the live secret.

## 5. Sources for the 2026-10-25 build, read that day

- `raw.githubusercontent.com/opnsense/core/master/src/etc/config.xml.sample`: root `<opnsense>`,
  `system/hostname`, `system/user` with `name` and a `$2y$10$` `password`, `interfaces/<role>`
  with `if`, `descr`, `ipaddr`, `subnet`, and the flag written `<enable>1</enable>`.
- `.../core/master/src/opnsense/mvc/app/models/OPNsense/Interfaces/Vlan.xml`: mount `/vlans`,
  `vlan` an ArrayField (so each record carries a `uuid` attribute) with `if`, `tag`, `pcp`,
  `proto`, `descr`, `vlanif`.
- `.../core/master/src/opnsense/mvc/app/models/OPNsense/IPsec/IPsec.xml`: mount `//OPNsense/IPsec`,
  `preSharedKeys/preSharedKey/Key`, `keyPairs/keyPair` with `name` and `privateKey`.
- `raw.githubusercontent.com/opnsense/plugins/master/net-mgmt/net-snmp/src/opnsense/mvc/app/models/OPNsense/Netsnmp/General.xml`:
  mount `//OPNsense/netsnmp/general`, `community`.

The commit was not recorded: the GitHub API was not reachable from the session, only the raw
files on `master`. WireGuard's and OpenVPN's tags are still not established (§1); their values are
destroyed by the allowlist either way, and `crates/fathom-ingest/tests/opnsense_xml.rs` shows it.

## 8. MOD-9: the rest of the file, 2026-12-12

Every OPNsense fact below was read from `opnsense/core` master at commit
`218c59f0984fc8adeffa9ed6ba746ea4c5360700` (2026-12-11), read 2026-12-12, in a shallow clone;
the net-snmp plugin from `opnsense/plugins` master `4a2ea01` (2026-12-08), read the same day.
Paths are below `src/opnsense/mvc/app/models/OPNsense/` unless they start `src/etc/` or
`src/www/`. Each credential entry in `secrets-xml.yaml` carries its own file and date.

### 8.1 What binds

| Section | Source read | Binds |
|---|---|---|
| `interfaces/<role>`: `ipaddr`+`subnet`, `ipaddrv6`+`subnetv6` | `src/etc/inc/interfaces.inc`: a static v4 address is configured only when `ipaddr` is an IPv4 literal and `subnet` is set (line 2198); `dhcp` at 2428; the v6 methods `slaac`, `dhcp6`, `linklocal`, `6rd`, `6to4`, `idassoc6`, `track6`, `none` at 2439-2480 | an `Address` (`value` as `a.b.c.d/len`, `family`) on unit 0 of the interface. **`dhcp`, `dhcp6`, `track6` and the other methods are not addresses and bind nothing**; the interface stays, with no unit |
| `staticroutes/route` | `Routes/Route.xml` (`network`, `gateway`, `descr`, `enabled`; the old `disabled` flag migrated by `M1_0_1`); `Routing/Gateways.xml` (`gateway_item`: `name`, `gateway`, `interface`, `ipprotocol`); `Routing/Migrations/M1_0_0.php` moves the old `<gateways><gateway_item>` into the model | a `StaticRoute` (`destination`, `next_hop` the gateway's address) in one default `RoutingInstance`, read together from the route, its gateway's name and that gateway's address (xml.rs, `Builder::join`). A route that is off, or goes through a gateway with no address (`dynamic` is empty), or whose network does not parse, binds nothing |
| `nat/rule` (port forwards) | `Firewall/DNat.xml` (mount `/nat/rule+`: `disabled`, `nordr`, `target`, `local-port`, `destination/port`) | set `port-forward` (destination); a `NatRule` per forward with its destination port, a `NatPool` (target address, local port) and `then: Pool`; `nordr` is `Off`. A disabled forward is not read |
| `nat/outbound/rule` | `src/etc/inc/filter.inc` and `src/opnsense/scripts/filter/list_legacy_outbound_nat.php` still process it; the migration assistant is the only way off it (`Firewall/Menu/Menu.php`) | set `outbound` (source): a `NatRule` with a `NatPool` for `target`, or `Off` for `nonat`. A disabled rule is not read |
| `OPNsense/Firewall/Filter/snatrules`, `onetoone`, `npt` | `Firewall/Filter.xml` | one set each (`snatrules` source; `onetoone` and `npt` static: an NPTv6 rule maps a prefix onto a prefix); `nonat` is `Off`, `target` a pool, `external` and the NPT `destination_net` the static translation |
| `filter/rule` (legacy) | `src/etc/inc/filter.inc:89-98` gives a rule its `uuid` when sorted; `scripts/filter/list_legacy_rules.php`: `'enabled' => empty($rule['disabled'])`, so an empty `<disabled/>` means enabled | a `SecurityPolicy` in one `PolicySet`: `action` from `type`, `enabled`, `description` from `descr`, `source` and `destination` when `any`, `ordinal` by position |
| `OPNsense/Firewall/Filter/rules/rule` | `Firewall/Filter.xml` (`enabled`, `sequence`, `action` pass/block/reject/match, `source_net`, `destination_net`) | a `SecurityPolicy` in a second `PolicySet`; `sequence` is the `ordinal`; `match` is not mapped (see 8.2) |

A record is named by its `uuid` attribute where the model keeps one (the XML front end puts it
after the tag, as it puts a `name` or `vlanif` there). A legacy rule or outbound NAT rule that has
no `uuid` has no name to bind under; it is read by no entry and its values are destroyed and
counted, never kept. The two filter sets are separate on purpose: a legacy rule and a model rule
are not one list on the box.

### 8.2 What has no kind, and is not read

Not invented, and reported as not read: the **gateways** themselves (no kind: a gateway's name and
address are kept readable in the capture and used once, as a route's next hop); the
**DHCP and SLAAC methods** (no kind for "this unit gets its address from DHCP"); a NAT rule set's
**`from`** (OPNsense names an interface assignment, not a unit this reader makes, so the set is
unscoped and a path trace through it stops with "could not establish"); a rule's **interface,
protocol, ports and networks** beyond `any` and a NAT rule's destination port (kept readable in
the capture, not bound); `log`, `quick`, `direction`, `category`; a rule's or route's `descr`
where no field holds it (destroyed); the `match` action (no `PolicyAction` for it); aliases.
**Unbound and dnsmasq host overrides and domains are not read.** MOD-12 (section 9) reads the two servers and
Unbound's forwarders for every name; the rest is destroyed and counted like any value no entry describes.

### 8.3 What the front end and binder gained, because the dictionary alone could not say it

- `xml.rs`: a record with a `uuid` attribute and no leaf identity is named by it (and is
  `<disabled>` or `<enabled>0` aware for NAT), and two **joined statements** built from real spans
  of the file: an address with the prefix length beside it (only when the first parses as an
  address and the second is a length that fits its family), and a route with its network, its
  gateway's name and its gateway's address. The arrangement is synthesised; every segment is bytes
  of the paste with its own span, as in the CSV front end (section 4, item 1).
- `dict.rs` and `bind.rs`: `interface_address: { addr, len }` (one `InterfaceAddress` from two
  captures, each checked alone) and `HostPrefix` (a bare address as `/32` or `/128`).
- pfSense shares the front end: `corpus/dict/pfsense/config.yaml` gained one keep-readable entry for
  the joined `ipaddr`+`subnet` statement, so its prefix length stays readable as before. pfSense
  binds nothing more.

### 8.4 Credentials

`secrets-xml.yaml` names: user password hashes, API keys and secrets (the model's `apikeys` blob
and the older `<item>` form), TOTP seeds, certificate and CA private keys, OpenVPN static and
TLS-auth keys (model and older `tls`, `shared_key`, `auth_pass`, `proxy_passwd`),
`auth-gen-token-secret`, WireGuard private and pre-shared keys, IPsec pre-shared keys (model and
older), IPsec key pairs, CARP/VHID passwords, the high-availability sync password, the net-snmp
community and SNMPv3 passwords, LDAP bind and RADIUS secrets. The labels are the five the gate has
(`psk`, `cert-key`, `snmp-community`, `tacacs-key`, `password`): a RADIUS, LDAP, CARP or API secret
is a `password`; adding labels is the owner's. Every value no entry describes is destroyed anyway.
`tests/opnsense_xml_full.rs` runs the sample `samples/config-xml-full.xml` (secrets at the lengths a
box writes: an 80-character API key, a 2048-bit OpenVPN key block, a 44-character WireGuard key, a
base64 PEM key, an 8-character pre-shared key) and asserts no byte of one is in the capture, the
fragment, the ledger, the residue or the drop counts.

## 9. MOD-12: the DNS servers, 2026-12-12

Read from `opnsense/core` master at commit `218c59f0984fc8adeffa9ed6ba746ea4c5360700` (2026-12-11), read
2026-12-12, under `src/opnsense/mvc/app/models/OPNsense/` unless it starts `src/`: `Unbound/Unbound.xml`
(mount `//OPNsense/unboundplus`; `general/enabled` a `BooleanField`; `dots/dot` rows with `enabled`, `type`
`dot` or `forward`, `domain`, `server`, `port`, `verify`, `forward_tcp_upstream`, `forward_first`,
`description`), `Unbound/Migrations/M1_0_5.php` (the old `<unbound><enable>` becomes `general/enabled` by
`isset`, so the tag's presence counts) and `M1_0_2.php` (the old `<forwarding>`),
`src/opnsense/service/templates/OPNsense/Unbound/core/dot.conf` (rows are grouped by `domain`, default `"."`: an
empty domain is every name), `Dnsmasq/Dnsmasq.xml` (mount `/dnsmasq`; `enable`; `domainoverrides` with `domain`,
`ipset`, `srcip`, `port`, `ip`, `descr`) and `src/opnsense/service/templates/OPNsense/Dnsmasq/dnsmasq.conf`.

| Section | Binds |
|---|---|
| `OPNsense/unboundplus/general/enabled` = 1, or a present `unbound/enable` when the model says nothing | a `DnsServer` (`software` unbound, `role` resolver) on the device; the model's flag wins over the old one |
| `dots/dot` that is enabled, has no domain, a `type` of `forward` or `dot` and a `server` that is an address | that address in the server's `forwarders`, only while Unbound is on. The transport (`dot`), the port and `verify` are not kept |
| `dnsmasq/enable` = 1 | a `DnsServer` (`software` dnsmasq, `role` resolver); no forwarders: OPNsense's dnsmasq takes its upstreams from System: General, which this reader does not read |

Not read, and destroyed and counted: a forwarder with a **domain** (Unbound `dot` with a domain, dnsmasq
`domainoverrides`), because it is a forward for one name to an address outside the design and the schema's
`Forwards.domain` is an edge between two servers; a disabled row; the DoT `verify` hostname; `<forwarding>`
(Unbound forwards to the system DNS servers: `src/etc/inc/plugins.inc.d/unbound.inc` near line 298, not read
by this build); dnsmasq `no_resolv`; an Unbound forward to dnsmasq on `127.0.0.1#53053`; the
`<system><dnsserver>` list. **Correction:** the MOD-9 sample used `srcip` as a domain override's target. The
template renders `server=/{{domain}}/{{ip}}#{{port}}@{{srcip}}`, so `srcip` is the source address and the target is
`ip`; the sample now uses `ip`.

No password, key or token field is in either model (the only hits for `key` are `prefetchkey`, a flag, and the
DHCP option store). Unbound's DoT carries none: `verify` is a hostname. Nothing is added to `secrets-xml.yaml`.

`dict.rs` and `bind.rs` gained `key_const` (a fixed key text for a fragment node, so two `DnsServer`s on one
device are told apart: `unbound`, `dnsmasq`), the `DnsServerSoftware` and `DnsServerRole` constants and an
`IpAddr` list for `append_scalar`; `xml.rs` gained one joined statement (a global forwarder with its type and
address, emitted only while Unbound is on). `tests/opnsense_xml_full.rs` runs the sample.

## Sources consulted

Listed once, in `README.md` §6/§7's combined source list, so this file does not carry a second
copy that could drift from the first.
