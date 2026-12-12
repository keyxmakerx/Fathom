# `rustls-pki-types` — recorded 2026-12-11, for the device reader's Proxmox reads

| | |
|---|---|
| **Job** | The certificate, key and server-name types rustls takes (ADR-0103) |
| **Version** | `1.15.1`, the version the server's lock holds (`deps/decisions/00-CLOSURE-SERVER.md`) |
| **Publisher** | rustls project (`https://github.com/rustls/pki-types`) |
| **Licence** | `MIT OR Apache-2.0` |
| **Ships or tooling** | **Ships, in the reader's image only**, under `rustls` |
| **`build.rs`** | No |
| **Proc macros** | None |

Arrives only because of `rustls` (`rustls.md` here). **Waiting on Key Maker**, Sign-offs card d57
(packages tick), with `rustls`; in the server's closure the owner approved on 2026-10-26.
