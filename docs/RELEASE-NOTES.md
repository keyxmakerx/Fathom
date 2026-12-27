# Release notes

## v0.1.0-beta.1 (draft, 2026-12-22)

**Not tagged yet.** The tag waits for BIG-IP HA pairs (#540) to merge and for the owner to walk a release candidate. This page is a draft of what the notes will say; re-check it against `docs/STATE.md` on the day.

### What is in it

What exists is listed, feature by feature, in `docs/STATE.md`. In short: one typed graph with several views over it (diagram, rack, inventory, ports, IP plan); paste a config and Fathom reads it (Junos SRX and EX, EdgeOS, OPNsense, F5 BIG-IP) with the redaction gate running in the browser first; Checks that say "that's not how this works"; path trace and "It's down" troubleshooting; maintenance plans and firmware windows; the password vault (parts one to four); live multi-user editing; AI that proposes and a person accepts, over the `/mcp` connector, including notes on work orders.

### Known gaps

- **PDFs are marked "Not checked".** Text inside a PDF a person attaches is not run through the credential check. This was approved for the beta (#502).
- **EdgeOS paste (#179)** is still being checked: how `show configuration commands` quotes a value with a space, a `'` or a `\` is not yet established.
- **F5 BIG-IP was built from synthetic samples.** No real BIG-IP configuration could be shared, so it has not been read against a real device's output.
- **The 17 Checks rules** in `corpus/rules/` still say `reviewed_by: "pending: Key Maker"`. The owner reads and dates them after the release candidate.
- **Not in this release:** SCP/SFTP firmware delivery and the in-app AI (ADR-0109 is accepted, not built).

### Upgrading

- **Add any Zabbix source again (migration 0312).** A monitoring source listed before this build never worked: its login could not be a real vault login, so it could never open its token. The upgrade marks every such source removed, and a Steward adds the source again (Steward › Device reading › Monitoring sources). Sources are now sealed against edits made outside Fathom, and listing one needs a login you hold yourself.

Back up the keys and the database first, and look inside both (`docs/OPERATING.md`, "Pinning a host to one build", step 2). An install whose compose file is older than `vault.key` must update its compose file: see "What to check after an upgrade". Migrations run forward only on start; going back means restoring a backup.

### Pinning a host to this build

In `.env`, beside `compose.yaml`:

```sh
FATHOM_TAG=sha-<the 40-hex commit the release names>
```

or `FATHOM_TAG=v0.1.0-beta.1` once the tag exists, with the digest lines from the release run's summary. Without `FATHOM_TAG` a host follows `latest`, which moves with every merge to `main`. Check with `docker compose config | grep 'fathom-server:'`. The full steps are in `docs/OPERATING.md`.
