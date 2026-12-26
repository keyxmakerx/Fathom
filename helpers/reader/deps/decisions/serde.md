# `serde` — recorded 2026-12-26, for the device reader's NetBird reads (ADR-0114)

| | |
|---|---|
| **Job** | The `DeserializeSeed`, `Visitor` and `IgnoredAny` traits the reader's projection parser implements: an answer from NetBird is parsed **through** a list of the fields Fathom keeps, so a password, PIN, header value or setup key that shares an object with a kept field is skipped by the parser and never becomes a value in memory (ADR-0114 §8.2, the director's round-2 check) |
| **Version** | `=1.0.228`, the version already in the reader's lock under `serde_json` |
| **Publisher** | serde-rs, by repository URL (`https://github.com/serde-rs/serde`); the publisher caveat applies |
| **Licence** | `MIT OR Apache-2.0` |
| **Ships or tooling** | **Ships, in the reader's image only** (it already did, under `serde_json`) |
| **`build.rs`** | Yes, the version probe it has always had |
| **Proc macros** | **None used**: `default-features = false, features = ["std"]`, no `derive`, so `serde_derive`, `syn` and `quote` do not join the build |

A new **direct** edge on a package that was already in the reader's closure (`00-CLOSURE.md`): no
package is added to `Cargo.lock`. Fathom's own server keeps its own JSON parser and never takes this
crate. **Waiting on Key Maker**: the owner's tick for this record; the director asked to be told.
