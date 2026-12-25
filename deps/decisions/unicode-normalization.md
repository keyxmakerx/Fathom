# `unicode-normalization`, recorded 2026-12-25

**Approval:** the project's director, 2026-12-25, as a direct dependency pinned at the version already
locked. ADR-0032 §5 makes approving a crate an owner act, so this stands subject to the owner's
acceptance of ADR-0111.

| | |
|---|---|
| **Job** | Unicode NFKC, for the one form a supplier's name, a PO number and a slip number are compared in (ADR-0111 decision 1.5) |
| **Version** | `=0.1.25`, pinned, `default-features = false` |
| **Publisher** | unicode-rs, by repository URL (`https://github.com/unicode-rs/unicode-normalization`, from the crate's `Cargo.toml`). A repository URL does not prove who holds the publish token |
| **Licence** | MIT OR Apache-2.0, from the crate's `Cargo.toml` |
| **Ships or tooling** | **Ships.** Linked into `fathom-server`, named by `src/purchases.rs` only |
| **`build.rs`** | None (`build = false` in its `Cargo.toml`) |
| **Proc macros** | None among its dependencies (`tinyvec`) |
| **Net new packages in `Cargo.lock`** | **None.** It and `tinyvec` were already there under `stringprep`, through the PostgreSQL driver, and are listed in `00-CLOSURE-SERVER.md`. The lock file gains one dependency edge |
| **Determinism** | A table lookup over the input; no clock, no RNG. A later version with newer Unicode tables could give a new form for a character assigned since, so stored hashes of such a character would not match |

## Why not first-party

NFKC is Unicode's tables and ordering rules. Writing them again would be a large thing to get
wrong for no gain.

## Audit status

The director read crates.io on 2026-12-25: 0.1.25 was published 2025-10-30, is not yanked, and is MIT OR
Apache-2.0. RustSec and OSV could not be reached from where this was built, so nobody has looked its
advisories up by hand. CI's `osv-gate` and `cargo-deny` are that check. If either flags it, compare ASCII
case, letters and digits only and correct ADR-0111 decision 1.5.
