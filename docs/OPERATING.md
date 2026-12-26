# Operating Fathom

This is the operator's register ADR-0043 §9 requires: what you must know about the master key
before you run this in production. Plain, second person. Every command below exists in the tree;
where one does not exist yet, this says so rather than inventing it.

Sources: `docs/decisions/adr-0043-the-master-key-is-a-file-and-the-vault-takes-two-secrets.md`,
`docs/PHASE-2-STORAGE-DESIGN.md` §11–§13, `crates/fathom-server/src/{config.rs,keyprovider.rs,keys.rs,main.rs}`,
`compose.yaml` (its inline `configs` carry the key-generation and database init scripts).

## The key file

Two 32-byte root keys, not one. **The master key** (`FATHOM_MASTER_KEY`, default
`file:///var/lib/fathom/keys/master.key`) wraps the per-tenant and per-design keys that protect
design content. **The chain key** (`FATHOM_CHAIN_KEY`, default
`file:///var/lib/fathom/keys/chain.key`) is a separate root the per-design audit chains are sealed
under. They are deliberately different keys, checked at startup to make sure nobody has pointed
both settings at the same file (`KeyError::RootsIdentical`).

On a `file://` source with nothing at the path, the server generates 32 bytes from the OS CSPRNG
and writes them at mode `0400`, owned by whoever the process runs as
(`crates/fathom-server/src/keyprovider.rs::create_file`). This only happens for `file://`; a
`command://` key is the operator's program's to create, and `env://` has nothing to create.

Three providers, one interface (ADR-0043 §3):

- **`file:///path`** — the default, and right for a self-hosted or air-gapped deployment with no
  outside key service to call.
- **`command:///path/to/prog`** — Fathom runs the program and reads the key from its standard
  output. Right when you have AWS KMS, Vault, or another key service: the SDK lives in your
  wrapper, never in Fathom's own dependencies.
- **`env://NAME`** — supported, and discouraged in that order, per OWASP's guidance against keys in
  environment variables. Use it only if nothing else fits.

**Permissions.** The server refuses a `file://` key that anyone but its owner can read: the check
is on the group and other bits, so `0400` and `0600` both pass and `0440` or wider is refused with
the mode named in the error (`KeyError::TooPermissive`).

**If it is lost:** on a `file://` source, a missing file at the next start is silently regenerated
— it is 32 fresh random bytes, not a restore of the old ones. The new key's id will not match the
one stamped in the database at first use, so the server refuses to start rather than serve anything
under the wrong key (see Restore, below). There is no other copy inside Fathom. **Your data is
unrecoverable without the original key file.**

## Keys from your own secrets manager

By default the `db` container generates every key into the `keys` volume at first start
(`compose.yaml`, the `db_start` config), and the volume is where they live. If your organisation
keeps keys in a secrets manager instead, point the four key settings somewhere else. The server
then reads them from there and never creates one.

| Setting | Read by | Default |
|---|---|---|
| `FATHOM_MASTER_KEY` | `server`, `backup` | `file:///var/lib/fathom/keys/master.key` |
| `FATHOM_CHAIN_KEY` | `server`, `backup` | `file:///var/lib/fathom/keys/chain.key` |
| `FATHOM_VAULT_KEY` | `server`, `backup` | `file:///var/lib/fathom/keys/vault.key` |
| `FATHOM_BACKUP_KEY` | `backup`, `backup-keys` | `file:///var/lib/fathom/keys/backup.key` |

Set them in the `environment:` of each service named, in your compose file. Each key is 32 raw
bytes or 64 hex characters, with at most one trailing newline. The master, chain and vault keys
must all be different; the server refuses to start if any two are the same.

**A file your secrets manager puts on the host.** Mount it into the container and name it with
`file://`. Compose `secrets:` work, with one catch, seen with Docker Compose v5.6.1 on
2026-10-31: outside Swarm, Compose ignores a secret's `uid`, `gid` and `mode` (it warns, and
bind-mounts the host file as it is). The server runs as uid 65532 and refuses a key file that its
group or anyone else can read, so the file on the host must be owned by 65532 and mode `0400` or
`0600`:

```yaml
# beside services:, at the top level
secrets:
  fathom_master:
    file: /etc/fathom/master.key   # chown 65532:65532, chmod 0400, on the host

# in the server service (and backup)
    secrets:
      - source: fathom_master
        target: master.key          # appears at /run/secrets/master.key
    environment:
      FATHOM_MASTER_KEY: "file:///run/secrets/master.key"
```

**A program that fetches the key.** `command:///path/to/program` runs it at startup and reads the
key from its standard output (`crates/fathom-server/src/keyprovider.rs`). It is run directly, with
no shell, as uid 65532, with the container's environment and nothing on standard input. It has 10
seconds, and anything over 4096 bytes of output is refused. The server image is distroless, with no
shell and no tools, so the program must be a single static executable you mount in. This is how
a cloud key service or Vault fits: their client lives in your program, not in Fathom.

`env://NAME` also works, and is discouraged for the reason given under "The key file" above.

**What changes when you do this.**

- The `db` container still generates its files in the `keys` volume. Keys you have moved elsewhere
  are just never read from there. The three database passwords stay in the volume; they can only
  be read from a file (`FATHOM_DB_PASSWORD_FILE`, `FATHOM_MIGRATE_DB_PASSWORD_FILE`).
- **The keys file no longer covers them.** `backup-keys` seals the files in a folder (the `keys`
  volume unless you pass `--keys-dir`), not the keys the settings above point at. Either mount your
  key files into one folder under the names `master.key`, `chain.key`, `backup.key` and
  `vault.key` and pass that folder with `--keys-dir`, or treat your secrets manager as the backup
  of those keys and keep its own recovery in order. The Backups screen says when the keys file
  does not match the running keys.
- **Moving an install that already has data:** the keys in your secrets manager must be the same
  32 bytes as the ones in the volume now. A different key does not match the one stamped in the
  database, and the server refuses to start. Copy them out of the volume first
  (`docker compose exec -T db cat /var/lib/fathom/keys/master.key > master.key`, and the same for
  the others), store them, then switch.

## Backups

**Never put the key volume and a database backup in the same archive.** In a compose deployment the
`keys` volume holds `master.key`, `chain.key`, `backup.key`, `vault.key` (the password vault, below) and — generated at first
start since 2026-09-19 by `compose.yaml` (the `db` container's start since 2026-10-31) — the passwords for all three database roles. Anyone holding that volume and a database dump (or
replica, or `SELECT`-capable credential) has both the ciphertext and everything needed to unwrap
it. A backup routine that tars every volume, which is the ordinary self-hosted habit, would put
both halves in one file.

So a Fathom backup is **two files, kept in different places** (ADR-0070):

- a **data file** (`.fdata`): the database dump and the staged firmware, sealed under `backup.key`.
  Make it as often as you like; nightly is the plan.
- a **keys file** (`.fkeys`): every file in the key volume, sealed under a **recovery phrase** that
  is printed once and never stored. Make it at install, and again whenever a key changes.

Neither opens anything without the other, and the keys file needs its phrase too. The credential
vault (ADR-0042), once built, needs nothing extra: its rows are in the dump, Mode A passwords stay
sealed by each person's own passphrase, and `vault.key` (Mode B) joins the keys file by itself.
A keys file made before `vault.key` existed does not hold it, so make a new one when the vault
arrives: until then the Backups screen and the banner say the vault key is not in it.

**Compose: it runs by itself.** Since 2026-10-25 the stack has a `backup` service (the postgres
image, for `pg_dump` and `pg_restore`, with the server binary added). Every night at 02:00 UTC it
writes a data file into the `backups` volume and keeps the newest 14; every Sunday it then restores
the newest into a throwaway database and drops it again. Admin › Settings › Backups shows what it
last did, and the console's banner says when a backup or a restore test failed, when none has been
made for two days, and when there is no keys file or the keys changed since it was made. On an
install older than this, `docker compose up -d` once generates `backup.key` and starts the service.

| `.env` | Default | |
|---|---|---|
| `FATHOM_BACKUP_AT` | `02:00` | UTC, `HH:MM` |
| `FATHOM_BACKUP_KEEP` | `14` | data files kept in the volume |
| `FATHOM_BACKUP_TEST_DAY` | `7` | ISO weekday of the restore test, 1 is Monday |

The one step it cannot do for you is the keys file, because its phrase has to reach a person:

```sh
# Once, and again whenever the banner says the keys file is out of date.
# The phrase is printed on the terminal; the keys file goes to standard output.
docker compose run --rm -T backup-keys > fathom-keys-$(date +%F).fkeys

# Now, rather than tonight:
docker compose exec backup backup-loop.sh once
docker compose exec backup backup-loop.sh test

# Take a data file off the host (or use the off-site copy below):
docker compose cp backup:/var/lib/fathom/backups/fathom-<stamp>.fdata .

# Prove a backup opens, without writing anything (asks for the phrase):
docker compose run --rm -v "$PWD":/work:ro --entrypoint fathom-server backup \
  restore /work/fathom-<stamp>.fdata --keys /work/fathom-keys-<date>.fkeys --check
```

A data file kept only on the host it backs up is not yet a backup. Copy it off, or turn on the
off-site copy.

**Off-site copy to S3-compatible storage.** The `offsite` profile adds `backup-offsite`, a pinned
rclone container that copies the data files to a bucket every day at 03:00 UTC (AWS S3, Backblaze
B2, Wasabi, Cloudflare R2, MinIO and the like). Only data files go; the keys file never does, since
a bucket holding both would be the one archive this section forbids. It uses `rclone copy`, never
`sync`, so pruning on the host never deletes anything in the bucket: give the bucket a lifecycle
rule for how long to keep them, and object lock if your provider offers it, so that whoever takes
the host cannot also delete its backups. Use a key that can only write to that one bucket. In
`.env`:

```sh
FATHOM_OFFSITE_BUCKET=my-fathom-backups
FATHOM_OFFSITE_PREFIX=fathom               # folder in the bucket, default fathom
FATHOM_OFFSITE_PROVIDER=Other              # rclone's s3 provider: AWS, Cloudflare, Minio, Wasabi, ...
FATHOM_OFFSITE_ENDPOINT=https://s3.example.com   # empty for AWS
FATHOM_OFFSITE_REGION=
FATHOM_OFFSITE_ACCESS_KEY_ID=...
FATHOM_OFFSITE_SECRET_ACCESS_KEY=...
FATHOM_OFFSITE_AT=03:00
```

then `docker compose --profile offsite up -d`, and `docker compose --profile offsite run --rm
backup-offsite once` to copy now. The Backups screen shows the last copy, and the banner says when
one fails. rclone reads the remote from `RCLONE_CONFIG_<NAME>_<OPTION>` variables, so no config
file exists; `copy --immutable` refuses to overwrite a copy that differs instead of replacing it
(rclone v1.75.2, `docs/content/docs.md`, sections "Config file" and "--immutable", read on GitHub
2026-10-25).

**Dump as `fathom_bootstrap`, not as `fathom`.** Until 2026-10-25 this page said `-U fathom`, and
that never worked on a real install: 43 tables are `FORCE ROW LEVEL SECURITY`, so their owner is
filtered too, and `pg_dump` (which turns row security off and refuses to dump a filtered table)
stops with *"query would be affected by row-level security policy for table "account_keys""*.
Checked against this schema on PostgreSQL 16, 2026-10-25. The service connects as the bootstrap
role with its password from the key volume. By hand, inside the `db` container, it connects over
the local socket, which initdb sets to `trust` when it is given no `--auth` (PostgreSQL 16's initdb,
checked the same day; the postgres image's entrypoint only appends a `host` rule):

```sh
docker compose exec -T db pg_dump -U fathom_bootstrap -d fathom -Fc \
  | docker compose run --rm -T --no-deps server backup > fathom-$(date +%F).fdata
```

**From source**, with the server's environment set:

```sh
fathom-server keys-file > fathom-keys-$(date +%F).fkeys
pg_dump -h 127.0.0.1 -U <a superuser> -d fathom -Fc | fathom-server backup > fathom-$(date +%F).fdata
fathom-server restore fathom-$(date +%F).fdata --keys fathom-keys-<date>.fkeys --check
```

`backup` takes `--firmware DIR` (default: `FATHOM_FIRMWARE_DIR`), and `keys-file` takes
`--keys-dir DIR` (default `/var/lib/fathom/keys`). `FATHOM_BACKUP_KEY` names the backup key in the
same three shapes as the master key, default `file:///var/lib/fathom/keys/backup.key`.

Put the keys file and its phrase somewhere the data files are not, before you put a single design
in Fathom, and run `restore --check` on a real backup. A backup you have not opened is a guess.

**By hand**, as before, if you would rather not use the commands: tar the key volume on its own to
storage the database backups do not share, and `pg_dump -Fc` separately.

```sh
docker run --rm -v fathom_keys:/keys -v "$PWD":/out alpine \
  tar czf /out/keys-$(date +%F).tar.gz -C /keys .
docker compose exec db pg_dump -U fathom_bootstrap -d fathom -Fc -f /tmp/fathom.dump
docker compose cp db:/tmp/fathom.dump ./fathom-$(date +%F).dump
```

## The password vault

ADR-0071. Logins people store are sealed in their own browsers before they are sent; the server
keeps ciphertext it cannot open. What that means for you:

- **Back up the whole database.** The vault is its own schema, `vault`, next to `public`. The
  `pg_dump` commands above copy every schema; a dump limited with `--schema=public` loses every
  stored login.
- **The master key does not open the vault.** Losing `master.key` loses the server's own
  encryption; restoring it does not give anyone a stored password. Nothing you hold on the host
  does.
- **The recovery sheet belongs to the organisation's admins, not to you.** It is printed from
  Steward › Passwords, held by every new login, and each use is written to the organisation's
  history and listed for every admin. Advise admins to keep it on paper, away from the server.
- **A person who loses both their Emergency Kit and their passphrase** loses only their own copy:
  logins also held by a colleague or the sheet are shared to them again once they set up afresh.

### Logins Fathom itself can use, and `vault.key` (part two)

A login's owner can let Fathom use it, so that Auto-populate can sign in to the device. Fathom then
keeps a second copy, sealed by the server under a key derived from **`vault.key`**, a root key file
of its own beside `master.key` and `chain.key` (`FATHOM_VAULT_KEY`, default
`file:///var/lib/fathom/keys/vault.key`; the `db` container's start makes it; a server started
without one does not make it, and logins Fathom can use and outside vaults stay off). The server refuses to start (exit code 10) if it is the same key as either
of the other two.

- **This copy is readable by the server.** It protects a stolen database or backup, not a
  compromised server: anyone who can read files as the `fathom` user, or the running process's
  memory, can open it. The owner is told so word for word and signs that they read it; when the
  login is shared with anyone else, a second admin signs too before Fathom uses it.
- **Back `vault.key` up with the other key files, never beside the database.** A database backup
  and `vault.key` together open every login Fathom can use.
- **Losing `vault.key` loses only Fathom's copies.** The people who hold each login still hold it,
  and any of them can hand Fathom a fresh copy. A restore with the wrong `vault.key` is named, not
  reported as corruption: each copy records the id of the key it was sealed under, and the server
  logs its own key's id at startup.
- **Every opening is on the record.** Each time Fathom opens a copy it writes a `vault_read` entry
  to the organisation's history first, then opens it, and only for a device the login is marked as
  used on, for someone who may draw in that design. Turning it off empties the copy at once; a
  backup taken while it was on still holds it, which the screen says too.

### Breach checks (part three)

Checks are off until an organisation's admin turns them on under Steward › Passwords, and the
policy has three levels, most specific first: one login marked critical (always checked, re-checked
weekly, a breached password refused), a kind of login (device login, SNMP, Wi-Fi, API key, other),
and the organisation (on or off, daily, weekly, every 30 or 90 days, warn or refuse). Each change
of policy, and each critical mark, is on the organisation's history.

**A refusal is the browser's, not the server's.** The server never sees a password, so it cannot
check one; the browser that saves a password refuses a breached one where the policy says so, and
records what it found. The server keeps only, per login and epoch, "found" or "not found" and when.
If the list cannot be reached, a save goes ahead and the login reads "Not checked yet".

The browser's Content-Security-Policy allows exactly one origin besides Fathom's own for this,
`https://api.pwnedpasswords.com`, in `connect-src`.

The check sends the first 5 hex characters of a password's SHA-1 to the Have I Been Pwned range
API, with padding, from the browser that holds the password; the password and the rest of its hash
never leave it. The HIBP API v3 page (read 2026-10-25) says "There is no rate limit on the Pwned
Passwords API" and asks only for a user agent and no use meant to limit availability. Fathom paces
itself anyway, so one organisation never looks like abuse from your address:

- at most 10 prefixes a second from one browser, 4 at a time;
- de-duplicated by prefix, so 100,000 passwords need at most 100,000 of the 1,048,576 prefixes,
  usually far fewer requests;
- batches of 500, oldest-checked first, resumed at the next unlock (checks run after an unlock, for
  the logins that person holds whose check is due);
- a full pass of 100,000 passwords is about three hours of unlocked time, spread over the week.

A browser must be able to reach `api.pwnedpasswords.com` for checks to run; behind a proxy that
blocks it, the Passwords pages say "Not checked yet" and nothing else changes. The request carries
`Add-Padding: true`, which a browser sends only after a CORS preflight; HIBP's page says CORS
"accepts all origins" on its non-authenticated APIs, but whether the range API answers that
preflight could not be established from the build machine (it cannot reach the API). The drive
answers it with a stand-in. If real browsers show "Not checked yet" for everything, that is the
first thing to look at.

### Fathom's own AI (ADR-0109)

Off by default; nothing is saved until an admin saves it on Admin › AI. Fathom calls the model for two things:
the connection test (Admin › AI › Test connection: one fixed line, no design text) and **a person's question about
a design** (command palette: Ask AI about this design). A question sends the provider the design's reading
and the question, and nothing else. By default that is the *layout* tier, the plainest level, and it is more than names and links: hostnames,
models, platforms, OS and firmware versions, why a device is held back from a firmware, ports and cables, folder names
and labels, maintenance plan titles, windows, stages and step wording, "It's down" issue titles, and spares with their
bins and levels. A Steward may also let it read the **addresses** tier or the **notes** tier for the organisation (Steward AI rules > What Fathom's own AI reads), within the most any connection may see there; the notes tier includes documents (runbooks, device pages) in full, and the addresses tier includes MAC addresses but not the organisation's IP plan; lowering the most any connection may see removes a chosen tier for good (raising it later does not bring it back, and the trim is on the chain); each choice is on the organisation chain with who made it and which tier, applies from the next question (nothing is kept between questions), and each question carries the tiers its sheet showed: if a Steward changed them while a sheet was open, nothing is sent and the person is told to look again. Without them it never holds IP addresses or free-text notes. At no tier does it hold passwords Fathom recognises, captured output, files, serial numbers or
street addresses, and every text in it passes the redaction gate's strict check first. It needs the organisation's AI
setting on with that person among those allowed (the same people who may make connector keys), the person's own right
to read the design, and the design not marked never-to-a-model or in a folder kept from AI. The model has no tools and
its answer is shown as plain text, with invisible and direction-changing characters removed. A question is refused,
and not sent, if it looks like it holds a password or a key, or names one closely; the check is the one every AI
reading already passes and it does not catch everything (a short plain word as a password can pass), so people are told
not to paste one. Answers can be wrong, and text in a design can steer an answer: anyone who can edit a design can word
it so.

- **`FATHOM_AI_HOSTS`**: comma-separated host names (no scheme, port or path; port 443 is used) of
  OpenAI-compatible servers, a self-hosted one included, that an admin may pick. Unset offers none. A hosted
  provider (Anthropic, OpenAI, Google Gemini) needs no entry: its address is fixed in the code. A server of your own
  goes behind a TLS proxy; plain HTTP is never used for any provider. Mistral is not offered until its retention
  and training are established.
- The settings are one site setting, `ai`, sealed under the site settings key like the mail settings. The
  first save applies at once. Every later change, a removal too, waits 24 hours, and any admin can cancel it
  meanwhile (Admin › AI lists it, in words and never with the key). It also needs another admin's signature
  when one can give it: an admin who did not ask for the requester's seat and whose seat the requester did not
  ask for. Where there is none (one admin, or an admin and the seats they asked for), it applies after the 24
  hours on the requester's signature alone, as the mail settings do. The key is never shown again; Remove on
  Admin › AI takes the whole setup away.
- **`FATHOM_AI_CA`**: a PEM file of certificates trusted beside Mozilla's roots, for a self-hosted server behind a
  private CA. There is no switch that skips verification. A call waits at most 120 seconds and reads at most 1 MiB of
  answer. TLS 1.3, and 1.2 with ECDHE and an AEAD suite only, are offered.
- **`FATHOM_AI_PERSON_DAILY_ASKS`** (default 20) and **`FATHOM_AI_ORG_DAILY_ASKS`** (default 200): the most questions one
  person, and one organisation, may put to Fathom's own AI in a day (UTC). Each question sent is on the organisation chain
  twice (`in_app_ai_asked`: *attempted* before it is sent, then its outcome and the tokens counted), never with the
  question, the answer or the key. A send that fails (the provider is down, or the person's connection drops after the
  question was reserved) is **not refunded**: the question stays counted against all three caps, and a dropped
  connection after the reservation leaves only the *attempted* entry, with no outcome and no tokens.
- **`FATHOM_API_KEY_DAILY`** (default 20000, at most 20000) and **`FATHOM_API_ORG_DAILY`** (default 100000): the most
  requests one API key, one person's API keys together, and one organisation's API keys together, may make at `/api/v1` in a day (UTC), counted in the
  database (`ai_key_use.api_requests`) so a restart does not reset them and several server processes share them. The
  API is off until the operator turns it on (Admin › AI, the API switch) **and** a Steward turns it on for the
  organisation; neither follows the AI switches. See `docs/API.md`.
- **`FATHOM_AI_DAILY_CALLS`**: the most calls to the provider in a day (UTC), for the whole server; 1 to 100000,
  unset is 100. Connection tests **and people's questions** both count against it, and a question is reserved against it
  in the same transaction as the person's and the organisation's caps, so one refused at any of them counts nowhere. A call
  past it is refused and says so. Connection tests are on the site chain (provider, host, model, who asked, the tokens
  counted); questions are on the organisation chain as above; neither holds the prompt, the answer or the key.
- **Where it connects.** A hosted provider is reached only when every address its name resolves to is public. A
  host you listed in `FATHOM_AI_HOSTS` is refused at connect if any address is loopback, link-local (cloud metadata
  such as 169.254.169.254 and 169.254.170.2), multicast or reserved; a private network address is allowed, because
  that is where a self-hosted server lives. Redirects are never followed. The key goes in one header and nowhere else.
- **To stop it at once**, turn AI off on Admin › AI ("AI on this server"); that stops this too.

### Outside vaults (part four)

A member can connect their own Vaultwarden, Delinea Secret Server or Passbolt, so Fathom reads logins from
one collection (one folder) in it. The server makes the requests, over HTTPS, to the address the
member types; your firewall must let the server reach it.

- **`FATHOM_OUTSIDE_VAULT_HOSTS`**: comma-separated host names. When set, members may connect
  vaults at these hosts only. **A vault on your own network must be listed here**: unset, the
  server reaches a vault only at a public address, and refuses a host that resolves to this
  machine, a private network (10/8, 172.16/12, 192.168/16, 100.64/10, fc00::/7), a link-local
  address or any other the internet does not route. That stops a member making the server call
  the services beside it. A listed host is reached wherever it resolves. Secret Server is four
  requests: a sign-in (`/oauth2/token`), its folders, its secrets, and one secret when Fathom
  uses it.
- **`FATHOM_OUTSIDE_VAULT_CA`**: a PEM file of certificates to trust beside Mozilla's roots, for a
  vault behind a private CA. The server refuses to start (exit code 10) if the file holds none.
  There is no setting that skips certificate checks.
- The API key and the organisation key, or Secret Server's account name and password, are sealed
  under `vault.key`, like Fathom's own copies: readable by the server, so the same backup rules
  apply. Disconnecting empties them; the key or password still works in the vault until someone
  changes it there.
- **Passbolt is optional.** It needs OpenPGP, which runs in a second container:
  `docker compose --profile passbolt up -d` starts `passbolt-helper` beside the server. It has no
  network, a read-only filesystem and no capabilities, and answers only on a Unix socket in the
  `passbolt-socket` volume, which the server mounts read-only and finds through
  `FATHOM_PASSBOLT_HELPER` (set in `compose.yaml`). Without the profile the helper does not run and
  Passbolt reads "Not on this server". It holds no key: Fathom's Passbolt key is sealed under
  `vault.key` like the others and sent to the helper for each step. Its packages are not in the
  server's lockfile; they have their own records and gate (`helpers/passbolt/`,
  `scripts/gate-passbolt-helper.sh`), and two advisories in them are ignored for the reason in
  ADR-0071 26. Each Passbolt read is a handful of requests (`/auth/verify.json`, the sign-in, then
  `/users/me.json`, metadata keys, folders and resources) and one secret when Fathom uses it.
  Fathom asks the person to confirm Passbolt's server key fingerprint at setup; get it from
  Passbolt's administrator, not from the same screen. An account with multi-factor sign-in cannot
  be used.
- **This is the only place the server's binary carries C**: rustls's `ring` provider (ADR-0032 C7's
  one exception, `deps/decisions/ring.md`). Building from source needs a C compiler; the published
  image's build stage has one.

### Termix (ADR-0078)

**`FATHOM_TERMIX_URL`** names one Termix (the self-hosted SSH manager), as an origin:
`https://termix.example.lan`, or `http://localhost:8080` for one on the same machine. A path, a user
name or anything else is refused at startup (exit code 2, like any malformed setting). Set, a device
with a management address gets "Open in Termix", and that one origin is added to the client's
`connect-src`. Unset, nothing changes.

- **The server never calls Termix.** People's browsers do, with their own Termix API keys, which a
  Termix admin makes (Termix › Users › API keys) and which never reach Fathom's server. So the
  browsers must reach Termix; the server need not.
- If Termix's operator set `CORS_ALLOWED_ORIGINS`, Fathom's own address must be in that list, or
  browsers are refused. Unset, Termix allows any origin.
- Fathom adds hosts to Termix with no user name and no password (`authType` none: Termix asks at
  connect time unless the person picks one of Termix's credentials on the host), tagged `fathom`: one device in the
  folder `Fathom`, or many from Inventory › Devices (Send to Termix) in `Fathom / <design>`. Credentials are Termix's to keep.
- Tested against Termix 26.10.6 in CI (`termix` job). Older Termix releases are not tested.
- **Who may use it.** Each person uses their own Termix key, so each sees what their Termix user
  can. Leaving `FATHOM_TERMIX_URL` unset turns it off for the whole deployment. Inside an
  organisation a steward turns it off for everyone (Organisation › People, the Termix box) or for one
  person (their page); each change is on the organisation's history as `termix_access_set`. That
  hides Termix in Fathom and stops the server giving out its address; it does not stop someone who
  knows the address opening Termix themselves. To take Termix from a person, revoke their key in Termix.

### Shipping the trail to a log server (sign-off d49)

A Steward can have every entry of their organisation's trail sent to their own log server, over
syslog on TLS (RFC 5425, port 6514) or as JSON over HTTPS. The server makes the connection, so
it is off until you list where it may go.

- **`FATHOM_LOG_SHIPPING_HOSTS`**: comma-separated entries, each `host` or
  `ORGANISATION_ID=host` (a name or IPv4 address, no port or path; an IPv6 literal is refused,
  use a name). **A bare `host` is offered to every organisation on this server**, so on a
  server several customers share, bind each log server to its organisation. Unset, no
  organisation can turn shipping on and nothing is sent. A listed host is reached where it
  resolves, private networks included, but never at a loopback, link-local (169.254.0.0/16, the
  cloud metadata address among it), multicast or reserved address, whoever answers its DNS: if
  any address it resolves to is one of those, nothing is sent (the floor device reading keeps).
  A host taken off the list is not reached again, even by an organisation that already ships to
  it.
- **`FATHOM_LOG_SHIPPING_MAX_AGE_DAYS`** (default 7) and **`FATHOM_LOG_SHIPPING_MAX_ENTRIES`**
  (default 100000 per organisation): while a log server is down, entries wait, sealed, and are
  sent in order when it answers, each cut down to the level chosen at the time it is sent. Past
  either bound the oldest are dropped and counted on the Steward's page. When a Steward points
  shipping at another host or turns it off, the log server that is left is still sent what was
  waiting for it, ending with a `log_shipping_set` entry whose `shipping` says `moved` or `off`;
  what it has not taken after 24 hours (or the maximum age, if shorter) is dropped and counted.
  Alert on that entry, and on silence: a changed port or certificate on the same host, or a host
  taken off the list, also stops entries arriving, and no last entry says so.
- The log server's certificate is **pinned**, not checked against a CA: the Steward fetches it,
  compares the fingerprint with the server's own, and accepts it. A renewed certificate stops
  shipping until a Steward accepts the new one; entries wait meanwhile. Fathom presents no client
  certificate, so a receiver that requires one (RFC 5425 §5.3 lets it) will refuse it.
- HTTPS takes a bearer token from a vault login of the kind API that the Steward holds
  themselves. No copy of it is kept: for each batch the sender opens Fathom's own copy of the
  login, under **vault.key** like every login Fathom uses, as the Steward who chose it, who must
  still be a Steward and hold the login, and files a vault read each time. A backup with
  chain.key but without vault.key does not open it. Turned off or deleted in the vault, the
  token is not used again and entries wait, with the reason on the Steward's page.
- Only one server sends at a time (an advisory lock), like the access log shipper.

### Device reading (ADR-0082)

**`FATHOM_DEVICE_READ`** is `off` unless set to `on`; anything else is refused at startup (exit
code 2). On, the server talks to the reader over the Unix socket **`FATHOM_DEVICE_READER`**
(default `/run/fathom-reader/reader.sock`, which must be absolute). The reader is its own image
(`ghcr.io/keyxmakerx/fathom-reader`) and compose profile:

```sh
FATHOM_DEVICE_READ=on docker compose --profile reader up -d
```

- **The server never opens a connection to a device.** Only the reader does, from its own network
  (`reader` in `compose.yaml`), and the server reaches it only through the socket, which the
  server's container mounts read-only.
- **On here is not on everywhere.** Each organisation's Steward turns reading on for that
  organisation and lists the management ranges a read may reach (Steward › Device reading). A
  range is /8 or narrower for IPv4 and /32 or narrower for IPv6; loopback, link-local, multicast,
  reserved and unspecified addresses are refused whatever is listed. Each change is on the
  organisation's history as `device_read_set`.
- **A login set for a range** serves anyone with Draw on a design, for a device drawn there with an
  address in that range. It is refused where the same address is drawn in a design they cannot read, and
  the answer is the one a range with no login gives. Someone who already knows the range has a login
  can still infer that much from being refused.
  - **Naming an address counts as drawing it.** A device's, an interface's, a guest's, a pool or overlay
    member's, and one a config names, such as a gateway or a DNS server. Where this refuses someone who
    should read the device, mark the login on that device.
  - **A drawn range counts for every address in it**, however long: a DHCP range, a NAT pool's, an
    overlay network's. So one very large range drawn in a design withholds range logins inside it from
    everyone who cannot read that design. An interface's prefix counts for its own address only.
  - **A design that cannot be read counts as holding the address.** Range logins are then refused to
    everyone who cannot read that design until it is repaired or deleted. A login marked on the device
    still works.
  - **Words are not searched.** An address in a name, a note, a link or a captured config is not found.
    Only fields that hold an address or a range count.
  - **The server's log names the design** each time one withholds a range login.
  - **After the upgrade that brings migration 0309, every design is indexed again**, a few at a time as
    people who can read it search. Until then, someone who cannot read more than 64 designs still waiting
    is refused every range login.
  - A database that ran 0308 from the unmerged branch of PR #538 before 22 December 2026 will not start
    on this version, because the file changed. Recreate it.
- Admin › Settings › Device reading shows whether this server reads and whether its reader is
  answering. It cannot change either: change the variable and restart.
- This part carries the switches and the socket only. The reader answers a ping and nothing else
  until SNMPv3 and SSH reads arrive in the parts after it.

### Monitoring sources and sweeps (sign-off research-discovery-status)

The organisation's Steward (a Steward at the organisation's root, not of one folder) may list a
**monitoring source** (Zabbix 7.0 or later) under Steward › Device reading, and **sweep** a range for
SNMPv3 agents. Both need device reading on, and both stay inside the listed ranges. Each design's Found
list, the source it reads and its Read now are that Steward's too; anyone who can read a design sees its
up or down dots.

- **Only the reader talks to Zabbix.** The server never opens a connection to an address a Steward typed:
  the reader does, over HTTPS (rustls, with the Mozilla roots from `webpki-roots`, or a private
  authority's PEM the Steward pastes), and sends Zabbix two fixed calls with named fields:
  `apiinfo.version` (without the token) and `host.get`, after `hostgroup.get` when a design names host
  groups. Each string Zabbix answers passes the redaction gate's detector before it is kept.
- **The token is a vault login.** Make an API token in Zabbix for a user that can only read, add it to
  the vault as an API login, tick "This is a read-only account" and copy it for Fathom. Each read opens it
  for that one job and files `vault_read`.
- **Give that user as little as Zabbix allows.** From Zabbix's 7.0 source, read 2026-12-11
  (`github.com/zabbix/zabbix`, branch `release/7.0`): `host.get` and `hostgroup.get` need user type
  *User* (`ACCESS_RULES` in `ui/include/classes/api/services/CHostGeneral.php` and `CHostGroup.php`);
  `apiinfo.version` needs no login (`CAPIInfo.php`); a user who is not a Super admin sees only hosts in
  groups its user groups may read (`CHost.php`, the permission join; `PERM_READ` is 2 in
  `ui/include/defines.inc.php`); and a role can limit the API to a list of methods (`api.mode`
  `ZBX_ROLE_RULE_API_MODE_ALLOW`, `CRole.php`). So: a role of type User whose API access is an allow list
  of `host.get`, `hostgroup.get` and `apiinfo.version`, and a user group with Read on the host groups the
  designs need. Branch `release/6.0` has no `Authorization: Bearer` and no `selectHostGroups`, so Fathom
  refuses a Zabbix older than 7.0.
- **Status is never stored.** An open design asks for its source's up or down every three minutes while
  the page is in view; the server holds the answer in memory for two minutes for everyone on that design,
  then forgets it. Each read that reaches Zabbix files `vault_read`. Nothing alerts.
- **A sweep sends no login.** It sends SNMPv3's discovery message (RFC 3414 §4), at most 256 addresses, a
  /24 or narrower inside one listed range, twenty a second, and waits three seconds for answers. What
  answers joins the approval list as any first contact does; nothing is read from it until a Steward
  approves it. Each sweep is on the organisation's history as `device_read_swept`, each source added or
  removed as `device_read_source_set`.
- **Not a port scan.** Fathom never runs nmap or probes ports. A device that answers none of SNMPv3,
  LLDP, the ARP and MAC tables and the monitor stays unfound.

### Termix's add-ons, and the way without each (ADR-0080)

Fathom uses four of Termix's add-ons when they are there, and one switch of its own. Each works
alone. When an add-on is off, Fathom hides only the button that needs it and says so in one line;
every step of a plan still has its plain way beside it, so nobody needs Termix, or any add-on, to
finish a plan. Fathom asks Termix which add-ons are on (`GET /plugins`, with the person's key) when
a page opens. A Termix admin turns one on in Termix; through Termix's API it is
`PATCH /plugins/<id>` with `{"enabled": true}`, which the CI `termix` job does against Termix
26.10.6. The ids below are the ones Termix answers.

**Secret Sources** (`secret-sources`). For: a device whose login came from an outside vault
(Vaultwarden, ADR-0071 part four) goes to Termix with its password as a reference,
`bw://<item id>/password`, never the password. Termix fetches the password itself at connect time,
and only if Termix's operator connected Secret Sources to a vault that can see that item. Turn on:
in Termix, then connect it to your vault there. Without it: the host goes to Termix with no
password and Fathom says so; the person uses the vault login in Fathom as before (shown and copied).
A login held only in Fathom's own vault never goes to Termix, with or without it.

**Snippets** (`snippets`). For: in a plan, Send the steps to Termix as snippets makes one snippet per step that
carries commands, in the folder `Fathom / <plan name>`, which the person runs in Termix on the
terminal they opened. Fathom never runs these. Without it: each command block has Copy.

**Automations** (`automations`). For: Start the maintenance puts the plan's devices that Termix has into a
maintenance window, with `Fathom: <plan name>` as the reason and the plan's window as its length
(an hour when the plan has none, at most Termix's 10080 minutes); Record takes them out again, but
only where the window's one reason is still the plan's. A host someone else owns in Termix is
skipped and counted, and so is one already in maintenance. The person can untick it before Start
work. Without it: the plan always says "pause alerting for these devices in your own monitoring";
Fathom does not do it.

Up or down beside a plan's devices needs no add-on: it is Termix's own `GET /host/status`, read
when Do opens and on Refresh, never on a timer, and labelled as Termix's. Without Termix Fathom
shows nothing there (Fathom does not ping). The In Termix column in Inventory › Devices is the same:
Termix's host list, read on the visit and on Refresh, never stored in the design.

**Serial** (`serial`). For: a device's console port shows Open Termix and the console speed, if
recorded (Ports › the console port › Console speed). Termix's Serial tab is opened from Termix's
left rail and is not tied to a host, so Fathom cannot open it at the device; the person picks the
port and the speed there. In a browser it uses Web Serial (Chrome, Edge, Firefox 151 and newer;
`Termix-SSH/Plugin-Serial` 1.0.2, read 1 November 2026). Without it, and always beside it: the
lines for PuTTY (`putty.exe -serial COM3 -sercfg <speed>`, PuTTY manual §3.11), GNU screen
(`screen /dev/ttyUSB0 <speed>`, the screen manual, Window Types) and picocom
(`picocom -b <speed> /dev/ttyUSB0`, picocom(1)). Fathom does not guess a speed it has no record of.

**Fetch from Termix** (Fathom's switch, off by default; needs Snippets). For: a check step offers
Fetch from Termix beside its paste box. It runs the step's own command on the device, through
Termix, as the person's Termix user, only when they press it, and only if the command is on
Fathom's read-only list for the device's platform (`client/src/components/termix/readOnly.ts`:
Junos, IOS XE, NX-OS and EOS, `show` and a few like it, with the display filters each vendor
documents; anything else is refused in the browser before it is sent). Fathom makes a snippet in
`Fathom / checks` holding exactly that command, reads it back, runs it only if it is unchanged, and
deletes it afterwards. What comes back goes into the paste box, unkept: the redaction gate runs on
it when the person keeps it, as on any paste, and Fathom never acts on it (it does not mark the
step done, change the design, or send anything else to Termix). Turn on: a steward, in
Steward › People, the Fetch from Termix box; the change is on the organisation's history as
`termix_access_set`. A device needs its platform recorded (Firmware › Numbering, or a pasted
config) for the button to appear. Without it: the person runs the command themselves and pastes
what the device said.

## Restore

ADR-0043 §4's stamp is what tells a wrong-key restore from corruption. The configured master key's
id and the configured chain key's id are each checked against a row in `master_keys` and
`chain_master_keys` — on every startup, and for the master key again on the first key use in every
write transaction, so a key file swapped under a running server is caught at the next write
(`crates/fathom-server/src/keys.rs::register_master_key`, `register_chain_master_key`).

If they do not match, the server refuses to start (exit code 11) rather than let the mismatch
surface as an AEAD tag failure that reads like corruption. The exact text, from
`MasterKeyError::Display`:

> this database was encrypted under master key `<stored>`, the configured key is `<configured>`.
> Nothing has been read or written. This is a wrong-key error and not corruption: point the server
> at the key file that belongs with this database, or restore the database that belongs with this
> key. Retired master keys are kept forever precisely so that an older backup stays readable.

The chain key has the same check with its own wording, because the failure it prevents is worse: a
missing `chain.key` is also silently regenerated at startup, and without this check every design's
history would report *broken at entry 1* — an operator error rendered as a forged history. Its
text names that explicitly: *"This is a wrong-key error and NOT a forged history... a missing one
is recreated at startup, which is why this check exists."*

**From a data file and its keys file.** `restore` reads both labels first and names the wrong keys
file (exit code 11) before it asks for the phrase or decrypts anything:

```sh
fathom-server restore fathom-2026-10-25.fdata --keys fathom-keys-2026-10-25.fkeys --out restored
#   restored/data/database.dump   for pg_restore
#   restored/data/firmware/       the staged images
#   restored/keys/                the key volume's files, at compose's modes
```

The phrase is read from the terminal, or from `FATHOM_RECOVERY_PHRASE`.

First get the data file: from the `backups` volume if the host survived (`docker compose cp
backup:/var/lib/fathom/backups/<name> .`), otherwise from the bucket or wherever you copied it.

**Into a fresh compose deployment**, in this order. The order matters: `db`'s start generates any key
that is missing, and its first start sets the `fathom` role's password from the key volume, so the
old keys must be in place before anything starts.

```sh
# 1. The key volume, from restored/keys, at compose's owners and modes:
docker volume create fathom_keys
docker run --rm -v fathom_keys:/keys -v "$PWD/restored/keys":/in:ro alpine sh -c \
  'cp /in/* /keys/ && chown 65532:65532 /keys/*.key && chmod 0400 /keys/*.key \
   && chown 0:0 /keys/*.pw && chmod 0444 /keys/*.pw'

# 2. The database: start db alone, make the two roles the migrations made (as `fathom`, so it
#    can manage them later), then restore as the superuser.
docker compose up -d db
docker compose exec -T db psql -U fathom -d fathom \
  -c 'CREATE ROLE fathom_app NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS' \
  -c 'CREATE ROLE fathom_operator NOLOGIN NOINHERIT'
docker compose exec -T db pg_restore -U fathom_bootstrap -d fathom --exit-on-error \
  < restored/data/database.dump

# 3. Firmware, if there was any, then everything else:
docker run --rm -v fathom_firmware:/fw -v "$PWD/restored/data/firmware":/in:ro alpine \
  sh -c 'cp -a /in/. /fw/ && chown -R 65532:65532 /fw'
docker compose up -d
```

The roles in step 2 are the ones `migrations/0005_planes.sql` and `0006_runtime_role.sql` create;
a dump carries a database, not the cluster's roles. They are made as `fathom` because a
`CREATEROLE` role may only alter roles it administers (seen on PostgreSQL 16, 2026-10-25: made by the
superuser instead, the server could not set the login and refused to start), and the server
sets `fathom_app`'s login at every start.

**Restoring correctly** means the database dump and the key archive it was taken alongside travel
together, even though they must never be *stored* together. Restore the database, put the matching
`master.key` and `chain.key` at the paths (or providers) your configuration names, and start the
server. A mismatch tells you immediately which key or which database is the wrong one; it never
guesses.

## Rekey

**There is no `rekey` verb in the binary today.** `fathom-server`'s subcommands are `healthcheck
[--addr HOST:PORT]`, `recover-operator <address>` (break-glass, its own section below),
`console-placement --reset` (also below), and `backup`, `keys-file` and `restore` (Backups, above) (`crates/fathom-server/src/main.rs`). `reissue-bootstrap-token`
is kept as a deprecated alias for `recover-operator`: ADR-0055 decision 8 folded it in on
2026-09-21, and it takes an optional address, falling back to `FATHOM_OPERATOR_NOTICE_ADDRESS`.

ADR-0043 §9's operator text says to "run `fathom rekey`" if you suspect the host was compromised —
that command does not exist yet, under that name or any other, and nothing in this repository wires
one up.

What does exist, as library code only, not reachable from any CLI subcommand or HTTP route: two
distinct key operations defined in `crates/fathom-server/src/keys.rs`
(`KeyOperation::{Rewrap,Rotate}`, `rewrap_master_key`), built to the rule
`docs/PHASE-2-STORAGE-DESIGN.md` §12.6 sets out —

- **re-wrap** changes custody only: the data keys are unchanged, only their wrapping under the
  master key changes. It revokes nothing — anyone holding the old master key and a copy of the key
  rows from before the switch can still decrypt everything, including data written afterwards.
- **rotate** re-encrypts: new data key, new ciphertext. It is the only one of the two that revokes
  anything.

Neither is exposed as something you can run today. When one is built as an operator-facing command,
it should follow §12.6's rule verbatim: the two operations must never share a verb, and no
configuration flag may accept "rotate" as a synonym for "re-wrap."

## The operator notice address and the quorum

`FATHOM_OPERATOR_NOTICE_ADDRESS` has no default (`crates/fathom-server/src/config.rs`). It is read
at every start but used only at the first: it is the address the first operator's account is
created against, and it is recorded once into `site_install`, where no role can update it
afterwards. Set it before your first start — a compose deployment refuses to come up at all without
it — because a deployment bootstrapped against a guessed address has an operator nobody can reach,
with no way to correct it short of destroying the database.

**`FATHOM_SINGLE_OPERATOR` is retired** (ADR-0055 decision 3). It used to remove the second
signature a settings change needed, for a deployment with genuinely one operator, and keep the
delay standing in its place. The server now refuses to start at all if it is set — naming the
variable and the decision, exit code 2 — rather than run with a switch that no longer does
anything: a control somebody believes is in force and is not is worse than a refusal. The quorum
today is `min(2, live independent operators)`, counted off the operator register at every act, not
declared anywhere: a sole operator's own request stands alone and applies after the 24-hour delay,
the same rule §3.5 already gave stewards, finally ported. Two operators is the standing
expectation, not a requirement — a sole operator is a supported, working shape, and the server
never blocks work over it. It says so, twice, at every start with one live operator: a warning
naming the count and quoting GitHub's own advice on the risk of one owner, and — separately —
that recovery by mail is unavailable until SMTP is set in the console (and `FATHOM_PUBLIC_URL` in
`.env`, see "Mail"), so the only recovery until then is `fathom-server recover-operator`. Neither line is decoration; read them off a real start,
not off this page.

## Mail

Fathom mails (ADR-0085, ADR-0106): a **password reset**, to an account whose sign-in is an email
address and which has an authenticator app, when someone asks on the sign-in page; an **invitation
link**, when a Steward ticks *Email them the link* while adding someone; **work and order notices**,
as each person chooses under Your account › Mail; and **security notices** (a sign-in from a new
place, an AI key stopped, a changed notice address, and a changed password, authenticator app or
passkey). A mail about a changed credential goes to the address the person added **and** to their
sign-in address. `recover-operator` mails nobody: tell the person yourself. The invitation mail never carries the sign-in
name, and a reset still needs the authenticator code, so no mail lets anybody in by itself.

Three things make it work:

1. **The relay**, set by an operator in the console (Settings › Outgoing mail), behind the usual
   delay. *Send a test to my own address* sends with the saved settings during that delay, to
   the operator's own address, and shows the relay's answer.
2. **`FATHOM_PUBLIC_URL`** in `.env`: the address people open Fathom at, such as
   `https://fathom.example.org` (`https://`, or `http://` to a loopback host; no path). Every
   link in a mail is built from it and never from a request's `Host` header, which anyone can
   choose. Unset, no mail with a link is written and the server says so at startup.
   **It also scopes passkeys** (ADR-0100): a passkey belongs to this address's host, so changing
   the host makes every passkey unusable and people sign in with their authenticator app instead.
   Passkeys need a domain name (not an IP address) and `https://`, except `http://localhost`.
3. **`FATHOM_SMTP_CA`**, only if the relay's certificate comes from a private CA: a PEM file,
   mounted into the container, trusted beside Mozilla's roots. There is no switch to skip
   checking the certificate. `none` as the TLS mode is refused unless the relay is on the
   server's own loopback.

**SPF, DKIM, DMARC and reverse DNS are the relay's and your domain's**, not Fathom's: Gmail and
others refuse or bin mail without them (support.google.com/mail/answer/81126, read 2026-11-02, as
ADR-0085 records it). Fathom's part is a well-formed message over TLS with a `Message-ID` under
the from address's domain and `Auto-Submitted: auto-generated`. Work and order notices also carry
`List-Unsubscribe` and `List-Unsubscribe-Post`; RFC 8058 asks for a DKIM signature that covers both
(as ADR-0085 records it, read 2026-11-02), so have the relay sign those headers.

Mail is written to a sealed outbox in the same transaction as what caused it and sent by a worker
every 20 seconds, with retries at 1, 5 and 30 minutes, then 2 and 12 hours; then it is marked
failed. While the mail settings cannot be read, mail waits and no try is counted, until the mail expires. Each
organisation's Stewards see their own mail, with the relay's reply, on Steward › Mail. For a mail
to an address someone added for their notices they see the person's name and that a notice address is set, and the
reply's codes without its words, which often repeat the address. The outbox is sealed under a subkey of the chain master: a mail still waiting when the
chain master is rekeyed cannot be opened and is marked failed, so send a test after a rekey. A
mail's text is removed once it is sent or fails, and its line is kept for 90 days.

**One address is sent at most three password resets in 15 minutes, and ten reset mails in a UTC day.** The
answer on the page is the same either way. A stranger can spend that on someone else's address; the
newest link they were mailed still works for 24 hours, and asking again works after midnight UTC.

## The setup password

`FATHOM_SETUP_PASSWORD` (ADR-0057 decision 1) is a secret in `.env`, the same as any credential this
file names: it opens the first-run setup screen for thirty minutes after each start, while the first
operator has no stored password, and is otherwise inert. Put the value in single quotes — an
unquoted `$` or `#` changes it — and generate it with something like `openssl rand -base64 24`
rather than typing one. **Remove it from `.env` once setup is done, then run `docker compose up
-d`** — a plain `docker compose restart` does not re-read `.env`
(docker/compose `docs/reference/compose_restart.md`), so the old value stays live in the running
container until you do — the server warns at every start while it is still set and no longer
needed.

## Session timeouts and the address check

ADR-0057 decision 4 keeps a signed-in tab signed in across a reload, and bounds how long it stays
that way; decisions 6 and 7 add two further limits that a reload cannot undo. None of these are
configurable — see each number's own reasoning below for why.

**Idle and absolute limits**, enforced server-side in SQL against `now()`, never against this
process's own clock:

| Plane | Idle | Absolute |
|---|---|---|
| Account | 1 hour | 12 hours |
| Operator (Admin) | 15 minutes | 12 hours |

An idle session's row is deleted the moment a request is checked against it — not on a timer — and
that deletion is not a recorded sign-out, the same way an expired one is not. NIST SP 800-63B-4
(read 2026-09-25) gives AAL2 an idle bound of at most one hour and an absolute one of at most a day;
the account plane sits at that idle bound and well inside the absolute one. The operator plane's
fifteen minutes sits inside NIST's AAL3 figures, because the console is the more sensitive plane.
(It once matched the freshness window of an account session's second-factor proof; that window is
now the session's whole life, [`SECOND_FACTOR_FRESHNESS`](../crates/fathom-server/src/sessions.rs),
so one code per sign-in opens Admin — owner, 2026-10-12.) OWASP ASVS 5.0.0 7.1.1 asks that the
reasoning behind a number like this be written down; this is that writing.

**A reload keeps the account session, never the operator one.** Decision 4's non-extractable
session keypair survives a reload in `fathom-tab-sessions`, IndexedDB, one record per browser tab;
decision 6 keeps the operator (Admin) session out of that database entirely; a reload of a tab that
was in Admin always asks for a fresh verification code, however fresh the account session's own
proof still is. The grace decision 2 gives that proof (the session's life, since 2026-10-12) is itself gated on a token this
tab holds only in memory — never written anywhere — so a copied browser profile, which carries
everything IndexedDB does, still cannot skip the code. Restoring tabs after a browser restart is
the same reload, so a tab the browser brings back opens straight back into the account session it
held — no sign-in door — provided that session's own idle limit above had not already run out.

**`FATHOM_SESSION_ADDRESS_CHECK`** (decision 7), default `site`: a session whose requests start
coming from a different address than the one it signed in from is ended by it, on the operator
plane only. `all` ends an account session the same way; `off` checks neither. An account session is
never ended by this under the default, because laptops, VPNs and phones change address in the
ordinary course of things — mainstream products do not sign people out for it either — but the
change is recorded against the session regardless, for whoever reads it later. The check binds an
IPv4 address exactly and an IPv6 address by its `/64`, because RFC 8981's temporary addresses rotate
inside one `/64` without a network change. See `.env.example` for the three settings. With
`FATHOM_TRUSTED_PROXIES` unset, every client arrives as the proxy's own address (see above), so this
check compares the proxy with itself and never ends anything — set it for this check to mean
anything behind a proxy.

## Where the operator console answers

Since 2026-09-20 the console (`/admin/*` and `/enrolment/operator`) can be confined to host names
(`FATHOM_ADMIN_HOSTS`) and to source addresses or ranges (`FATHOM_ADMIN_SOURCES`), enforced by the
server, not the proxy (`crates/fathom-server/src/admin_exposure.rs`). A request that fails a
configured check is answered 404: on that host, from that address, the console does not exist.
The site is unaffected on every host. Two facts the proxy must get right for this to hold, the
same two the rate limiter needs: it forwards the original `Host`, and it is named in
`FATHOM_TRUSTED_PROXIES`, which is what lets its `X-Forwarded-For` be believed and nobody else's
(`crates/fathom-server/src/client_address.rs`). With neither variable set the console answers everywhere, and the
server logs a warning saying so at every start.

**Since 2026-09-21 (ADR-0055 decision 11) the console can also place itself**, from inside the
console, with no restart: an operator sets a host and source list there, the page warns what is
about to happen, the change applies at once and is sealed, and the browser is taken to the new
host. Signing in there inside the window (default five minutes, from one to sixty, cannot be
turned off) confirms it; if nobody does, the placement reverts on its own to the last confirmed one
— or to open, if there was none — and every operator session banners the revert.
`FATHOM_ADMIN_HOSTS` / `FATHOM_ADMIN_SOURCES` **win outright when set**: the console's own form
says so and goes read-only. If a confirmed placement locks everyone out and the host it pointed at
is gone — confirm-or-revert has nothing left to revert to — `fathom-server console-placement
--reset`, run on the host where the key volume is mounted, clears it: sealed, loud, and it mints
nothing and grants nobody anything. The console then answers wherever the environment variables
say, or everywhere if neither is set.

**Every console request and every sign-in is logged with the client's address** (since
2026-10-27, `crates/fathom-server/src/access_log.rs`): one `access` line in the server's log with
`plane` (`operator console` or `sign-in`), method, path without its query, status, `client` and
`via`, and the `Host` it asked for. `client` is the address the rule above believes; `via` is the
connection's own peer, normally your proxy. If the two are always the same proxy address, the
proxy is not named in `FATHOM_TRUSTED_PROXIES`. Requests the console refuses off its hosts are
logged too, as `status=404`. Nothing from a request body is logged. The lines go to the
container's standard output, so `docker compose logs server` shows them and your log collector
keeps them as long as you tell it to.

**The sealed history keeps the same two addresses.** Every site entry written while a request is
served (operator and steward sign-ins, refused sign-ins, and every act on the console) carries
`client` and `via` in its sealed, encrypted metadata, so they cannot be changed afterwards.
Entries written before 2026-10-27 have neither. **Admin › Activity** shows these entries newest
first: when, what, who, from (`client`) and through (`via`), with filters for sign-ins and
refusals. It reads them out of the sealed history and checks each entry's seal before showing it;
one that does not verify is shown as such, and that is an incident: the row was changed in the
database.

**To send the access lines to a log server too**, set `FATHOM_ACCESS_SYSLOG=host:port`: one RFC
5424 line per request over TCP, LF-framed, app name `fathom-access`, the plane as MSGID
(`operator_console` or `sign-in`) and `method= path= status= client= via= host=` as the message.
It is separate from `FATHOM_AUDIT_SYSLOG` because these lines carry addresses and the audit lines
carry none; both may name the same server. **It is best effort**: a line the server cannot send
within three seconds, or while the log server is down, is dropped, and the server's own log says
when the log server stops and starts answering. Nothing is lost that matters: the server's own
log keeps every line and the sealed history keeps the addresses. TLS is not offered; put the log
server on the same private network, or a local rsyslog in front that forwards over TLS.

## The audit trail

Every sealed history entry is also queued in the database (`audit_spool`) to be shipped to a log
server you name with `FATHOM_AUDIT_SYSLOG=host:port` (RFC 5424 over TCP). **Unset, nothing ships**:
the entries stay in the database, the start says the deployment is `unwitnessed` (nothing off this
machine holds a copy), and design writes carry on as normal.

**Set, the queue is a measure of how far behind the log server is.** If the oldest unshipped entry
is older than `FATHOM_AUDIT_SPOOL_MAX_AGE` seconds (default 72 hours), or the queue is larger than
`FATHOM_AUDIT_SPOOL_MAX_BYTES` (default 1 GiB), design writes stop and reads carry on, and a save
says so: *"this design was NOT saved: the audit trail spool has passed its age bound"*. They resume
by themselves once the log server takes the backlog. Until 2026-10-28 the bound held with no log
server named too, so every install that never set one stopped saving designs 72 hours after its
first write; updating the server ends that, and nothing queued is lost.

## The system account

History names who made each change, and a few changes are made by Fathom itself rather than by a
person. Those name **Fathom (system change)**, account `0000000000000000000000SYST`, which
migration 0074 creates once. The first is turning an old Link into a cable (sign-off r107): it
happens the first time someone who may draw opens a design that still holds one, and the change's
note says who opened it. Someone who may only read opens the design unchanged.

The second is the orders overdue clock (ADR-0092). Once a minute the server looks for open orders
whose next overdue rule has fallen due, using only a plain time kept on each order, and carries
the rule out as this account: shown to the lead, handed back to the queue, handed to another team,
or an optional job moved on. It reaches no design. If it cannot open an order it logs `the overdue
clock could not carry out a due rule on this order` with the order's id and tries again a minute
later; anyone opening the order carries the rule out too.

**It cannot sign in.** It has no password, passkey, second factor, AI key or Termix setting, and
the database refuses any row that would give it one, a session, a membership, a grant, a team seat
or a signature (a trigger on each of those tables, so it holds for every role, superuser
included). Its address, `system@fathom.invalid`, answers a sign-in or a forgotten-password request
as an address that belongs to nobody. A change sent to the server can never name it; only the
server's own code acts as it.

**Never delete it.** Once any sealed change names it, deleting it would leave history that no
longer verifies. The database refuses the delete and any change to its row; do not drop that
trigger to get round it, and leave it in place on a restore.

## AI connections

ADR-0072. AI access is off in every organisation until a Steward turns it on, and Admin › AI turns it
off for the whole server at once (a reason is asked and shown to every organisation's Stewards).

**The connector** lets Claude, Claude Code and, if a Steward allows them, other AI apps sign in to Fathom
the way they sign in to any remote MCP server. It exists only when this is set:

| Variable | What it is |
|---|---|
| `FATHOM_AI_PUBLIC_URL` | The address AI apps reach this server at, `https://host[:port]`, no path. Apps add `<this>/mcp`. `http://` only to a loopback host, for one computer. Unset: no `/mcp`, no `/oauth/*`, no `/.well-known/oauth-*`. |
| `FATHOM_AI_SIGN_IN_URL` | Optional. Where a person's browser signs in, when that is a company address the AI vendor cannot reach. Default: the public address. |
| `FATHOM_AI_CLAUDE_RANGES` | Comma-separated ranges a Claude (claude.ai) connection may be used from. Default `160.79.104.0/21`, Anthropic's published outbound range (platform.claude.com/docs/en/api/ip-addresses, read 2026-10-25), also when empty. `off` switches the check off. |

**What has to be reachable.** Claude's hosted apps call from Anthropic's cloud: they need `/mcp`,
`/.well-known/oauth-protected-resource`, `/.well-known/oauth-authorization-server`, `/oauth/token` and
`/oauth/register` from that range. The sign-in page, `/oauth/authorize`, is opened by the person's own
browser and may stay internal (`FATHOM_AI_SIGN_IN_URL`). Claude Code and the helper run on the person's
computer and reach Fathom wherever the person can. The source-address check needs the proxy named in
`FATHOM_TRUSTED_PROXIES`, as the sign-in rate limit does. So does the limit on `/oauth/register`, 30 apps
from one address in 15 minutes: with no proxy named, everybody behind it counts as one address.

**Without the connector.** AI access does not need `FATHOM_AI_PUBLIC_URL`. A person can still connect an
app on their own computer with the Fathom AI helper, which Fathom serves at `/fathom-ai.mjs` and which
calls `/ai/v1/*` with a key the person made on that computer (Steward › AI › Connect an AI app ›
"It uses a key"; docs/EXAMPLES.md §9). Fathom stores only the key's public half.

**Stopping one.** A person, a Steward (with a reason) or an admin (with a reason) turns a connection off
at its next request; it cannot be turned back on. Tokens are stored only as hashes: a database copy
cannot be used to call `/mcp`.

## Firmware space and uploads

Firmware is on by default; `FATHOM_FIRMWARE=off` turns it off. An unset or empty
`FATHOM_FIRMWARE_DIR` means the image's folder, `/var/lib/fathom/firmware`. The
address devices download from is set on Admin › Firmware, or by an organisation's Stewards for
their own devices; `.env` may give a starting one. With none anywhere, a download link is refused
with `409` saying where to set it (owner, 2026-11-01).

Staged images live in the `firmware` volume, outside the database. Three numbers keep them from
crowding out anything else (sign-off r62, ADR-0064 amendment of 2026-10-31). Each is set on Admin ›
Firmware; the `.env` names below are optional starting values:

| Setting | Default | What it limits |
|---|---|---|
| `FATHOM_FIRMWARE_MAX_BYTES` | 2 GiB | One image |
| `FATHOM_FIRMWARE_ORGANISATION_MAX_BYTES` | 20 GiB | One organisation's staged images, plus declared ones whose upload can still start |
| `FATHOM_FIRMWARE_TOTAL_MAX_BYTES` | 50 GiB | Every `.img` and `.part` file in the staging directory |

**Set the total below what the volume can hold.** Fathom does not read the disk's free space (std
has no portable call for it, and reading it needs a dependency not yet approved), so this number is
the guard. If the volume shares a disk with PostgreSQL, leave room for the database to grow too.
Both space checks run when an image is declared, before any bytes are sent, and refuse with `507`
saying how much is held.

**The file's numbers are where the server starts** (sign-off r71). On Admin › Firmware an admin
saves any of the three, the two upload counts, the stall time and the download address; a saved
value wins over the file's until Reset, without a restart. Below them, each organisation has a
**ceiling** (empty: the per-organisation number above) and a **lock**. A Steward sets their own
organisation's total, at most the ceiling, and the address their devices download from, on Steward ›
Firmware. While an organisation is locked its Stewards' values do not count and they see your reason.
Each change is sealed: the server's on the site chain, an organisation's on its own chain too, so
its Stewards read it; each row also carries a seal, and a row whose seal does not check is shown as
such on Admin › Firmware and refused when firmware is read for an upload. A one-time download link
names one image, so devices never need a port each and the server never picks an image by the
address a request came from.

Uploads: one at a time per organisation and three per server process, refused with `429` (the
upload token stays good). An upload that sends nothing for two minutes is dropped and its partial
file deleted. Behind a load balancer each server counts its own uploads; the organisation total is
read from the database, so it holds across all of them. Device downloads are not limited.

Before each download the server reads the image again and compares its SHA-256 with the one computed
at upload. A file changed on disk is refused with `500` and logged as an error; restage it from the
vendor's download.

**The weekly re-check.** Once an hour the server looks for staged images it has not hashed for seven
days and hashes them again, one at a time, so it reads one file at once and never competes with
uploads for more. An image that no longer matches, or whose file is gone, is marked (its page and
the list say so) and logged as a warning that names the image; it is never sent. If one appears,
compare the firmware volume with a backup before trusting anything else on it. An image staged
before the re-check existed gets its SHA-512 at its first re-check, and only once its SHA-256 has
matched. Each server runs its own re-check; two servers re-checking the same image is harmless.

**Retiring frees space.** Nothing else ever removes an image. A Steward can retire one from its
page: the server seals `firmware_retired` on the organisation's chain, marks the row `retired`,
then deletes the file. The record and every fetch of it stay. If the file can't be deleted, the
log says so and the image still serves nothing, but its bytes count against the totals until you
remove the file named `<image id>.img` from the firmware volume.

**One-time links and addresses.** A firmware link is limited to the addresses listed when it is made (the plan's devices' management addresses, edited by the person). The server compares the address it sees. Behind a reverse proxy without `FATHOM_TRUSTED_PROXIES`, every device arrives as the proxy: a list of the devices' addresses then refuses all of them, and a list that covers the proxy admits everyone. Name the proxy in `FATHOM_TRUSTED_PROXIES` before relying on the list. A refused fetch is logged at warn level (`firmware fetch refused`) with the link's id, the address and the reason. **Done does not stop a download already under way:** it voids links not yet used, and an image being sent finishes.

## Engines

**Installing an engine changes what the redaction gate destroys in a paste.** It does not make
Fathom safe to install an engine from a stranger. An engine is data the gate trusts to name
secrets, and a dictionary that leaves one keyword out on purpose is caught only by the core floor.
Know who signed it (ADR-0044 §6 and Rule 3).

Admin › Engines lists each engine with who signed it: a name from your trusted author list,
"unvouched" with the signer's fingerprint, or unsigned. Compare an unvouched fingerprint with one
the author gave you some other way before you list their key. An older version than this server has
had needs the Downgrade tick, and one from a different signer than the last one installed (removed
or not) needs the Different signer tick; a dictionary naming fewer secrets than any version before it, or than the
shipped one, is refused whatever you tick. Turning an engine off never lowers the gate below what
Fathom shipped: those platforms fall back to the shipped dictionary, and so does a platform whose
enabled engine names fewer secrets than the image now ships (its row says so, and Turn on is
refused). Removing an engine keeps its record, so every fence still holds if it comes back. Every act is in the site chain. How to build, sign and check a pack: `docs/ENGINES.md`.

Every version you install is kept, and each design reads with the version its first paste read
with until a Steward moves it, so installing a newer engine does not change existing designs. A
design is moved to the newest anyway when the newest destroys a secret its version does not. The
row shows how many designs are pinned; removing or turning off an engine is still allowed, and
those designs then read with what is served.

The image installs its own engines on first start and keeps the ones it installed in step with newer
images. One you installed, upgraded or removed is yours and the image never changes it. A backup
carries the installed engines and the trusted keys with everything else in the database.

## Break-glass: recovering an operator from the host

ADR-0055 decision 8, in its own words: *"Break-glass is a host command, loud."* `fathom-server
recover-operator <address>`, run where the key volume is mounted, works for an operator who
**already exists** and is not disabled. It prints a one-shot ten-minute setup code to stdout — and
only to stdout, never to the log, never to a file — that lets that person set a new password and
set up a new authenticator app. **It also dispossesses whoever holds that seat right now**: every operator
key on the seat is retired, every live session of both the account and the operator is ended
(as sealed revocations, which a restore does not undo), the authenticator and its recovery codes are
cleared, and any seat hold from a mailed reset is cleared — so a stolen browser loses its access
the moment the command runs. **It mints no new operator**: an address nobody is bound to gets a
refusal and nothing is written. There is no delay, on purpose — the host already holds every key
(ADR-0043 §2), so a delay here would be theatre, not protection; what protects this act is custody
of the host plus the record that it happened, the same shape Microsoft Entra uses for emergency
access accounts. Every use appends a sealed `operator_recovered_from_host` entry to the site chain,
notifies every live operator, and **banners every operator session for seven days**
(`GET /admin/notices`). `reissue-bootstrap-token` is kept as a deprecated alias, folded into this
command: it takes an optional address, falls back to `FATHOM_OPERATOR_NOTICE_ADDRESS`, and prints a
line saying it is deprecated.

**Rehearse this every 90 days** — the cadence ADR-0055's own research names, from Microsoft Entra's
guidance on emergency-access accounts (*"validated at least every 90 days"*). Run it against a real
deployment, confirm the code signs in, confirm the seven-day banner appears in every operator's
session, and confirm the sealed entry is on the site chain where `GET /admin/notices` and a chain
read both expect it.

## Pinning a host to one build

Written 2026-10-25 for the Alpha host. A pinned host runs one image until you change `.env`, however
many merges land on `main`. Compose only; from source you are already on the commit you built.

**1. Pick the build.** A release tag (the current one, a pre-release, is `v0.1.0-rc.2`; the examples below use `v0.1.0-alpha.1` as a stand-in) is the usual pick: `.github/workflows/release.yml`
names an image `main` already published, without rebuilding it, after checking its provenance says
`publish.yml` built it from that commit on `main`. The run's summary prints the two lines step 3
needs. Any merged commit works too, as `sha-<the 40-hex commit>`. Either way, read the digest
yourself:

```sh
docker buildx imagetools inspect ghcr.io/keyxmakerx/fathom-server:v0.1.0-alpha.1
#   Digest:    sha256:<64 hex>      <- this one
```

**2. Back up the keys and the database, separately, and look at both.** The new build may run
forward-only migrations on its first start, and the pin is only worth having if you can go back.
These are the commands from Backups above, plus a look inside each file, because a backup you have
not opened is a guess:

```sh
# The key volume, to its own destination:
docker run --rm -v fathom_keys:/keys -v "$PWD":/out alpine \
  tar czf /out/keys-$(date +%F).tar.gz -C /keys .
tar tzf keys-$(date +%F).tar.gz          # lists master.key, chain.key and the *.pw files

# The database, to a different destination:
docker compose exec db pg_dump -U fathom_bootstrap -d fathom -Fc -f /tmp/fathom.dump
docker compose exec db pg_restore --list /tmp/fathom.dump | head   # a table of contents, not an error
docker compose cp db:/tmp/fathom.dump ./fathom-$(date +%F).dump
docker compose exec db rm /tmp/fathom.dump
```

Move the two files to different places before going on. Staged firmware lives in the `firmware`
volume; back it up too if you want images to survive (the database keeps only their hashes).

**3. Pin.** In `.env`, beside the file `compose.yaml` reads:

```sh
FATHOM_TAG=v0.1.0-alpha.1
FATHOM_DIGEST=sha256:<the 64 hex from step 1>
```

With both set the image is `name:tag@sha256:…`, and the digest is what gets pulled: if the tag were
ever pushed again, this host would not follow it. `FATHOM_TAG` alone also pins, but to a name rather
than to bytes. Check what compose will run before it runs it:

```sh
docker compose config | grep 'fathom-server:'
#   image: ghcr.io/keyxmakerx/fathom-server:v0.1.0-alpha.1@sha256:<64 hex>
```

The backup service's image, `ghcr.io/keyxmakerx/fathom-backup`, carries the same tag and is
promoted by the same release run, which prints its digest as `FATHOM_BACKUP_DIGEST`; set that too
to pin it to bytes as well. The optional Passbolt helper is promoted the same way (since
2026-11-02), as `FATHOM_PASSBOLT_DIGEST`. The device reader is promoted the same way (since 2026-12-23), as
`FATHOM_READER_DIGEST`.

**Or skip `.env` and use the release's compose file.** Since 2026-11-02 each release on GitHub
carries `compose.pinned.yaml`: that commit's `compose.yaml` with Fathom's three images already
written as `name:<release>@sha256:<digest>`, read back from the registry and checked against the
image `main` published for that commit. Every image in it is a hash, so a compose front end
(Cosmos, Portainer, Unraid) shows them all that way. Paste it in place of `compose.yaml`, or save
it as `compose.yaml` beside your `.env`; `FATHOM_TAG` and the `FATHOM_*_DIGEST` lines no longer
apply to it. Step 2 still comes first.

**4. Start it and check.** `docker compose up -d`, then:

```sh
docker compose ps server                                    # running, healthy
docker image ls --digests ghcr.io/keyxmakerx/fathom-server   # a row with sha256:<the same 64 hex>
```

…and the list under "What to check after an upgrade" below.

**To leave the pin**, delete the lines and `docker compose up -d` (or go back to the plain
`compose.yaml`): the host follows `latest` again.
**To move it**, repeat from step 1; step 2 is not optional for a move, for the same reason.

## What to check after an upgrade

- **Upgrading from a build before ADR-0055 (2026-09-21):** the first start of the new build does
  two things, in this order, and logs both. First it re-seals every `operators` row an older build
  wrote (the row seal gained a field in the fix round; a row that verifies under the old shape is
  re-sealed under the new one, and a row that verifies under neither refuses the start as
  tampering). Then it binds the operator the old build created to the install address on record,
  retires that operator's browser keys and ends their sessions (the old flow had no second
  factor). The log says `UPGRADE:`. Since ADR-0057 decision 1 (2026-09-24) no token is written
  anywhere: with `FATHOM_SETUP_PASSWORD` set and passing the account password policy, the same
  thirty-minute setup window opens for the adopted operator as for a first start — see §"Sign in"
  of `docs/RUNNING-IT.md`. The act is a sealed `operator_adopted` entry on the site chain, once;
  every later start finds the binding and does nothing. Three shapes are refused and logged
  instead of bound, with the address named: the account at that address is disabled; it is already
  bound to another operator; the bootstrapped operator is disabled. If the address already holds an
  account with a confirmed authenticator, no setup window is offered, whoever holds that account
  now holds the operator custody, and the log says so. Operators the old console created beside the
  first one have no binding either; they cannot sign in, the start lists them, and they should be
  disabled from the console. `recover-operator` refuses an unbound operator, so run the server once
  on the new build before reaching for it.
- **Upgrading an install whose compose file is older than `vault.key` (2026-12):** the new server
  starts, but the log warns `vault.key does not exist and this server cannot create it` and logins
  Fathom can use and outside vaults stay off; everything else works. Replace your compose file with
  the current `compose.yaml` and redeploy: the `db` container's start makes `vault.key` in the
  `keys` volume. Then copy it off the machine with the other keys, and make a new keys file
  (`backup-keys`), since an older one does not hold it. Seen in a rehearsal on 2026-12-21: a
  database from 2026-11-12 upgraded to main with this one warning.
  Step by step: (1) save the current `compose.yaml` from the release you are moving to; (2) check
  that its `db` start script has the line `key vault.key` (the server's default
  `FATHOM_VAULT_KEY` is `file:///var/lib/fathom/keys/vault.key`, so nothing else changes); (3) `docker compose up -d`; (4) in
  `docker compose logs server`, the warning is gone and a `vault key loaded` line names the key id;
  (5) copy `vault.key` off the machine and make a new keys file. If you paste a release's
  `compose.pinned.yaml` instead, it already has the line.
- The startup log line naming `master_key_id` and `chain_key_id` — the same ids as before the
  upgrade. If the server exits instead with a wrong-key error, see Restore above; it did not start.
- The migration count in the startup log — it should match what you expect for the version you
  installed, and the server refuses to start rather than run with some migrations missing.
- The catalogue load line — a catalogue that will not parse is a refusal to start, not a warning.
- `GET /health` returns `200`.
- If you run `FATHOM_AUDIT_SYSLOG`, that the receiving end is still getting entries; if you do not,
  the log still says `unwitnessed` at every start, which is expected and not a new problem.
