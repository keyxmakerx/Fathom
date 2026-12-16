# Cooldown exceptions for the reader's lockfile

`scripts/gate-reader.sh` runs `scripts/crate-cooldown.sh` against this helper's own `Cargo.lock`
and reads its exceptions from this file. The rules are the server's, in
`deps/decisions/00-COOLDOWN-EXCEPTIONS.md`, and are not repeated here: a row names a crate and a
version, it expires, and it must be removed as soon as the version clears the seven-day window on
its own (the gate fails until it is).

<!-- cooldown:exceptions -->

| crate | version | expires | why the young release is the safer one |
|---|---|---|---|
| `p521` | `0.14.1` | 2026-12-18 | 0.14.0 was yanked; RUSTSEC-2026-0662 (dated 2026-12-09, read from `rustsec/advisory-db` 2026-12-11) is patched from 0.14.1. Same reason as the `ecdsa` row: the reader's SSH (`russh`, `ssh-key`) brings it, and the only versions the advisory database calls fixed are these. Published Thu, 10 Dec 2026 00:52:03 GMT; clears the window on its own 2026-12-17. |

<!-- cooldown:end -->
