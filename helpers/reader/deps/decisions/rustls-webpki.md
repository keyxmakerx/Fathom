# `rustls-webpki` — recorded 2026-12-11, for the device reader's Proxmox reads

| | |
|---|---|
| **Job** | Parses the node's certificate so rustls can check the handshake signature against its public key (ADR-0103, a pinned certificate, no chain building). **Also, since 2026-12-26, a direct edge** (`default-features = false`, `ring`, `alloc`, `std`): the NetBird reader builds the chain itself with `EndEntityCert::verify_for_usage` to the shipped roots, so it can take the issuing key from the **verified path** and not from any certificate the server happened to send (ADR-0114 §4, the director's round-2 check) |
| **Version** | `0.103.16`, the version the server's lock holds (`deps/decisions/00-CLOSURE-SERVER.md`) |
| **Publisher** | rustls project (`https://github.com/rustls/webpki`) |
| **Licence** | `ISC` |
| **Ships or tooling** | **Ships, in the reader's image only**, under `rustls` |
| **`build.rs`** | No |
| **Proc macros** | None |

Arrives only because of `rustls` (`rustls.md` here). **Waiting on Key Maker**, Sign-offs card d57
(packages tick), with `rustls`; in the server's closure the owner approved on 2026-10-26.
