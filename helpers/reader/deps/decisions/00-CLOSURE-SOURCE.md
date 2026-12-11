# The reader's HTTPS closure: what `rustls` and `webpki-roots` bring

> **Written 2026-12-11** for sign-off research-discovery-status (#56, #58), which needs the reader
> to call Zabbix's API over HTTPS (ADR-0089 §9.3). Each direct crate has its own record
> (`rustls.md`, `webpki-roots.md`).

**Not approved yet.** The marker below says `UNAPPROVED`, so it admits nothing and
`scripts/gate-reader.sh`'s gate-zero step fails on these two crates until the owner ticks "reader
packages" on Sign-offs card `discovery-status-build`. The approver is then written into the
marker; a session may write this document, only the owner's tick turns it into a gate entry.

What the two direct crates add to the reader's lock, beyond what is already here under `russh`
(`ring` 0.17.14, `untrusted` 0.9.0, `subtle`, `zeroize`): two packages, both at the versions the
server's lock already carries and the owner approved there on 2026-10-26
(`deps/decisions/00-CLOSURE-SERVER.md`). Neither has a build script or a proc macro. Pinned down
from the newest with `cargo update --precise`, so the two lockfiles agree.

<!-- gate-zero:closure approved-by="UNAPPROVED" date="2026-12-11" -->

| crate | version | licence | direct | build.rs | proc-macro | repository |
|---|---|---|---|---|---|---|
| `rustls-pki-types` | `1.15.1` | MIT OR Apache-2.0 | transitive | no | no | https://github.com/rustls/pki-types |
| `rustls-webpki` | `0.103.16` | ISC | transitive | no | no | https://github.com/rustls/webpki |

<!-- gate-zero:end -->
