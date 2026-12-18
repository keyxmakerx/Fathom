# ADR-0093: Load balancers: virtual addresses and pools in the graph and the trace

> **Status:** Accepted 2026-12-18. Proposed 2026-12-11; built, and its look approved on the Sign-offs page (director's note, 2026-12-18). Still not built: HA pairs and route domains (#444, #445). Card r163
> (2026-11-30) approved building the F5 engine; this record settles how. Schema 0.43 and the trace
> are built on the recommended picks below so the owner can judge them working; any pick the owner
> changes is changed in code before the PR is called ready. Plan: `docs/plans/F5-BIGIP.md` (F5-0).

## Why

A load balancer takes a flow sent to one address (the virtual address) and hands it to one of
several servers (the pool). Fathom's trace could not say that: a flow to an F5's virtual address
stopped with "could not establish" because no unit holds the address, and nothing in the graph said
where the F5 sends it. Key Maker runs two F5s, one inside and one in the DMZ, in front of the same
servers. Card r163 asked for BIG-IP drawn as what it is and traced through.

## What F5 says (looked up 2026-12-11)

| Fact | Source |
|---|---|
| A virtual server's `destination` is an address and a port (`a.b.c.d[:port]`), default `any:any`; `ip-protocol` defaults to any; `pool` is the default pool, default none. | F5, *tmsh reference v15, ltm virtual* (clouddocs.f5.com/cli/tmsh-reference/v15/modules/ltm/ltm_virtual.html), read 2026-12-11 |
| A disabled virtual server stops accepting new connections; existing ones finish. Default enabled. | same page |
| `source-address-translation type`: `automap` uses self IP addresses, `snat` a SNAT pool, `lsn` an LSN pool, `none` no translation. | same page |
| `translate-address` and `translate-port` can be disabled, so the flow keeps its original destination. | same page |
| A virtual address answers ARP unless set otherwise: "Enables or disables ARP for the specified virtual address. The default value is enabled." | F5, *tmsh reference v16, ltm virtual-address* (clouddocs.f5.com/cli/tmsh-reference/v16/modules/ltm/ltm_virtual-address.html), read 2026-12-11 |
| Automap "selects one of the system's self IP addresses (typically a floating self IP address of the egress VLAN)", falling back to a floating address of another VLAN. | F5, *BIG-IP Local Traffic Manager: Concepts 11.5.1, SNATs* (techdocs.f5.com/kb/en-us/products/big-ip_ltm/manuals/product/ltm-concepts-11-5-1/17.html), read 2026-12-11. An 11.x manual; no newer text found in this session. <!-- VERIFY against a current TMOS 17 manual --> |
| Without SNAT the usual set-up needs "The BIG-IP system is the default gateway for the server subnet"; otherwise the client may reject the reply "because the source of the response does not match the destination of the request". | same SNATs chapter |

## Decisions

1. **DECISION — new kinds, not NAT.** Three config-layer kinds and five edges (schema 0.43):

   | Kind | Fields | Contained by |
   |---|---|---|
   | `VirtualServer` | `name`, `destination` (IpAddr), `port` (absent = any), `protocol` (absent = any), `enabled` (absent = enabled), `source_translation` (`none` / `automap` / `snat_pool`, absent = none) | Device (`HasVirtualServer`) |
   | `LbPool` | `name` | Device (`HasLbPool`) |
   | `LbPoolMember` | `address` (IpAddr), `port` (absent = the flow's own port) | LbPool (`HasPoolMember`) |

   References: `UsesPool` (VirtualServer → LbPool, 0..1) and `SnatFrom` (VirtualServer → NatPool,
   0..1, used only when `source_translation` is `snat_pool`; the SNAT pool reuses 0.39's `NatPool`).

   Why not reuse `NatRule`: a NAT rule has one answer. A pool hands each flow to one of several
   members by health and balancing settings Fathom does not record, and a NAT rule that names
   several addresses would read as "the answer is the first one". What we lose: a second place
   that says "this address becomes that one", and the Routing lens's NAT count does not include
   virtual servers.

   Not modelled, on purpose: health monitors, balancing method, weights, priority groups,
   persistence, iRules and policies, SSL profiles, `translate-address disabled` (a transparent
   virtual server), wildcard and network virtual servers (`mask`), route domains (F5-4, Q5) and HA
   pairs (Q4). A member does not reference the device that holds its address: the trace finds the
   holder by address, as it does for every other far end, so a reference would be a second truth
   that can disagree.

2. **DECISION — the trace stops at the virtual address and walks each member.** When a walk arrives
   on a device holding an enabled virtual server whose address matches and whose port and protocol
   match the flow (or are any), the walk ends there with a pool hop:

   ```text
   F5-DMZ    in on 1.1
             virtual address 10.1.1.10 port 443 (TCP)
             pool web (3 members)
             Which member gets a flow depends on health and balancing settings Fathom does not record.
   ```

   The result then carries one walk per member from the F5 onward, each labelled with its member
   (`10.0.2.11:443 · web-1`). No member is "the" answer and none is ranked. The trace panel lists
   them under the F5 hop; each member opens to its own hops. A device holding the virtual address
   answers for it on the wire (ARP is on by default, row 5 above), so a cable search that reaches
   the F5 looking for the virtual address arrives.

   When no port was given and the address has virtual servers on several ports, the walk stops:
   "10.1.1.10 has virtual servers on ports 80 and 443; give a port to follow one".

3. **DECISION — what it says it does not know.** Every pool hop carries the fixed line above. A
   disabled virtual server stops the walk: "virtual server web-443 on F5-DMZ is disabled in the
   design". A virtual server with no pool, or a pool with no members, stops it too, naming which.
   A member no route reaches ends with the trace's existing wording and the other members still
   walk.

4. **DECISION — the return path, in words a home-labber follows.** Each member walk carries a
   return walk:
   - **Automap:** the F5 rewrites the flow's source to its own address on the way out, so the
     server replies to the F5. The return walk goes from the member to the F5's own address on the
     interface the member walk left by. When that interface holds several addresses, it says which
     it could not establish.
   - **SNAT pool:** the same, to the pool's first address, which the F5 answers for.
   - **None:** the server replies to the client's own address, so its route back must pass through
     the F5. The return walk goes from the member to the client; if it does not pass through the
     F5, it ends "could not establish: the reply from web-1 to 192.0.2.10 does not pass through
     F5-DMZ in the design. Without source translation it must, or the client drops it". When the
     client's address is not known (the trace started on a device with several), it says that.

5. **DECISION — where it lives in the client.** The device panel's Details tab gains a "Virtual
   addresses" section for any device whose role is `load_balancer`, of any vendor: each virtual
   server as one row (address, port, protocol, pool, members), with add, edit and delete, each one
   undo step through `client/src/document/`. It joins the panel's section chooser (sign-off r60).

## Follow-up, named here so it is not lost

- **HA pairs (Q4).** Two BIG-IPs sharing floating self IPs and virtual addresses. Today each stands
  alone and a floating address is drawn on one of them.
- **Route domains (Q5).** Map to `RoutingInstance` when a real config uses them (F5-4).
- **Transparent and network virtual servers** (`translate-address disabled`, `mask`).

## Disagreements

None.
