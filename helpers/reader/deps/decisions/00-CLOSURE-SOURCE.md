# The reader's HTTPS closure: what `rustls` and `webpki-roots` bring

> **Written 2026-12-11** for sign-off research-discovery-status (#56, #58), which needs the reader
> to call Zabbix's API over HTTPS (ADR-0089 §9.3). Each direct crate has its own record
> (`rustls.md`, `webpki-roots.md`).

**Approved by the owner, Key Maker, on 2026-12-11**: Sign-offs card `discovery-status-build`,
"reader packages" pick A, and in project chat the same day, "Yes but run by director for
security". The director's security check passed (no advisory affects either version, neither is
yanked, both published by rustls maintainers; crates.io API and RustSec advisory-db at `9af89d8`,
read 2026-12-11): `/mnt/project-files/briefs/security-checks/reader-rustls-2026-12-11.md`.

What the two direct crates add to the reader's lock, beyond what is already here under `russh`
(`ring` 0.17.14, `untrusted` 0.9.0, `subtle`, `zeroize`): two packages, both at the versions the
server's lock already carries and the owner approved there on 2026-10-26
(`deps/decisions/00-CLOSURE-SERVER.md`). Neither has a build script or a proc macro. Pinned down
from the newest with `cargo update --precise`, so the two lockfiles agree.

<!-- gate-zero:closure approved-by="the owner" date="2026-12-11" -->

| crate | version | licence | direct | build.rs | proc-macro | repository |
|---|---|---|---|---|---|---|
| `rustls-pki-types` | `1.15.1` | MIT OR Apache-2.0 | transitive | no | no | https://github.com/rustls/pki-types |
| `rustls-webpki` | `0.103.16` | ISC | transitive | no | no | https://github.com/rustls/webpki |

<!-- gate-zero:end -->
