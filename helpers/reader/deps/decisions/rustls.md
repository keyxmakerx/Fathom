# `rustls` — recorded 2026-12-11, for the device reader's Proxmox reads

| | |
|---|---|
| **Job** | TLS to a Proxmox node's API (ADR-0103, sign-off d57), with the node's certificate pinned by a person: a custom verifier accepts exactly the confirmed certificate and checks the handshake signature with rustls's own `verify_tls12_signature`/`verify_tls13_signature` (`src/proxmox.rs`) |
| **Version** | `=0.23.46`, `default-features = false`, features `ring`, `std`, `tls12`. The version and provider the server already ships (`deps/decisions/rustls.md`, approved 2026-10-26); no `logging`, no `aws-lc-rs`, no `webpki-roots` (nothing here is trusted because a CA signed it) |
| **Publisher** | rustls project (`https://github.com/rustls/rustls`) |
| **Licence** | `Apache-2.0 OR ISC OR MIT` |
| **Ships or tooling** | **Ships, in the reader's image only** |
| **`build.rs`** | Yes; on a stable compiler it only sets a nightly cfg (read 2026-10-26, the server's record) |
| **Proc macros** | None |

## Why this and not a hand-written client

A TLS client is not something to write by hand. The reader already holds `ring` (under russh), so
rustls on ring adds three packages to its lock: `rustls`, `rustls-pki-types` and `rustls-webpki`,
at the versions the server's lock holds. The HTTP/1.1 framing over it is Fathom's own
(`crates/fathom-http1`, shared with the server's outside-vault client).

## Approval

**Waiting on Key Maker**, Sign-offs card d57 (packages tick, pre-ticked): the reader's own approval
of this crate, and `ring` allowed under `rustls` and `rustls-webpki` as well as `russh`
(`deny.toml`). Approved for the server on 2026-10-26 (r34-vault-crates, r34-vault-crates24).

## Advisories

Checked 2026-12-11 with `cargo audit` and `cargo deny check` over this lockfile (results in the
PR). The server's record lists RUSTSEC-2024-0336, 2024-0399, 2026-0285 and 2026-0346 to 0349 as
patched below 0.23.46.
