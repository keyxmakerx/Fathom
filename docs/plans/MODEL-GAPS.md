# Network modelling gaps: what the AI connector can't see, and what Fathom can't hold

**Written 2026-12-08.** It started as a gap report another Claude wrote while using the Fathom
connector against the owner's homelab design. Checked against `main` (ed7adde6), about half of that
report described what the connector key could see, not what Fathom can hold. This page sorts the
two apart and puts the work in order. Choices are on the Sign-offs card `r-model-gaps` (mockups
there), **approved 2026-12-09**: every pre-selected pick, with UPS and "Powered by" (MOD-7) brought
forward into the alpha and storage (MOD-13) parked. The same hard rules as `docs/plans/VERIFY.md` apply: `CONTRIBUTING.md` §4 green, a field
not in `schema/` does not exist (CLAUDE.md rule 3), a pasted config's credentials never arrive
(rule 4), a UI change needs a Sign-offs card with screenshots, and **draft PRs only; the owner merges**.
Each task has its own issue under the tracking issue, #418.

**People and AI apps both get every piece (the owner's note on the card).** Nothing here is
connector-only or screen-only. A kind or field a task adds is reachable on a screen, and on the
connector at the access level that fits, unless it is on the never-to-AI list for a stated reason.
Each PR shows both: a screenshot and a connector test.

## What the audit found

| The report said | What `main` holds | Kind of gap |
|---|---|---|
| No VLANs, no IPs on interfaces | `Vlan`, `VlanMember`, `LogicalUnit` and `Address` exist. The connector offers them only at the **addresses** level (`crates/fathom-server/src/ai_reading.rs`, the `Tier::Addresses` rows) | The key's access level |
| No NetBird/overlay | `OverlayNetwork` (NetBird is one of its providers) exists and is drawn. The connector withholds it **on purpose** (test `no_security_nat_or_vpn_kind_is_on_any_list`) | Policy |
| Firewall, NAT on a note | `Zone`, `SecurityPolicy` and `NatRule` exist and are filled by the Junos parser. Hidden from AI by the same test. No OPNsense parser | Policy and a missing parser |
| UPS isn't a device, no power chain | Power leads are cables between C13/C14 or NEMA 5-15 ports and PSU inlets. A UPS is a Device with role `other` or a Chassis. There's no `ups` role (deliberately left out, `schema.yaml` Device.role) and nothing answers "what is on this UPS" | Missing view |
| Published ports refuse `tcp` | Fixed on 2026-10-31 (`ai_value.rs` takes tcp, udp or sctp in any case). Not reproduced | Needs the error text |
| The Link edge disappeared | Retired on purpose on 2026-11-03 (r107): old Links become Cables | Not a gap |
| The IP plan isn't visible | The IP plan page's kinds (`Ipam*`) are on no connector list | The connector's lists |
| Wi-Fi, DNS, storage, public hostnames | There's only an `access_point` role, `SystemSettings.name_servers`, nothing for disks, nothing for hostnames | Real model gaps |

**Owner action, no code needed:** re-issue the homelab key with the **addresses** level ticked. That
makes VLANs and interface addresses readable and addable today.

## Tasks

Sizes: S (a day or less), M (two to four days), L (a week). One draft PR each.

### Before the alpha

**MOD-1 · Show the key's access levels and what each one unlocks (S, #405).** `whoami` lists the levels
the key lacks and, for each, the kinds it would open (addresses: VLANs, interface addresses, the IP
plan). The key form in Settings › AI apps says the same under each tick. Mockup on the card.

**MOD-2 · Refusals say a kind is hidden on purpose (S, #406).** When an AI asks for or reads past a kind on
the never-to-AI list, the refusal and `read_design`'s `withheld` say "kept from AI apps on purpose",
not "this connection may not add it". That is what turned a policy into a reported gap.

**MOD-3 · The IP plan on the connector (M, #407).** Add `IpamVrf`, `IpamPrefix`, `IpamRange`,
`IpamAddress`, `IpamReservation`, `IpamVlanGroup`, `IpamVlan`, `IpamAsnRange` and `IpamAsn` to the
addresses level for reading. Adding them through AI goes through the same refusal rules as the IP
plan page (overlaps, a prefix outside its parent). `dns_name` stays text only.

**MOD-4 · Overlay networks for AI (S, the card decides, #408).** Take `OverlayNetwork` and `OverlayMember`
off the never-to-AI list at the addresses level. It holds no key, token or preshared secret, and the
schema forbids it ever holding one. Security policy, NAT and IPsec stay hidden.

**MOD-5 · Find the `tcp` refusal (S, bug, #409).** Ask for the exact refusal text, then reproduce it against
the running server's version. If the server is older than 2026-10-31, the fix is to upgrade. If not,
find the path that skips `ai_value::normalise`.

**MOD-6 · Notes into fields (S, #410).** Once MOD-1 and MOD-3 land, the connector's instructions tell an AI
that notes like "PVID 50" or "10.0.20.5/24" can be offered back as AI ideas that add the real
VLAN membership or address. A person still accepts each one.

**MOD-7 is above the line, by the owner's pick.**

**MOD-7 · UPS and PDU, and "Powered by" (M, #411).** Add `ups` and `pdu` to Device.role (reopens the
schema's note on merit: the owner now wants power in the elevation). The device panel gets a Power
section that follows power cables: "Powered by UPS-1 → PDU-A outlet 3 · single-fed". A UPS's panel
lists what it feeds. The Power lens greys everything a chosen UPS doesn't feed. This replaces the
"On UPS" tag.

### After the alpha

**MOD-8 · Containers from a paste (M, #412).** The host device's Paste dialog accepts `docker ps
--format json` output or a compose file, and shows a preview with a tick per container, its networks
and published ports. **Environment values never arrive**: the redaction gate runs in the browser
first and the compose parser keeps variable names only (rule 4). Fills BlackOpal's ~70 containers.

**MOD-9 · OPNsense config paste (L, #413).** A parser for `config.xml` beside the Junos one: interfaces,
VLANs, addresses, routes, NAT, firewall rules, DNS forwarders. The file carries password hashes,
keys and certificates, so the gate's tests must use the real lengths and shapes OPNsense stores
(rule 2). Needs a research pass on the format first, with sources.

**MOD-10 · Wi-Fi networks (M, #414).** A small `WifiNetwork` kind: SSID, band, the VLAN it lands on, and
the access points that broadcast it. A passphrase is never a field (it belongs in the vault,
ADR-0042). It lives in the IP plan page as a tab beside VLANs, and on the AP's device panel.

**MOD-11 · Public hostnames (M, #415).** A hostname kind tied to the published port or container that
serves it, and to the proxy container that routes it (HAProxy SNI, Caddy, Traefik). Shown on the
container's panel. Fathom stores the name only and never resolves it.

**MOD-12 · DNS (M, later, #416).** Zones, resolvers and forwarders, linked to the server or container that
runs them, so "Unbound forwards to Ruby" is an edge, not a note.

**MOD-13 · Storage (M, parked by the owner on 2026-12-09, #417).** Disks and arrays on a server: bay, size, which array, the array's
kind (SnapRAID, mergerfs, ZFS, RAID). A disk is also a stock item, so spares stay countable.

## After the alpha: how each piece is built (written 2026-12-11)

Checked against `main` (ed7adde6) and #421's branch. Two corrections to the table above first:

- **An OPNsense reader exists.** `crates/fathom-ingest/src/xml.rs` has read a `config.xml` whose
  root is `<opnsense>` since 2026-10-25 (`corpus/dict/opnsense/config-xml.yaml`). It binds the
  hostname, interface assignments and VLANs. So MOD-9 extends a dictionary; it is not a new parser.
  Size M, not L.
- **Containers already have kinds.** `Container`, `ContainerNetwork` and `PublishedPort` are in
  schema 0.11 (ADR-0058), the editor commands are in `client/src/document/docker.ts`, and the
  connector reads them at the layout level. Nothing parses Docker output yet. So MOD-8 needs no
  schema bump and does not wait on #421.

**Order (the owner's, from the card):** MOD-8, MOD-10, MOD-11, MOD-9, MOD-12. **One schema bump,
0.42, declares the MOD-10, MOD-11 and MOD-12 kinds together** (ADR-0058's one-bump precedent), on
top of #421's 0.41, so parallel branches never fight over the version. Server migrations, if any,
use 0125 to 0129. The new kinds are read by AI apps at the **addresses** level, beside `Vlan`.

**MOD-8 · Containers from a paste (no schema change).** A new front end,
`crates/fathom-ingest/src/docker.rs`, reached through the wasm shell like the others. It reads
`docker ps --format json` (one object per line; `Names`, `Ports`, `Networks`) and a compose file
(`services.*.container_name|ports|networks|network_mode`, top-level `networks.*.driver|name|ipam`).
It is an allowlist like the XML reader: only names, ports and networks are read, as typed values;
**environment, labels, commands, volumes and every other key are destroyed unread and only
counted** ("12 environment values removed"). Nothing from `environment` arrives, not even the
variable names: `Container` has no field for them (ADR-0058 decision 5). A surviving name that
`looks_like_credential` is dropped and counted. Docker's own facts the reader leans on, read
2026-12-11: `docker ps` groups port ranges and prints unpublished ports bare
(`docker/cli` `cli/command/formatter/container.go`, `DisplayablePorts`); a service without
`networks` joins the project's `default` network (`compose-spec` `container_spec.md`,
"implicit default network"). The JSON and the compose reader are hand-written, depth-capped and
first-party (no new crate). The Paste card notices Docker output, asks which host (the selected
server first), and shows one tick per container with its networks and ports. Applying is one batch
and one undo through `docker.ts`. A second paste onto the same host adds what is new and never
removes; containers the paste no longer lists are shown unticked. Tests: real `docker ps` and
compose shapes, including a compose `environment` holding a password at a length a real image
takes (rule 2); a connector test that the added containers read back.

**MOD-10 · Wi-Fi networks (0.42).** `WifiNetwork`, owned by the `Site` (`HasWifiNetwork`): `ssid`
(1 to 32 octets: IEEE 802.11-2016 §9.4.2.2 as cited by Fuchsia's `MAX_SSID_BYTE_LEN`, and
Microsoft's `DOT11_SSID`, both read 2026-12-11), `bands` (2.4, 5, 6 GHz), `vlan_id`, `security`
(open, OWE, WPA2/WPA3 personal or enterprise), `hidden`, `note`. `Broadcasts`: an access point (any
Device) to the network. **No passphrase field, ever** (vault, ADR-0042); the schema doc says so.
It lives in the design, because an SSID is configured on access points (ADR-0083 decision 2: the
drawing holds what is configured). The IP plan page's Wi-Fi tab lists every design's networks
through the estate index, grouped by VLAN; the AP's panel lists and adds them. The tab needs the
IP plan screens (#365) on `main` first.

**MOD-11 · Public hostnames (0.42).** `Hostname`, owned by the `Site`: `name` (`Fqdn`, never
resolved), `public` (on the internet or inside only), `note`. `ServedBy`: to the `Container`,
`PublishedPort` or `Device` that answers it. `RoutedVia`: to the proxy `Container` or `Device`
(HAProxy, Caddy, Traefik), with `tls` (terminates or passes through). Shown under each container
in a new Containers section on the host's panel, which MOD-8 adds.

**MOD-9 · OPNsense, the rest of `config.xml` (no schema change).** Extend
`corpus/dict/opnsense/config-xml.yaml` with interface addresses (`ipaddr` and `subnet` joined into
one `Address`), static routes (`//staticroutes`, gateways from `//OPNsense/Gateways`), port
forwards and outbound NAT, and filter rules (both the legacy `<filter>` and the MVC
`//OPNsense/Firewall/Filter`; mounts read from `opnsense/core` master on 2026-12-11). Unbound and
dnsmasq forwarders wait for MOD-12. Firewall rules and NAT stay kept from AI apps (MOD-4).
`secrets-xml.yaml` gains the OpenVPN static keys, API keys, certificate private keys and the
WireGuard keys, each looked up in the model files with a date before it is written, and tested at
the lengths OPNsense really stores (rule 2).

**MOD-12 · DNS (0.42).** `DnsServer`, owned by the `Device` or `Container` that runs it
(`software`: Unbound, dnsmasq, BIND, Pi-hole, AdGuard Home, CoreDNS, other; `role`: resolver,
authoritative or both). `DnsZone` (`name`: `Fqdn`), owned by the `Site`; `Serves`: server to zone.
`Forwards`: server to server, with an optional `domain` for a per-domain forward and
`addresses` for a forwarder outside the design (1.1.1.1). "Unbound forwards to Ruby" becomes one
`Forwards` edge. Shown as a DNS section on the device or container. The OPNsense dictionary then
binds Unbound's forwarders (`//OPNsense/unboundplus`, `dots`) and dnsmasq's.

## Why this order

MOD-7 sits before the alpha because the owner asked for it. MOD-1 and MOD-2 cost little and stop an AI misreporting the product. MOD-3 and MOD-4 put kinds Fathom
already has in front of the connector. Everything after the alpha adds kinds, and each one is a
schema bump, so they wait.
