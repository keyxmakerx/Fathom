# Cooldown exceptions for the reader's lockfile

`scripts/gate-reader.sh` runs `scripts/crate-cooldown.sh` against this helper's own `Cargo.lock`
and reads its exceptions from this file. The rules are the server's, in
`deps/decisions/00-COOLDOWN-EXCEPTIONS.md`, and are not repeated here: a row names a crate and a
version, it expires, and it must be removed as soon as the version clears the seven-day window on
its own (the gate fails until it is).

<!-- cooldown:exceptions -->

| crate | version | expires | why the young release is the safer one |
|---|---|---|---|
| `serde_json` | `1.0.157` | 2026-12-15 | RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659 (all dated 2026-12-06, read from the RustSec advisory database 2026-12-09) are fixed only in 1.0.156 and 1.0.157. RUSTSEC-2026-0650 is a stack overflow when parsing a `Value` from untrusted input: a crafted `"$serde_json::private::RawValue"` key bypasses the 128-level nesting limit. `answer()` in `helpers/reader/src/lib.rs` does exactly that, `serde_json::from_slice::<Value>` on every request the socket carries, and a stack overflow aborts the process rather than refusing the request. Waiting a week means a week of a known way to crash the helper from its socket. Published Mon, 07 Dec 2026 03:08:16 GMT; clears the window on its own 2026-12-14. |
| `ecdsa` | `0.17.1` | 2026-12-17 | 0.17.0 was yanked, and RUSTSEC-2026-0662 (dated 2026-12-09, read from `rustsec/advisory-db` 2026-12-11) says `ecdsa` 0.17.0 under `p521` 0.14.0 can leak a P-521 private key through deterministic prehash signing. The fix is 0.17.1, which `p521` 0.14.1 requires. `cargo deny` fails the reader on the yank and the advisory alike. Reached only through `russh` and `ssh-key`, the reader's SSH. Published Wed, 09 Dec 2026 20:37:03 GMT; clears the window on its own 2026-12-16. |
| `p521` | `0.14.1` | 2026-12-18 | 0.14.0 was yanked; RUSTSEC-2026-0662 (dated 2026-12-09, read from `rustsec/advisory-db` 2026-12-11) is patched from 0.14.1. Same reason as the `ecdsa` row: the reader's SSH (`russh`, `ssh-key`) brings it, and the only versions the advisory database calls fixed are these. Published Thu, 10 Dec 2026 00:52:03 GMT; clears the window on its own 2026-12-17. |

<!-- cooldown:end -->
