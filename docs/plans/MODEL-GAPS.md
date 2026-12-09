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

## Why this order

MOD-7 sits before the alpha because the owner asked for it. MOD-1 and MOD-2 cost little and stop an AI misreporting the product. MOD-3 and MOD-4 put kinds Fathom
already has in front of the connector. Everything after the alpha adds kinds, and each one is a
schema bump, so they wait.
