# `rustls` — recorded 2026-12-11

| | |
|---|---|
| **Job** | TLS for the reader's one HTTPS call: a monitoring system's API, Zabbix first (`src/source.rs`; ADR-0089 §9.3 and §9.4; sign-off research-discovery-status, #56 and #58) |
| **Version** | `=0.23.46`, `default-features = false`, features `ring`, `std`, `tls12`. Not `logging` (so no `log`), not `aws-lc-rs`, not `prefer-post-quantum`. The same version the server already carries |
| **Publisher** | rustls project, by repository URL (`https://github.com/rustls/rustls`) |
| **Licence** | `Apache-2.0 OR ISC OR MIT` |
| **Ships or tooling** | **Ships**, in the reader's image only |
| **What it brings** | `rustls-pki-types` 1.15.1, `rustls-webpki` 0.103.16 (the server's versions, pinned in this lock with `cargo update --precise`), and `ring`, `subtle`, `zeroize`, `untrusted`, already here under `russh` |

## Why this, and why in the reader

ADR-0089 §9.3: "A reader calls it, never the server". The reader is the part of Fathom an operator
switches on to reach a management network, on its own network and gate; the server reaching an
address a Steward typed would let one organisation aim the shared server inside the hosting
network. Zabbix's API is HTTPS, so the reader needs TLS. This is the server's own record for the
same crate (`deps/decisions/rustls.md` at the root) applied to a second lockfile, not a new choice
of TLS library. The HTTP/1.1 framing on top is Fathom's (`crates/fathom-http1`), shared with the
server's outside-vault client rather than written twice.

Certificates are checked against `webpki-roots` plus a CA the Steward pastes on the source, and the
name the source's certificate must carry (or its address). There is no switch that skips
verification.

## Approval

Approved for the reader by the owner, Key Maker, on 2026-12-11: Sign-offs card
`discovery-status-build` ("reader packages", pick A), and in project chat, "Yes but run by
director for security". Security-checked by the director the same day, passed:
`/mnt/project-files/briefs/security-checks/reader-rustls-2026-12-11.md`. The server's copy was approved on 2026-10-26 (r34-vault-crates,
r34-vault-crates24).

## Second use: Proxmox over its API (ADR-0103, sign-off d57)

The same pin, provider and features reach a Proxmox node (`src/proxmox.rs`), but not through
`webpki-roots`: a custom verifier accepts exactly the certificate a person confirmed and checks the
handshake signature with rustls's own `verify_tls12_signature` and `verify_tls13_signature`.
Nothing is trusted there because a CA signed it. Approval: Sign-offs card d57 (packages tick),
part of batch 3, which Key Maker approved on 2026-12-13; `deny.toml` allows `ring` under
`rustls` and `rustls-webpki` for both uses. The HTTP/1.1 framing is the same shared
`crates/fathom-http1`, read over a kept-alive connection (`fathom_http1::parse`).

## Advisories

Every advisory RustSec lists against rustls is patched below this pin (RUSTSEC-2024-0336,
2024-0399, 2026-0285, 2026-0346 to 0349), per the server's record of 2026-10-26. `cargo audit` and
`cargo deny` over this lockfile run in `scripts/gate-reader.sh`; their result on the day is in the
pull request, not here, because it goes stale.
