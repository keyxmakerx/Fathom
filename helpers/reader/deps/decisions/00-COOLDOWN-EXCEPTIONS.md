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
| `ecdsa` | `0.17.1` | 2026-12-17 | 0.17.0 was yanked on 2026-12-09 with the fix for RUSTSEC-2026-0662 and has no older non-pre-release to pin back to; `p521` 0.14.1 (next row) requires it. Published Wed, 09 Dec 2026 20:37:04 GMT; clears the window on its own 2026-12-16. |
| `p521` | `0.14.1` | 2026-12-18 | RUSTSEC-2026-0662 (dated 2026-12-09, read 2026-12-11): signing a prehash of 66 bytes or more with a P-521 key could leak the key. The reader accepts ECDSA login keys (`src/ssh.rs`), so a person's P-521 key can be here. Its signing path, `ssh-key` 0.7.0-rc.11's `Signer` impl, calls `try_sign` on the message, the ordinary path the advisory says is safe (source read 2026-12-11), so no key is known to be exposed; 0.14.0 is also yanked, so pinning back is not possible. Published Thu, 10 Dec 2026 00:52:04 GMT; clears the window on its own 2026-12-17. |

<!-- cooldown:end -->
