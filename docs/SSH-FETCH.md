# SCP / SFTP firmware delivery (opt-in add-on)

Off by default. Sign-off 2026-12-21, option B: a separate container, built after firmware windows (ADR-0045, migration 0307). The https link stays the normal way; this is for devices that fetch by `scp` or `sftp`.

## What it is

An OpenSSH server in its own container (`deploy/ssh-fetch/`, compose profile `ssh-fetch`). It serves one staged image, read-only, to throwaway accounts, from the addresses a maintenance names, while that maintenance's firmware window is open.

- It has **no database, no key, and no login to Fathom**. Fathom writes a *grant file* into a shared `ssh-spool` volume; the sidecar's root helper turns it into two accounts. Fathom reads one file back, the host-key fingerprint, from `ssh-info`. **It does have a network path to Fathom:** it runs on the host's network (below), so it can reach whatever the host can, Fathom's own port included. It holds no key, session or password for Fathom or the database, so reaching a port gets it nothing to use; but the add-on is not network-isolated, and the host's firewall is the control that limits who can reach *it* and what *it* can reach.
- **Two accounts per grant.** An SFTP account (chrooted, `internal-sftp -R`) and an SCP account (not chrooted, forced to `scp -f -- <the one file>`). Password login is off everywhere except inside a per-account `Match User … Address <sources>` block, so a wrong source address is refused before any password is tried.
- **The password** is made by Fathom, shown once on the plan, and only its sha512-crypt hash goes to the spool file (mode 0600). It is never in the database, the sealed history, a design, a log line, or an AI reading; the server's tests scan for it.
- **What ends a grant:** four hours, the window's end, Done or call-off, **retiring the image**, or a Steward pressing **End now** on the plan: whichever is first. Fathom marks the row ended and removes the spool file; the sidecar then removes the accounts and kills their sessions, a download under way included (an SCP/SFTP download is cut off, unlike an https one that is already running). At most 10 live grants per window, counted under a lock, only grants still live counting; a Steward ends one to make room. If the spool file cannot be removed, Fathom logs it at error level and the grant ends at its own expiry.
- **What the helper trusts:** nothing in the spool. A spool file is copied with `dd iflag=nofollow,nonblock` under a time limit and read from the copy, so a FIFO, symlink or directory put there cannot hang or redirect it. What a grant is allowed until is fixed at admission and kept in the helper's own root-owned state; a later change to the spool file can only shorten it, never extend it. Ranges follow the server's limits: no wider than /16 (IPv4) or /48 (IPv6), no IPv4-mapped range. At most 5 connections per account, the newest dropped.
- **A restart** removes every account the helper made and rebuilds each live grant from the spool, so `docker restart` does not strand grants. The password still works, because only its hash was ever in the spool.
- **Sealed on the chain:** `firmware_ssh_grant_issued` (grant id, names, addresses, times, never the password) and `firmware_ssh_grant_ended` (a Steward ending one; a window ending them is the window's own entry). **Downloads over scp/sftp are not on the chain**: the add-on has no way to reach it. They are in the add-on's own log (`docker compose logs ssh-fetch`: sshd's `Accepted password for …` and the helper's `fathom-ssh: result=… protocol=… source=…` line), which a Steward cannot read from Fathom. Only the https link's downloads are sealed.
- The spool file is treated as hostile input by the root helper: exactly eight `key=value` lines, each checked against a fixed pattern before it reaches a command, a path or a config file. A file that fails any check is refused whole and logged.

## Turning it on

1. Set `FATHOM_SSH_FETCH_HOST` in `.env` to the name or address **a device** reaches this host by. Optional: `FATHOM_SSH_FETCH_PORT` (1024 to 65535, default 2222; passed to both the server and the add-on, which refuses to start on anything else). Fathom's own `FATHOM_SSH_FETCH_SPOOL` and `FATHOM_SSH_FETCH_INFO` are set by `compose.yaml` from that.
2. `docker compose --profile ssh-fetch up -d`.
3. Open the host's firewall for that port **from the devices only**. The add-on's own source check is a second line, not the first.

The plan panel then shows **SCP / SFTP** under the one-time link. Without the profile, or without the host set, the control is not shown and the server answers `404` to a grant request.

### Host networking is required

The sidecar runs with `network_mode: host`, as root, with all capabilities dropped except `DAC_READ_SEARCH` (read the spool and images), `SETUID` and `SETGID` (sshd drops to the account), `SYS_CHROOT` (the SFTP chroot) and `KILL` (end sessions). CI runs its tests with exactly those. Behind Docker's userland proxy every login appears to come from the bridge, so the addresses a maintenance lists could never match and every login would be refused. If you cannot use host networking, turn the userland proxy off (`"userland-proxy": false` in `daemon.json`) and publish the port; test that a login from a listed address works and one from another does not before relying on it.

### The host key

The sidecar makes an ed25519 host key on first start, in the `ssh-hostkey` volume, and writes its SHA-256 fingerprint where Fathom can show it. The plan shows it, so it can be compared at the device's first-connection prompt. Losing the volume only means devices see a new fingerprint.

## Which protocol does the device speak?

**Unknown until tested, for every platform.** Newer OpenSSH `scp` uses SFTP underneath; older clients speak the legacy scp protocol. For no platform could I establish from vendor documentation which one its client speaks (searched 2026-12-21; `/mnt/project-files/firmware-windows/scp-package-check-2026-12-21.md`). The one hard fact found is Cisco's own document 220371: IOS XE's SCP *server* is legacy-only, which concerns a device serving, not fetching. That is why each grant has both accounts, and why the sidecar logs which account a login used: the log line `fathom-ssh: result=… protocol=…` is the measurement. Test on the real device before the day.

## The pinned parts

`debian:trixie-slim` by digest, with `openssh-server` and `openssh-client` at `1:10.0p1-7+deb13u4`, as cleared in the package check of 2026-12-21. `scripts/gate-ssh-fetch.sh` fails CI if the Dockerfile's digest differs from `deploy/ssh-fetch/BASE_IMAGE_DIGEST.txt`, the version moves, there is a second `FROM`, or **any of the six files that decide what the container does has changed from its SHA-256 in `deploy/ssh-fetch/PINNED.sha256`** (the Dockerfile, `sshd_config`, `fathom-grants.sh`, `entrypoint.sh`, `lib.sh` and the digest record): a duplicated option or an extra stage cannot slip past a check for the good line. A change on purpose is re-pinned with `scripts/gate-ssh-fetch.sh --repin` and said so in the pull request. Readable checks remain for the same intent, so a re-pin that drops one still fails: base Debian trixie-slim, and these config lines: `GSSAPIAuthentication no`, `Compression no`, `PermitTunnel no`, `DisableForwarding yes`, `PasswordAuthentication no`, `Subsystem sftp internal-sftp -R`. `scripts/tests/gate-ssh-fetch-test.sh` proves each of those makes it fail. The CI job `ssh-fetch` builds the image and runs `deploy/ssh-fetch/test/inside.sh` inside it, as root, with a real sshd and the capabilities above: hostile spool files (and a FIFO, symlink or directory in their place), the wrong source, read-only transfers, a transfer killed halfway, expiry and what happens when the spool file is overwritten, a restart, the connection cap for SFTP and SCP, forged log lines, and no password in the logs. The tests make their password hash with perl's `crypt`, so the image carries no openssl.

To move a pin on purpose, change the Dockerfile and the record together and say so in the pull request.

## What it does not do

It does not log in to a device; the device logs in to it. It does not serve a second image, write anything, or give a shell. It does not make the https link unnecessary.
