# ADR-0113: NetBird in the design: groups, policies, routing peers and proxy services

**Status:** proposed 2026-12-26, step one of three. The owner asked on 2026-12-25 how NetBird's VPN, routing and reverse
proxy could fit into Fathom and, on the director's clearance, to start it. Plan and sources: `briefs/netbird/plan.md` in
the project files. Step two (reading from NetBird, ADR-0114) and step three (Checks) are not part of this record.

## Decision

Fathom **documents and traces** NetBird. It does not become a VPN or a proxy, and it never writes to NetBird (ADR-0082:
Fathom reads and never changes a device).

1. **Model (schema 0.57).** On an `OverlayNetwork` of provider `netbird`, by hand: `OverlayGroup` (members: devices and
   resources through `InOverlayGroup`), `OverlayPolicy` (`PolicyFrom` and `PolicyTo` groups, protocol, ports,
   bidirectional), `OverlayResource` (an address, prefix or domain, with `RoutedBy` routing peers carrying metric and
   masquerade) and `OverlayService` (a reverse-proxy service: domain, mode, and only whether SSO, a password and a PIN are
   on, with `ServiceTarget`). All fields are optional to enter; a network with none behaves exactly as before.
2. **Trace.** When a flow crosses a NetBird network that holds policies, the tunnel hop names the policy that allows it
   (source group, destination group, protocol and ports), the routing peer chosen (lowest metric) and what masquerade does
   to the source address. Nothing is guessed: a source in no group, a destination no policy reaches, or a flow no policy
   allows stops the trace with "could not establish" and says that either a policy is missing from the design or the flow is
   blocked, because NetBird allows nothing until a policy does. A destination that is a resource's domain needs a stated
   address; Fathom never resolves names. A device that a proxy service points at says so on the hop, with which sign-in
   kinds are on, and "no sign-in: public" when none is.
3. **Never stored.** Setup keys, users, personal tokens, a service's auth values, target custom headers, a peer's public
   IP, serial number or location have no field and may not gain one (CLAUDE.md rule 4). Only on-or-off is kept for a sign-in.
4. **What is not claimed.** Whether a peer is connected, whether a policy is currently applied, whether ACL groups restrict a
   legacy Route (the separate Routes feature is not modelled here), and what the proxy does at runtime are not read.

## Sources (read 2026-12-25 unless marked)

- Networks, resources, routing peers, policies: https://docs.netbird.io/manage/networks
- Masquerade default and the return route for 100.64.0.0/10: https://docs.netbird.io/manage/networks/how-routing-peers-work
- Reverse proxy (beta): https://docs.netbird.io/manage/reverse-proxy
- Action owed: the owner reads and dates these pages before the Checks in step three rely on them (not needed for step one,
  which only restates them as labels).

## Consequences

Step two reads the same model from NetBird's API as suggestions a person accepts, with its own ADR and security review.
