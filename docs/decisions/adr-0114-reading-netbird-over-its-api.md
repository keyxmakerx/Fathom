# ADR-0114: Reading NetBird over its API

**Status:** proposed 2026-12-26; the director's answers of the same day are in (set of four issuing keys, keys 946-949 and schema 0.58, routes tick off by default, named public host). Step two of three; builds on ADR-0113 (the model, #576).

**Extends:** ADR-0082 (Fathom reads and never writes), ADR-0089 §9.3 (one shape for every outside system: fixed calls, named
fields only), ADR-0103 (Proxmox over its API: its vault login, certificate pin and review). **Changes** ADR-0103's pin rule
for hosts whose certificate renews (§4) and the allowed-range rule for a public host (§5).

## 1. Facts this rests on

Read through the docs site on the dates shown (CLAUDE.md rule 1). The site is a stored copy; its own page dates are given where it has one.

| Fact | Source |
|---|---|
| Base URL `https://api.netbird.io`; headers `Accept: application/json`, `Authorization: Token <TOKEN>`. | docs.netbird.io/api/resources/peers, copy of 2026-12-25 |
| `GET /api/peers`, `/api/groups`, `/api/policies`, `/api/networks`, `/api/networks/{id}/resources`, `/api/networks/{id}/routers`, `/api/reverse-proxies/services` exist, with the field names used in §3. | the matching `/api/resources/*` pages, copies of 2026-12-23 to 2026-12-25 |
| `/api/routes` is in the Routes section, marked deprecated. | docs.netbird.io/api, copy of 2026-12-24 |
| "An Auditor can read every configuration in the account but can't modify anything." An Owner or Admin can make a service user with the Auditor role and a token for it; an Auditor cannot make personal tokens. | docs.netbird.io/manage/team/user-roles, "Updated December 16, 2026" |
| A service's `auth` holds `password_auth.password`, `pin_auth.pin` and `header_auths[].value`. The page says the header value is "Cleared in responses", yet its example GET response shows all three filled. | docs.netbird.io/api/resources/services, copy of 2026-12-25 |
| A peer carries `connection_ip`, `serial_number`, `city_name`, `country_code`, `geoname_id`, `user_id`, `network_addresses[].mac`, `last_seen`. | peers page, 2026-12-25 |
| Cloud limit 120 requests a minute; the Auditor role is read true, write false in source. | plan.md (read 2026-12-25 from `management/server/permissions/roles/auditor.go`); not re-read here |
| Licence: calling the API copies none of the AGPL server code. | plan.md, repository LICENSE |

**What NetBird's OpenAPI document settled** (`shared/management/http/api/openapi.yml` on `main` of netbirdio/netbird, read 2026-12-26; the commit was not recorded):

- A service's `auth` is `password_auth`, `pin_auth`, `bearer_auth` (SSO), `link_auth` and `header_auths[]`, each with `enabled`. Secrets live in `password_auth.password`, `pin_auth.pin` and `header_auths[].value`; the reader indexes only `enabled`.
- A service also has `access_restrictions` (CIDR and country lists, CrowdSec mode) and `private`: "NetBird-only", its target a proxy cluster, peers authenticating by tunnel identity. **Not public.** The reader sets `restricted_on` when either holds (§3).
- A service target has `access_action`: `inherit`, `bypass` (skips the service's sign-in) or `block`. The model has no place for it; the reader counts bypass targets and says so, and does not copy it.
- A policy rule has `action` (`accept` or `drop`), a protocol of `all`, `tcp`, `udp`, `icmp` or `netbird-ssh`, `ports` as strings, `port_ranges` as `{start, end}`, `sources` and `destinations` as groups, and optional `sourceResource` and `destinationResource`. The model holds an `accept` rule over the first four protocols from groups; every other rule is counted ("rules that are not accept", "for a protocol the design has no word for", "from a resource") and never guessed. A dropped rule is **not** modelled, so a trace never shows a flow as blocked by one.
- Network ids are letters, digits, `_` and `-` (the reader refuses any other before it goes into a path).

**Could not establish:** the lifetime NetBird allows a personal or service token; which CA signs `api.netbird.io` today (outbound TLS to it is blocked from this container). Route fields (`network`, `network_id`, `peer`, `metric`, `masquerade`, `enabled`, `access_control_groups`) are copied by name and an absent one is left out, because the Route schema in the document was not read to the end.

## 2. The fixed GET list

Eight calls, in this order, and nothing a job names: `/api/peers`, `/api/groups`, `/api/policies`, `/api/networks`, then
for each network `/api/networks/{id}/resources` and `/api/networks/{id}/routers`, then `/api/reverse-proxies/services`, and
(Steward-ticked, off by default) `/api/routes`. No query string, no POST, PUT, PATCH or DELETE exists in the reader. Network ids
come from the answer to `/api/networks` and must match `^[A-Za-z0-9_-]{1,64}$` before they go into a path. At most 50 networks are
read (a 51st is counted and said); the reader waits 600 ms between calls, so a full read is under 110 calls and under the
120-a-minute limit. An answer is at most 4 MiB; a redirect is never followed; port 443 only.

## 3. What is copied

Per endpoint, through a parser that holds only these fields. The answer is parsed **through** the list (`netbird::Shape`, one
constant per endpoint): a key that is not on it is skipped by the parser and never becomes a value, so a password, PIN, header
value or setup key sharing an object with a kept field is never held in memory (director's round-2 check, 2026-12-26). A new
NetBird field fails closed by being ignored. `targets[].host` of a service is kept on purpose: it is the upstream the service
forwards to, the one text NetBird lets an operator type there, and the design needs it to draw where the service ends; it
passes the gate like every text. Every text is read **whole** by the gate and cut to 128 characters afterwards; a text that is
cut, a list past its bound and an id outside its shape are each counted in the reading. Ids pass the gate too.

| Endpoint | Copied | Becomes |
|---|---|---|
| peers | `id`, `name`, `hostname`, `ip`, `groups[].name` | `OverlayMember.peer_id` (new), a device name hint, the member's VPN address, group membership |
| groups | `name`, `peers[].id`, `resources[].id` | `OverlayGroup`, `InOverlayGroup` |
| policies | `name`, `enabled`, `rules[]`: `sources[].name`, `destinations[].name`, `destinationResource.id`, `protocol`, `ports`, `port_ranges`, `bidirectional` | `OverlayPolicy`, `PolicyFrom`, `PolicyTo` (a disabled policy is shown, not suggested) |
| networks, resources, routers | network `name`; resource `name`, `address`, `type`, `groups[].name`; router `peer`, `peer_groups`, `metric`, `masquerade`, `enabled` | `OverlayResource`, `RoutedBy` |
| services | `domain`, `mode`, `targets[].{type,port,target id}`, and **only whether** each sign-in kind is present and on | `OverlayService`, `ServiceTarget`, and the on/off flags |

**Never copied, and never read into a variable:** setup keys, users (`user_id`, e-mail, names), personal and service tokens,
`auth.password_auth.password`, `auth.pin_auth.pin`, `auth.header_auths[].value`, `targets[].options.custom_headers`, a peer's
`connection_ip`, `serial_number`, `city_name`, `country_code`, `geoname_id`, MAC, `last_seen`, `os`, `kernel_version`, `version`,
`ssh_enabled`, `local_flags`, and every access-restriction *value* (the CIDR and country lists). The sign-in decoder for a service
is a struct of booleans (`present: bool`), so there is nowhere for a password to land. The redaction gate's bare detector then
runs on every copied string, and a flagged string is dropped and counted (ADR-0103 §3.5); the server runs it again, plus its
unsafe-character replacement, before anything is shown.

**Schema 0.58, keys 946-949 (all four taken):** `OverlayMember.peer_id` (946, an opaque id, so a re-read matches without
guessing); `OverlayService.header_on` (947), `link_on` (948), `restricted_on` (949). Without the last three a service guarded
only by a header, a link or an IP restriction would show as "no sign-in: public", which is false; they keep ADR-0113's public
line honest. If the OpenAPI document shows another kind, the build asks the director for a key rather than fold it into one.
Migrations 0335-0339: none expected (§7).

## 4. Trust rule for a certificate that renews

ADR-0103's exact pin fails on NetBird Cloud and on any ACME host: the certificate changes every few weeks and the pin would
stop every read each time. Three modes per host, chosen by a Steward:

- **Exact** (as ADR-0103): a self-hosted NetBird with a long-lived or private certificate. Type the last 16 hex of its SHA-256.
- **Public CA (Cloud and ACME):** the chain must verify to a root in a list **shipped in Fathom** (Mozilla's, never the host's own store), the leaf must name the entered host exactly, dates must be valid. A Steward confirms **a set of up to four issuing keys**, the last 16 hex of each key's SHA-256. The key is taken from the path webpki **verified** to a shipped root (the first intermediate's key, or the root's when the leaf was issued straight from it); a certificate the server merely appended is never looked at (director's round-2 probe: an appended certificate with the issuer's name and a confirmed key). If a path to a root exists under no confirmed key, another path is tried, and the read stops only when none is confirmed. The first read shows the issuing key and the issuer's name. A chain whose issuing key is **not in the set** stops every read, and the stop names the issuer and the key so it can be added. A renewal under any confirmed key passes.
  Why a set and not one key: Let's Encrypt has "four intermediates in active rotation" (YE1, YE2, YR1, YR2) and backups (YE3, YR3) that may start issuing "at any time, without warning", so one confirmed key would stop reads at random renewals (letsencrypt.org/certificates/, page last updated 11 Nov 2026, read 2026-12-26). The CA that signs `api.netbird.io` today: **not established** (recorded at build time if reachable).
- **Private CA: not built.** A self-hosted NetBird on a private CA uses **Exact** (a long-lived certificate). The set rule needs a CA's certificate to check signatures against, and Fathom has nowhere to hold one yet; it can be added with its own record.

Residual risk, said plainly: in Public CA mode a mis-issuing CA whose issuing key is in the set could be used by someone on the path
to read the (read-only) token. The token can read, not write, and is the narrowest NetBird offers (§6). Each key added widens
that by one CA key, so the dialog shows the set and a Steward removes a key as readily as adds one.

## 5. Where the reader may connect

ADR-0082 allows a read only to management ranges a Steward listed, and refuses loopback, link-local and the server's own
addresses. NetBird Cloud is public, so a new entry kind, **named public host** (a DNS name, Steward-only, off by default per
organisation, logged):

1. The reader resolves the name **once**, requires every address to be public (refusing private, loopback, link-local, CGNAT 100.64.0.0/10, multicast, unspecified and `169.254.169.254`; for IPv6, **only 2000::/3 is allowed**, minus 6to4 2002::/16, the IETF block 2001::/23 with Teredo, and the documentation ranges 2001:db8::/32 and 3fff::/20; IPv4-mapped addresses are unwrapped and judged as IPv4; IANA IPv6 special-purpose address registry), connects **to that address**, and uses the name for the handshake. It never connects to a name's second lookup, so a changed answer can't rebind it. A test makes the name's second lookup answer `127.0.0.1`, then `169.254.169.254`, and the connection still goes only to the first address.
2. Port 443, HTTPS only, no redirects, the fixed list of §2 only.
3. A self-hosted NetBird stays on the existing path: its management address inside a listed range.
4. A site reader (ADR-0089) runs the same job unchanged; a Cloud job runs where the Steward puts the host.

## 6. The token

An Auditor service user's token (§1), stored **in the vault only**: a login of kind `api`, ticked read-only, with a Fathom copy; the
user field is a label, the secret is the token. Opening it files `vault_read` with purpose `read`, as every read does. The
token is sent only after §4 has passed for that host, in the `Authorization` header, never in a URL, log, error, job record or
reading. A 401 or 403 is reported as "the token was refused" with no body. A token that can write (a role other than Auditor) is
detected only by NetBird's answer, which Fathom cannot see; the Read dialog states the role to choose and shows the dashboard
steps. The dialog never offers to make the token.

## 7. How a reading becomes suggestions

As every reading: compared **in the browser** against the open design and shown in the importer's review as **New, Match, Differ,
Gone**. A person ticks; Accept is one undo step; **Gone** (a group, policy, resource, service or member the design holds that NetBird no
longer lists) is never ticked for you. Nothing is accepted by the server on its own.

Matching, strongest first, the first that gives exactly one answer, else **Unmatched** (never guessed):

- **Peers to drawn devices:** the stored `peer_id` on a member; else the peer's VPN `ip` equal to an `OverlayMember` address on this network; else the peer's `hostname` equal (case-folded, whole name) to exactly one device's hostname. MAC, serial and location are **not** used and never leave the reader. An unmatched peer is listed with "add as a device" unticked.
- **Groups, policies, resources, services:** by name inside the network. Two with one name are both Unmatched and said so.
- A policy that names a group the design lacks creates that group in the same suggestion, unticked together.
- An `enabled: false` policy or router is shown as Differ against a design that has it on, never as Gone.

Storage for a host entry (name, mode, confirmed key, token reference, tick for routes) is checked at build time against the table
ADR-0103's reader entries use. If it fits, no migration; if not, one (0335).

## 8. The never-copy list, enforced and tested

Enforcement is in the reader's types (§3), not in a filter after the fact. Tests, at real length (CLAUDE.md rule 2):

1. **Canary response.** A recorded-shape response for every endpoint with each forbidden field set: a setup-key UUID, a 40-character `nbp_` and `nbx_` token, a 20-character service password, a PIN, a 40-character bearer header value, `custom_headers`, a public `connection_ip`, a serial number, a city, a MAC, a user id and e-mail. The serialized reading, the job record, the logs and the error strings must contain **none** of them.
2. **Every endpoint, every field:** a test (`each_endpoint_yields_only_the_fields_the_adr_lists_and_never_holds_a_secret`) feeds each endpoint every secret and unlisted field and asserts the projection yields exactly the listed set, so a new field forces a decision (as ADR-0113's field list does).
3. **Fail closed on an unknown field:** a response with new fields reads exactly as without them.
4. **Sign-in is a boolean:** a service with a password in `password_auth` yields `password_on = true` and nowhere holds the value.
5. **Bounds:** 4 MiB, 50 networks (the read has 150 s, about 110 calls under the 600 ms pause; one that runs short returns what it has and marks `networks` incomplete), redirect refused, non-public address refused (each listed class), rebind refused, wrong host name refused, Public CA with a changed issuing key refused, expired refused, id outside the allowed shape refused.
6. **Token:** never in a URL, log or error; a read without a pass in §4 sends nothing.
7. The server's gate and unsafe-character pass run over the reading (ADR-0103 §3.5), with a name like `root-pw-Summer2024` listed as the residual it already is.

## 9. Not here

- Writes of any kind, and any use of NetBird's own events or SSH.
- Whether a peer is connected or a policy is applied now (ADR-0113 §4); `last_seen` is never copied.
- Scheduled reads (ADR-0082 §4.6) and the Checks (step three, with their vendor pages).
- Resolving a resource's domain; a trace to one still needs a stated address.
