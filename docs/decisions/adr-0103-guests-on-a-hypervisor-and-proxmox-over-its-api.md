# ADR-0103: Guests on a hypervisor, and reading Proxmox over its API

**Status:** accepted 2026-12-11. Key Maker approved Sign-offs card `d57-proxmox-over-the-api` with
every pick as pre-selected: a guest is owned by its node and drawn on the Inside stop; a guest
Proxmox no longer lists is suggested for removal and never ticked for you; reading one node reads
the whole cluster.

**Accepts:** ADR-0037 (a server is a `Device` with a role). It was Proposed; the d57 card builds
on it (a Proxmox node is a `Device`, role `server`), so the card's approval accepts it.

**Extends:** ADR-0082 (Fathom reads devices and never writes) with a third way to read, the
Proxmox API; ADR-0089 §9.3 (one shape for every outside system: the reader calls it, fixed calls,
named fields only); ADR-0067's Proxmox file import (its secret dropping, now in the reader).

## 1. A guest is its own kind, owned by its node

ADR-0037 refused a `Server` kind on its three-limb test: a server shares a `Device`'s fields,
edges and lifecycle. A guest fails that test the other way, so it earns a kind:

| Limb | A guest |
|---|---|
| Distinct fields | A cluster-wide number (`vmid`), a kind (VM or container), a run state, a template flag. |
| Distinct edges | Owned by the node that runs it (`HasGuest`); its NICs plug into a bridge inside that node (`VNicOn`), never into a cable. |
| Distinct lifecycle | It moves between nodes and keeps its number. A box in a rack does not. |

Schema 0.45 (`docs/SCHEMA-HISTORY.md`): `Guest` and `GuestNic`, `HasGuest`, `HasGuestNic`,
`VNicOn`, `BridgePort`, `bridge` on `Interface.form` and `Interface.vlan_aware`. A node's NICs are
`Interface`s, its bonds `AggregateInterface`s with `MemberOfAggregate`, as they already were for
every other platform. A guest has no description, cloud-init or start-up field: those are where a
guest's config keeps passwords and keys, and a credential is protected by never arriving.

A guest that moves is re-owned: its `HasGuest` edge from the old node is removed and one from the
new node added, in the same undo step. Its number, NICs, notes and tags go with it.

## 2. Facts this rests on

Read on 2026-12-11 from the sources named, not from memory (CLAUDE.md rule 1).

| Fact | Source |
|---|---|
| API tokens have their own permissions and expiry; with privilege separation (the default) a token's rights are the intersection of the user's and the token's ACLs. `PVEAuditor` "has read only access". | Proxmox VE wiki, "User Management" (stored copy of 21 May 2026, read 2026-12-11); the design thread read the 25 Nov 2026 edit the same day. |
| The header is `Authorization: PVEAPIToken=USER@REALM!TOKENID=UUID`; `pveum user token add` takes `--privsep` (default 1) and `--expire` (a Unix time); the secret is shown once. | pveum(1) manual, read by the design thread 2026-12-11 (brief d57). |
| The commands the Read dialog shows: `pveum user add`, `pveum user token add USER TOKENID -privsep 1` with an `expire` time, `pveum acl modify PATH -token 'USER!TOKENID' -role PVEAuditor`. | Proxmox VE admin guide, `pveum.adoc` ("API Tokens" and "Examples"), proxmox/pve-docs master, read 2026-12-11. |
| A node's certificate fingerprint is shown under the node's System group, Certificates, column Fingerprint. | `www/manager6/node/Config.js` and `node/Certificates.js`, proxmox/pve-manager master, read 2026-12-11. |
| A VM's `name` and a container's `hostname` are DNS names (letters, digits, `-`, `.`). | `PVE/QemuServer.pm` (`dns-name`), pve-common `JSONSchema.pm`, pve-container `PVE/LXC/Config.pm`, read by the attack round 2026-12-11. |
| `GET /cluster/status` needs `Sys.Audit` on `/`; `GET /cluster/resources` is open to any user and lists what the caller may see. | `PVE/API2/Cluster.pm`, proxmox/pve-manager master, via raw.githubusercontent.com, read 2026-12-11. |
| `GET /nodes/{node}/qemu/{vmid}/config` and `GET /nodes/{node}/lxc/{vmid}/config` need `VM.Audit` on `/vms/{vmid}`. | `PVE/API2/Qemu.pm` (proxmox/qemu-server) and `PVE/API2/LXC/Config.pm` (proxmox/pve-container), master, read 2026-12-11. |
| The guest agent's `network-get-interfaces` needs `VM.GuestAgent.Audit` (patch applied 2025-07-17 for Proxmox VE 9). `VM.GuestAgent.Audit` is in the VM `audit` privilege group, and `PVEAuditor` is built from every `audit` group. | pve-devel, "[PATCH qemu-server 3/9] api: agent: use more specific guest agent privileges", 17 Jul 2025; `PVE/AccessControl.pm`, proxmox/pve-access-control master, lines 1161-1162 and 1270-1272, read 2026-12-11. |

**Could not establish:** which privilege the guest agent needed before Proxmox VE 9 beyond the
forum's word (`VM.Monitor`, which `PVEAuditor` lacks). So agent reads are **not built** here: the
brief allows them only within `PVEAuditor`, which holds on 9 and not, as far as could be
established, on 8. Addresses come only from what a guest's config states (§4).

## 3. How a read goes

The same steps as an SNMP or SSH read (ADR-0082 "As built"), with Proxmox's parts:

1. **Who and where.** Draw on the design; reading on for the organisation and allowed by the
   server; the node's management address inside a range a Steward listed. Port 8006 unless the
   range says otherwise.
2. **Which certificate.** Before any token is sent, the reader opens TLS to the node and answers
   only the SHA-256 of the certificate it was shown. A person confirms it by typing its last 16
   hex digits (the same fingerprint Proxmox shows under the node's System, Certificates), or a
   Steward confirms a range's as one batch. From then on the reader refuses the handshake unless
   that exact certificate is presented and its signature checks. A changed certificate (renewed
   by ACME, or someone in the way) stops every read until someone confirms it again. This is
   ADR-0082 §4.4's host-key rule applied to TLS. Sixteen, not eight: the pin never asks who
   signed the certificate, so someone in the way can make certificates at will and grind 8 hex
   digits (32 bits) in minutes; 16 is 64 bits (attack round, 2026-12-11). An SSH host key's 8
   base64 characters are 48 bits and stay as they are.
3. **Which token.** A vault login of kind `api`, ticked read-only, with a Fathom copy: the user
   field is the token id (`fathom@pve!reader`), the secret the token's UUID. Opening it files
   `vault_read` with purpose `read`, as every read does.
4. **The reader reads** a fixed list of GET calls, and nothing a job names: cluster status, the
   guests in cluster resources, each node's network, each guest's config. A job never carries a
   path. No call writes; there is no POST, PUT or DELETE in the reader.
5. **Named fields only.** From each answer the reader copies the fields on its own list and drops
   the rest unread, as ADR-0089 §9.3 asks: from a guest config, `name` or `hostname`, `template`,
   `tags` and the `netN` and `ipconfigN` keys, and from those only bridge, tag, MAC, model and the
   `ip=`/`ip6=` address. `description`, `cipassword`, `sshkeys`, `ciuser`, `args`, `hookscript`
   and every other key are never copied. The redaction gate's bare detector runs on every copied
   string in the reader, whatever its field, and one it flags is dropped and counted; the server
   runs it again and withholds one that still looks like a password. What it cannot do: a name
   is a DNS name, and a DNS name like `root-pw-Summer2024` is not one the detector can tell from
   a host name. Only what is shaped like a hash or a key is stopped there. Hidden characters
   are the server's to stop: before its second gate, every text in a Proxmox reading holding a
   control, invisible or bidi character (`field_defs::is_unsafe_char`, the rule a field write
   obeys) is replaced and counted, so a name can't display as something else and a zero-width
   space can't split a secret past the detector. The reader only trims controls and length; one
   rule in one place (attack round two, 12 Dec 2026).
6. **Bounded.** Every socket read and write, the handshake's included, is held to the read's
   deadline; an answer is at most 4 MiB however it is framed; a NIC keeps at most 16 addresses.

## 4. The review

The reading is compared in the browser against the open design, as every reading is, and shown in
the importer's review: **New**, **Match**, **Differ**, plus **Moved** (a guest Proxmox now lists on
another node of the cluster) and **Gone** (a guest the design holds under a read node that Proxmox
no longer lists). Gone is never ticked for you. Nodes match by name; guests by number among the
cluster's nodes, then by any NIC's MAC. Accept is one undo step.

The cluster is only what the read node says it is. So a device elsewhere in the design that
shares a name with one of the reading's other nodes is changed only through that node's own row:
ticked for you when the device is drawn as a server, never otherwise, and every guest, bridge,
move or removal on it waits on that tick (attack round, 2026-12-11).

## 5. What is not here

- Guest agent reads (§2, could not establish).
- Scheduled reads (ADR-0082 §4.6), and site readers (ADR-0089): a Proxmox job is self-contained,
  as an SNMP or SSH job is, so a site reader runs it unchanged.
- Docker paste (MOD-8, its own PR).
