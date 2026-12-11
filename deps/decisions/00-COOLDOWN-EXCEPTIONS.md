# Cooldown exceptions — crate versions admitted before the window

`scripts/crate-cooldown.sh` refuses any crate version published less than seven days ago. That
window exists because the August 2026 crates.io attack's poisoned releases were **deleted 86 to
107 minutes after publication rather than yanked**, so no advisory database has anything to match
and every advisory-keyed scanner is defeated by construction (RUSTSEC-2026-0260, 2026-08-20).

**There is a real tension in that rule and pretending otherwise is how a gate gets switched off.**
Sometimes the young release is the *safer* one, because it carries a parser fix, and holding it
back trades a known hazard for an unproven one. A row here is how that trade gets made in the
open.

## The rules that keep this file from becoming an exemption list

WO-11 §5 step 0 declined to adopt `cargo vet` on a measurement: the median adopting project still
carries **131 manual exemptions**. An exemption list with no expiry becomes 131 exemptions. So:

1. **A row names a crate AND a version.** It cannot silently cover the next release.
2. **A row expires.** An expired row **fails the build** rather than lapsing quietly.
3. **A row dies when its reason does.** Once the version is old enough on its own, the script
   reports the row as no longer needed and fails until it is removed.
4. **Lowering `COOLDOWN_DAYS` globally to admit one crate is not an option.** This file exists so
   nobody has to.

Set the expiry to the day the version clears the window on its own, plus a small margin — never
months.

<!-- cooldown:exceptions -->

| crate | version | expires | why the young release is the safer one |
|---|---|---|---|
| `lettre` | `0.11.26` | 2026-12-17 | Eleven advisories reach 0.11.23 (read from the RustSec advisory database 2026-12-11). 0.11.24 fixes six (RUSTSEC-2026-0560 to -0565); RUSTSEC-2026-0665 to -0669 (dated 2026-12-09) are patched only in 0.11.26, so there is no older version that clears them. Two reach how Fathom uses it (`crates/fathom-server/src/mail/smtp.rs`): Fathom relies on lettre's dot-stuffing for the bytes it hands over (-0561, a bare CR or LF skipped it), and RUSTSEC-2026-0669 is SMTP command injection through a line break in a command argument, where the recipient address a person types reaches `RCPT TO`. The header-name fixes do not apply, because Fathom writes the message itself. Waiting means a week of known injection paths on every mail sent. Published Wed, 09 Dec 2026 14:09:51 GMT; clears the window on its own 2026-12-16. |
| `ecdsa` | `0.17.1` | 2026-12-17 | 0.17.0 was yanked on 2026-12-09 with the fix for RUSTSEC-2026-0662 (P-521 prehash conversion); 0.17.0 is the only non-pre-release 0.17, so there is nothing older to pin back to, and the yank fails `cargo-deny` on every PR. Fathom signs ES256 with P-256 only, which the bug never reaches: the case for admitting it early is that the alternative is red gates, not a hazard here. 0.17.1's CHANGELOG adds only that fix, an MSRV of 1.87 (below this toolchain's 1.94.1), and two small error fixes. Published Wed, 09 Dec 2026 20:37:04 GMT; clears the window on its own 2026-12-16. |

<!-- cooldown:end -->

**Retired rows** (rows that have done their job; this is the record the prose below refers to):
`hyper` 1.11.1, admitted 2026-09-03 for four HTTP/1 parser fixes, cleared the seven-day window on
its own on 2026-09-04 and the gate reported the row stale that day. Removed the same day, as rule
3 requires. The row's full reasoning is in this file's history at `3ca19b9`.
`webpki-roots` 1.0.10, admitted for RUSTSEC-2026-0381 (the emSign ECC Root CA - G3 removal),
cleared the window on its own on 2026-10-26 and the gate reported the row stale that day. Removed
the same day. The row's full reasoning is in this file's history at `9a55417`.
`rustls-webpki` 0.103.16, admitted for RUSTSEC-2026-0382 (paths through the distrusted emSign
intermediates), cleared the window on its own on 2026-10-27 and the gate reported the row stale that
day. Removed the same day. The row's full reasoning is in this file's history at `efdca34`.
`crypto-bigint` 0.7.9, admitted for RUSTSEC-2026-0387 and the 2026-10-25 yank of 0.7.0 to 0.7.8,
cleared the window on its own and the gate reported the row stale on 2026-11-02. Removed the same
day. The row's full reasoning is in this file's history at `e7a788c`.

## What was NOT excepted, on the same day, and why

Two other young versions arrived in the same resolution and both were **pinned back instead**,
which is the preferred route:

| crate | young version | pinned to | why no exception |
|---|---|---|---|
| `mio` | 1.2.3, one day old | **1.2.2** (2026-07-13) | 1.2.3 is Wine support, a Unix-domain-socket re-registration fix under `poll(2)`, and a BSD waker change. Nothing security-relevant, and nothing touching the Linux `epoll` path this server runs on. Revisit once 1.2.3 is a week old. |
| `smallvec` | 1.16.0, two days old | **1.15.2** (2026-06-28) | No security content identified, and a `SmallVec` is not on any parsing path here. Nothing is lost by waiting. |

The difference between these two and `hyper` is the whole content of this file: an exception is
for when *waiting* is the riskier choice, not for when waiting is inconvenient.
