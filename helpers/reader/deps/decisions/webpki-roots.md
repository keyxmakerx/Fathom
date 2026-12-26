# `webpki-roots` — recorded 2026-12-11

| | |
|---|---|
| **Job** | Mozilla's root certificates, compiled in, so the reader's HTTPS to a monitoring system (`src/source.rs`) does not trust whatever CA bundle its image happens to hold |
| **Version** | `=1.0.12` (2026-12-26; `1.0.10` before it). 1.0.12 drops eight roots Mozilla removed; the server's version is moved by its own change |
| **Publisher** | rustls project, by repository URL (`https://github.com/rustls/webpki-roots`) |
| **Licence** | `CDLA-Permissive-2.0` (the certificate data), allowed by name for this crate only in `deny.toml`, as in the workspace's (sign-off card r34-vault-crates24, 2026-10-26) |
| **Ships or tooling** | **Ships**, in the reader's image only. Data, no `build.rs`, no proc macros |

Most monitoring systems on a management network carry a private CA; the Steward pastes it on the
source and it is trusted beside these, for that source only.

## Approval

Approved for the reader by the owner, Key Maker, on 2026-12-11, with `rustls`: Sign-offs card
`discovery-status-build` ("reader packages", pick A), and in project chat, "Yes but run by
director for security". Security-checked by the director the same day, passed:
`/mnt/project-files/briefs/security-checks/reader-rustls-2026-12-11.md`.
