# Running Fathom — 2026-09-21, links checked 2026-10-23, read against main 2026-12-22

Two ways to start it: **Docker Compose**, one published port behind your own reverse proxy, which
CI runs end to end on every push (image built, stack up, the first operator's setup password
redeemed over HTTP, keys kept across a restart) and which needs two variables set first; and **from
source**, for development. Both end in the same place: a server, a browser client, and one operator
who can invite people.

**Read `docs/STATE.md` for what is and is not built.** In short: you sign in, land on Home, draw a
network on one canvas (racks, devices, ports, cables, free boxes), paste a device config through the
redaction gate, keep inventory, notes and docs, run Checks, print, and share a design read-only.
Mail (once you set SMTP), the password vault and reading a device a person points it at are there
too, each off until someone turns it on. Not there: private notes and anything that watches the
network on its own (see "What does not work yet").

---

## What you need

- **PostgreSQL 16.** Anything that can run a recent PostgreSQL is fine; it does not have to be on
  the same machine.
- **Rust**, the version `rust-toolchain.toml` pins. `rustup toolchain install` reads it.
- **Node 22 or newer**, for the browser client.
- **Two 32-byte keys to start with** (`master.key` and `chain.key`), instructions below. Losing them
  loses the data; there is no recovery path and that is deliberate (ADR-0043). Backups and logins
  Fathom itself may use have keys of their own, `backup.key` and `vault.key`; Compose makes all four
  (see "Update the compose file with the image", and `docs/OPERATING.md`, "The key file").

---

## From source

### 1. A database, and two roles that are not the same role

Fathom uses two database roles on purpose and refuses to start if you collapse them. The
**migration** role owns the schema and can create roles. The **runtime** role has data privileges
only, and the server checks at startup that it is neither a superuser nor exempt from row-level
security — because PostgreSQL ignores row-level security for superusers, and tenant isolation
through a superuser would pass every test while protecting nothing.

```sh
psql -h 127.0.0.1 -U postgres -d postgres \
  -c "CREATE ROLE fathom LOGIN PASSWORD 'change-me' NOSUPERUSER CREATEROLE;" \
  -c "CREATE DATABASE fathom OWNER fathom;"
```

The runtime role is not created here. The server creates it during migration, which is how "run the
chain from an empty database" produces the whole fence rather than half of it.

### 2. The keys

```sh
mkdir -p /var/lib/fathom/keys
head -c 32 /dev/urandom > /var/lib/fathom/keys/master.key
head -c 32 /dev/urandom > /var/lib/fathom/keys/chain.key
chmod 600 /var/lib/fathom/keys/*.key
```

**Back these up somewhere your database backups are not.** A backup that contains both halves is a
backup that contains your data in the clear to whoever holds it. The server says this at every
startup, which is not decoration.

See `docs/OPERATING.md` for the key file, backups, restore, rekey and the operator notice address —
the full operator's register ADR-0043 §9 requires.

### 3. Start the server

```sh
cargo build --release -p fathom-server

DATABASE_URL="postgres://fathom_app:CHOOSE-ONE@127.0.0.1:5432/fathom" \
FATHOM_MIGRATE_DATABASE_URL="postgres://fathom:change-me@127.0.0.1:5432/fathom" \
FATHOM_SCHEMA_ROOT="$PWD/schema" \
FATHOM_MASTER_KEY="file:///var/lib/fathom/keys/master.key" \
FATHOM_CHAIN_KEY="file:///var/lib/fathom/keys/chain.key" \
FATHOM_OPERATOR_NOTICE_ADDRESS="you@example.com" \
FATHOM_SETUP_PASSWORD='paste-here' \
FATHOM_BIND="127.0.0.1:8080" \
./target/release/fathom-server
```

`FATHOM_OPERATOR_NOTICE_ADDRESS` has no default on purpose. It is the address the first operator is
created against, and a guessed default would bootstrap an operator nobody can reach.

Put `FATHOM_SETUP_PASSWORD` in single quotes -- an unquoted `$` or `#` changes it before the shell
or `.env` ever hands it to the server -- and generate it with something like `openssl rand -base64
24` rather than typing one. `'paste-here'` above is ten characters and the account password policy
refuses anything under fifteen, on purpose: it cannot be copied out of this page and left in place
by mistake the way a real-looking example could.

A first start applies every migration, loads both keys, writes `deployment_started` to the audit
chain, loads the equipment catalogue, and **creates the first operator's account with no stored
credential**. `FATHOM_SETUP_PASSWORD` — a temporary password in `.env`, ADR-0057 decision 1 — opens
a setup screen in the browser for thirty minutes, rather than a code pulled out of a file or a log;
see §5 below. Unset it, or set it to something the account password policy refuses, and setup stays
closed; the log says which and how to fix it.

Startup refuses rather than half-working. A catalogue that will not parse, a key it cannot read, a
schema tree that fails a gate, a database role that turns out to be a superuser: each one is an exit
with a reason, not a server that runs with a piece missing.

Other settings the server reads, each optional. A value it cannot parse stops startup and names the
variable, never its value; only `FATHOM_HEAD_CACHE_BYTES` falls back to its default instead.

| Variable | Default | What it does |
|---|---|---|
| `FATHOM_LOG` | `info` | One log level (`error`, `warn`, `info`, `debug`, `trace`), not a filter |
| `FATHOM_DB_POOL_SIZE` | `8` | Most pooled database connections |
| `FATHOM_HEALTH_TIMEOUT_MS` | `2000` | How long `/health` waits for the database |
| `FATHOM_SIGNIN_WINDOW_SECONDS` | `900` | The window the two sign-in limits count in |
| `FATHOM_SIGNIN_MAX_PER_ACCOUNT` | `10` | Failures against one account per window (a rate limit, never a lockout) |
| `FATHOM_SIGNIN_MAX_PER_SOURCE` | `45` | Attempts from one address per window; a sign-in costs three, so raise it for an office behind one NAT |
| `FATHOM_HEAD_CACHE_BYTES` | 512 MiB | Memory for open designs' heads in live co-editing |

`compose.yaml` sets the first three for the `server` service; set the others there too if you need them.

### 4. Start the client

The browser engine (the paste box and the config drawer's redaction gate, ADR-0052 §1) ships as a
file, not a package, and is not checked in — `client/public/engine/` is gitignored. Build it once,
from the repository root, before the client can use either surface:

```sh
./scripts/build-wasm.sh
```

Then:

```sh
cd client
npm ci --ignore-scripts          # --ignore-scripts is not optional, see below
npm run dev
```

`--ignore-scripts` stops package install scripts running on your machine. That is exactly how the
August 2026 registry attack worked, and disabling it costs nothing here.

The dev server proxies API calls to `127.0.0.1:8080`. Override with `FATHOM_API_PROXY_TARGET` if
your server is elsewhere.

### 5. Sign in

**The first time (ADR-0056, ADR-0057 decision 1).** Open the client. The server knows setup is not
finished and shows one guided flow and nothing else, five steps: type the **setup password** —
`FATHOM_SETUP_PASSWORD` from step 3's `.env`, open for thirty minutes after the server starts; a
recovery code from `fathom-server recover-operator` works in the same field — the server confirms
it and shows the address it was started with, so nothing is typed that could mismatch; choose a
**password** of 15 to 128 characters, no composition rules and no expiry, refused only if it is on
the bundled common-password list or contains the address; **set up your authenticator app** by
scanning the QR code or entering the setup key, then typing the six-digit verification code it
shows; save the **ten recovery codes**, shown once, each good for one sign-in in place of the
authenticator, for a lost phone; then sign in once with the code the app shows now. You land on
Home, signed in; the operator console is Home's **Admin** tab.

**Every sign-in after that**, on any browser, is two steps at one door: your address and your
password; then, because your account has an authenticator, the verification code it shows, or one
of the recovery codes in the same field. No key is copied and no device is paired (ADR-0055
decision 6). A wrong address or password gets one sentence, whichever it was.

**The console can live on its own host.** Set it from inside the console itself (decision 11: a
warning, a countdown, and a window that reverts the move if nobody signs in on the new host in
time), or from `FATHOM_ADMIN_HOSTS` / `FATHOM_ADMIN_SOURCES` in the environment, which win over
whatever the console has set and make its form read-only when they do. See "Where the operator
console answers" below.

**Recovery**, until SMTP is set in the console (mail is built, ADR-0085; it just has no server to
send through until you give it one): `fathom-server recover-operator <address>`, run on the host where the key volume is
mounted. It works for an operator who already exists — it mints no new operator — prints a one-shot
ten-minute setup code to stdout, and every use is sealed on the site chain and banners every
operator's session for seven days. `docs/OPERATING.md` has the drill. `reissue-bootstrap-token` is
kept as a deprecated alias.

**Making an organisation** (checked 2026-10-25): in the console's Organisations tab, "Create the shell
and its claim" mints the shell and a one-time `org_` claim token. Hand the token and the notice
address to whoever will run the organisation; they paste both at "Claim an organisation" on Home and
save the organisation's recovery key. If you will run it yourself, "Claim it now" does the same from
the console. Until a person claims an organisation, Home shows them nothing to open.

**What an operator cannot do yet from the console:** add a second operator end to end. The request is
signed, delayed and recorded, but nothing yet hands the colleague their own setup token. Finish it from
the host with `recover-operator` once their account exists (`docs/STATE.md`, the operator plane).

### Verified on 2026-09-14, from source (a dated snapshot; counts have grown since)

Run here against a real PostgreSQL 16, from an empty database:

```
migrations applied                        26
keys loaded                               master + chain
site chain                                deployment_started, operator_bootstrapped,
                                          enrolment_token_issued
catalogue loaded                          1 model
GET /health                               200
GET /schema/kinds                         200
GET /catalogue/models                     401  (session required)
GET /organisations/{org}/designs          401  (session required)
GET /nope                                 404
client dev server                         200
API call through the client's proxy       401 from the real server
restart                                   one operator, no re-bootstrap
```

---

## Docker Compose

Fathom is one published port, plain HTTP, for your reverse proxy to point at, like any other
service. From a clean checkout, on a machine with Docker:

```sh
cp .env.example .env         # then set FATHOM_OPERATOR_NOTICE_ADDRESS and FATHOM_SETUP_PASSWORD in
                              # it -- the password in single quotes, generated with e.g.
                              # `openssl rand -base64 24`
docker compose up -d
```

That pulls the image GitHub built from the last merge to `main` (`ghcr.io/keyxmakerx/fathom-server`,
pushed by `.github/workflows/publish.yml` after the same gate floor CI runs, provenance attested)
and publishes the server on port 8080 (`FATHOM_PORT` moves it). `docker compose up -d --build`
builds from the checkout instead. To freeze a deployment on one build, set
`FATHOM_TAG=sha-<the 40-hex commit>` in `.env`; `latest` follows `main`.

**To update a running install:** back up the database first (`docs/OPERATING.md`), because a new
build may run forward-only migrations on its first start. Then `docker compose pull` and
`docker compose up -d`. Check `docker image ls ghcr.io/keyxmakerx/fathom-server` for a recent
created date, and hard-refresh the browser. If `.env` sets `FATHOM_TAG`, the install stays on that
build until you change it.

**Update the compose file with the image.** `git pull` does that for a checkout. A compose front end
such as Portainer keeps the compose text you pasted while `latest` pulls a new image, so paste the
current `compose.yaml` into the stack and redeploy with a re-pull. Its `db` container writes any key a
newer server wants at start (`backup.key` and `vault.key` since 2026-10-25) and leaves existing keys alone.
A server that finds no `vault.key` it can make still starts, with letting Fathom use logins and
outside vaults off, and logs a warning saying this.

**The `keys-init` container is gone (2026-10-31).** Until then every first boot left a stopped
`fathom-keys-init-1` container behind; its work now happens inside `db` as it starts. An install
from before that keeps the stopped container after updating the compose file. It is harmless, and
removing it changes nothing: `docker compose up -d --remove-orphans`, or in Portainer tick
**Prune services** when you update the stack, or delete the stopped container by hand. The keys
volume and every key in it stay as they are.

**Firmware is set up in Fathom, not in `.env`.** It is on from the first start. Sign in as the
admin, open Admin › Firmware (`#admin/firmware`), type the address your switches can reach this
server on (often not the one your browser uses) in "Address devices download from", and save. Until
an address is set, images upload but no device can be given a link, and both firmware pages say so.
On the same page you change the largest image (default 2 GiB), each organisation's total (20 GiB),
the server's total (50 GiB), how many uploads run at once (one per organisation, three per server)
and how long a stalled upload waits (two minutes), all without a restart. **Set the total below what
the `firmware` volume can hold**: Fathom does not read the disk's free space, so this number is
what keeps firmware from filling a disk the database shares. Device downloads are not limited.

The admin also sets each organisation's ceiling and can lock it with a reason; an organisation's
Stewards set their own total under that ceiling, and their own download address, on Steward ›
Firmware (`#steward/firmware`). Every change is sealed with who made it and the values before and
after.

`.env` is optional here. `FATHOM_FIRMWARE_FETCH_BASE_URL`, `FATHOM_FIRMWARE_MAX_BYTES`,
`FATHOM_FIRMWARE_ORGANISATION_MAX_BYTES` and `FATHOM_FIRMWARE_TOTAL_MAX_BYTES` give starting values,
and a value saved on Admin › Firmware wins over them. `FATHOM_FIRMWARE=off` turns firmware off.
An empty `FATHOM_FIRMWARE_DIR`, which a compose text pasted into Portainer before 2026-11-01 passes,
means the image's own folder. **That folder must be a writable volume**: with a compose of your
own (a read-only root, bind mounts), add one, owned by 65532:

```yaml
    volumes:
      - type: bind
        source: /srv/data/fathom/firmware   # mkdir it, then chown 65532:65532
        target: /var/lib/fathom/firmware
```

Without it the server starts with firmware off and its log says what to add.

**Your reverse proxy does HTTPS.** The browser generates your sign-in key with WebCrypto, which
browsers allow only on HTTPS or `localhost`, so a plain-HTTP address on the network cannot sign in. The
camera for scanning labels on a phone has the same rule (ADR-0075).
Set `Strict-Transport-Security: max-age=31536000` on the proxy and redirect plain HTTP to HTTPS
there; the binary speaks plain HTTP and cannot send it.

**Name your proxy** in `FATHOM_TRUSTED_PROXIES` (its address or range) and the server reads each
client's address from the `X-Forwarded-For` it writes: the last entry, the one the proxy appended,
across every line of the header; `FATHOM_FORWARDED_HOPS=2` if the proxy itself sits behind a CDN or
edge that appends. From any other peer the header is ignored and the peer is the address. Unset,
every client counts as the proxy, so all sign-ins share one rate-limit bucket and one address in the
audit trail; the server warns at startup. `private` trusts every private, loopback, link-local and
`100.64.0.0/10` peer, so a host in those ranges that reaches the port directly is trusted too: use
it only where nothing but the proxy can reach the port, and publish the port accordingly:
`FATHOM_PUBLISH_ADDRESS=127.0.0.1` if the proxy runs on the same machine outside Docker, this host's
NetBird address if the proxy is NetBird's, or unpublished on a Docker network the proxy shares.

What that means for the proxies checked on 2026-09-20 (NetBird's and F5's own documentation,
nginx's and Caddy's; every one of them does the same rightmost-trusted reading on its own inbound
side):

- **NetBird reverse proxy** (HTTP service): it reaches the server over the tunnel from its NetBird
  address in `100.64.0.0/10`, and that address changes on restart, so set
  `FATHOM_TRUSTED_PROXIES=100.64.0.0/10` and publish the port on this host's NetBird address only.
  Turn on *Pass Host Header* for the console's host check. In L4 mode it can send PROXY protocol
  instead, which the server does not speak; use HTTP mode.
- **F5 BIG-IP**: with SNAT on, the peer is the SNAT or self IP, so list it (or the range it is
  in) and enable *Insert X-Forwarded-For* in the HTTP profile; a client's own header line is left
  in front, and is ignored as above.
- **nginx / Caddy / Traefik / Nginx Proxy Manager**: the default `X-Forwarded-For` handling of
  each is right; if your proxy sets only `X-Real-IP`, name that header in
  `FATHOM_TRUSTED_CLIENT_IP_HEADER`. A proxy behind another edge (Cloudflare, an ISP load
  balancer) needs that edge's ranges listed too, or the edge becomes every client's address.

**Let the live connection through.** An open design keeps one long-lived signed `GET
…/designs/<id>/live` streaming bytes down for up to ten minutes, with a heartbeat every 25 s
(ADR-0063). The proxy has to pass that response through as it arrives and not cut a connection that
has been quiet for under a minute. The server marks the response `Cache-Control: no-store` and
`X-Accel-Buffering: no`, which tells nginx not to buffer it. With any other proxy, turn response
buffering off for that path and keep its read or idle timeout above 60 s. A proxy that holds the
stream back shows as the canvas line *"Reconnecting; your changes are kept."*. After 20 s it adds
*"The live connection opened but nothing came through it"*, and the browser console logs each
failed attempt.

To sign in the first time: open the page, and type the setup password you set in `.env` — the
client's first-run flow asks for it on its first screen (§5 above says what follows). Nothing is
copied out of the container and nothing is read from a log.

The password works once, and only for thirty minutes after the server started; after that, or once
setup is done, remove `FATHOM_SETUP_PASSWORD` from `.env` and run `docker compose up -d` — a plain
`docker compose restart` does not re-read `.env`
(docker/compose `docs/reference/compose_restart.md`), so the container keeps the old value until you
do. The server warns at every start while it is still set and no longer needed. If the window has
closed and setup still is not done,
`docker compose run --rm server recover-operator <address>` prints a fresh ten-minute setup code to
stdout for the operator already bound to that address — it mints nothing new, and it works whether
or not the first operator ever finished setup. `reissue-bootstrap-token` is kept as a deprecated
alias. A deployment first started by a build before ADR-0055 has an operator and no binding; the
first start of a newer build binds them to the install address, and the same setup-password window
opens for them (`docs/OPERATING.md`, "What to check after an upgrade").

**A blank page under uBlock Origin, and only "Loading failed for the module".** EasyPrivacy, on by
default in uBlock Origin, carries the filter `/fathom.$domain=~fathom.care|~fathom.co.za|…` for the
Fathom Analytics tracker (easylist/easylist, `easyprivacy/easyprivacy_general.txt`, read
2026-09-21). A plain pattern matches anywhere in the full URL, scheme and host included (uBlock
Origin's `static-net-filtering.js`, read 2026-09-21), so **every sub-resource of a site served at a
host name beginning `fathom.` is blocked** — `https://fathom.example.com/assets/main-….js` contains
`/fathom.` — unless the page's domain is on that filter's exemption list, and yours is not. The
document itself loads, the module does not, and the page stays blank. Two ways out: serve it under
a host that does not begin with `fathom.` (`racks.example.com`, `fathom-app.example.com`), or add
`@@||fathom.example.com^` to uBlock Origin's My filters on every browser that uses it. The server
cannot fix this; nothing it serves is at fault, and the logger in uBlock Origin shows the filter that
matched.

**What the stack does for itself.** Before PostgreSQL starts, the `db` container generates,
into the `keys` volume, whatever is missing: the master key and the chain key (mode 0400, owned by
the server's uid) and the three database passwords (bootstrap, migration, runtime; mode 0444). A
restart keeps what exists. **Copy that volume somewhere your database backups are not before the
first design goes in**; there is no recovery path without it, by design (`docs/OPERATING.md`).

**Where the operator console answers.** `/admin/*` and `/enrolment/operator` are the operator
console; the rest is the site. Two ways to confine it (ADR-0055 decision 11), and they do not mix:
`FATHOM_ADMIN_HOSTS` (host names — a subdomain of the site's, or a different domain altogether; your
proxy forwards the `Host` header, which most do by default) and `FATHOM_ADMIN_SOURCES` (addresses or
ranges, judged by the same address rule as above), set in the environment, **win outright** over
anything set from the console and make the console's own placement form read-only, saying so. Set
one or both, or set neither and place the console from inside itself instead, with a warning, a
redirect and a window that reverts the move if nobody signs in on the new host in time. Elsewhere
those paths are 404, as if the console were not there; the site is served on every host, so an
operator on the admin host has the whole site too. Nothing set, on either side, means the console
answers everywhere, which the server says at startup. If a placement locks everyone out and the
host that confirmed it is gone, `fathom-server console-placement --reset` on the host clears it,
sealed, back to whatever the environment variables say (or open, if neither is set).

**What is required of you.** `FATHOM_OPERATOR_NOTICE_ADDRESS`, recorded once at first start and
never changeable afterwards — a default would create an operator nobody can reach — and
`FATHOM_SETUP_PASSWORD` to open the first-run screen at all; without it setup stays closed and the
log says so.

**What runs.** Two containers plus the one-shot: PostgreSQL 18, and the server (distroless,
read-only root, unprivileged), which serves the web client itself from the files baked into its
image. Every image is pinned by digest. Until 2026-09-20 a Caddy of our own sat in front, serving
the client and terminating TLS; it went because every other service you run is one port behind
your own proxy, and this one should be too.

**In a compose front end (Arcane and the like).** `compose.yaml` is self-contained: the two
first-start scripts ride inside it as inline `configs`, so nothing has to exist on the host beside
it. Two ways in, read from Arcane's source on 2026-09-19 (it drives Compose through the
`docker/compose` library, v5, which knows inline configs):

- **From the repository.** A GitOps sync pointed at this repository with the compose path
  `compose.yaml`; the repository carries no `.env`, so put `FATHOM_OPERATOR_NOTICE_ADDRESS` and
  `FATHOM_SETUP_PASSWORD` in the project's environment in Arcane, which it writes beside the compose
  file as `project.env` and merges into `.env`.
- **Pasted.** Create a project, paste this file's contents as the compose file, and put
  `FATHOM_OPERATOR_NOTICE_ADDRESS=you@example.com` and `FATHOM_SETUP_PASSWORD=...` in its
  environment. Leave `FATHOM_TAG` unset for the newest published build, or pin `sha-<commit>`. The
  `build:` section is ignored unless a build is asked for; the image is pulled.

**Checking an image before you run it.** Every image published from `main` carries a signed record
of the repository, workflow and commit that built it. One command checks it:

```
gh attestation verify oci://ghcr.io/keyxmakerx/fathom-server@sha256:<digest> \
  --repo keyxmakerx/Fathom \
  --signer-workflow keyxmakerx/Fathom/.github/workflows/publish.yml \
  --source-ref refs/heads/main --deny-self-hosted-runners
```

The other images, and where to find a digest, are in `docs/IS-IT-SAFE.md`, "Checking that a release
is really ours".

Either way the setup password opens the first screen the same way as above — typed into the page,
nothing copied out of the container.

**Proven where.** `.github/workflows/ci.yml`'s `compose` job builds the image from the checkout
on every push and pull request (under a tag no registry holds, so it never pulls a published image
in place of the one it built), brings the stack up, waits for the server's healthcheck, fetches
`/health` and the client on the published port, redeems the setup password over HTTP, restarts the
server and checks the keys were kept. Before 2026-09-19 nobody had run this file at all, because
the environment it was written in has no Docker daemon; four first-start faults were found by
reading it and two more by that job's first runs.

**How long a clean install takes.** 22 seconds of machine time, measured 2026-10-25 on a fresh
GitHub `ubuntu-latest` runner (`.github/workflows/clean-install.yml`, run 40148539299) against the
published `latest`, `ghcr.io/keyxmakerx/fathom-server@sha256:f176a05c…`:

```
step               took      at
.env                 0s       0s     cp .env.example .env, the two lines set
pull                10s      10s     docker compose pull, from cold
healthy             12s      22s     docker compose up -d --wait
answering            0s      22s     /health and the client on the published port
first sign-in        0s      22s     setup password redeemed over HTTP, signed request answered
```

Times are whole seconds, so a step under one second reads 0s. Not counted: your own reading and
typing on the five setup screens, and the authenticator scan; nor a slower link than a GitHub
runner's for the pull. The same workflow runs after every publish from main against that exact
build and writes its times to the run's summary page. On your own machine, from a fresh checkout:
`./scripts/timed-clean-install.sh you@example.com` (it refuses an existing `.env` or `fathom_`
volumes, and leaves the stack running; add `--down` to remove it after).

**If a pull is refused, the package is private.** GitHub's documentation says a package first
published under a personal account is private whatever the repository's visibility ("Configuring
a package's access control and visibility", read 2026-09-19); in practice the first publish on
2026-09-19 came out public. Should a pull ever be refused, either make the package public from
its page under the repository's Packages (not reversible) or `docker login ghcr.io` with a
personal access token that can read packages.

**Backups and everything after.** `docs/OPERATING.md`.

## Running more than one server

For failover or load, run two or more Fathom servers against **one** PostgreSQL and point your
proxy at all of them. Nothing a request needs is held in one server: sessions, single-use nonces
and sign-in limits are rows in the database, and live changes reach every server through
PostgreSQL's `NOTIFY` (ADR-0063), as do the who's-here dots and pointers since 2026-10-27. **No
sticky sessions are needed**; round robin is fine, and the long-lived live stream may land on a
different server from the edits it carries.

What each server must share with the others:

- **The same keys.** Every server reads the same `master.key`, `chain.key`, `backup.key` and
  `vault.key`, and the same database passwords. In Compose that is the one `keys` volume; on
  several hosts, give each the same files (read-only), or use `command://` or `env://` from a
  secret manager (`docs/OPERATING.md`, "The key file"). A server with a different master key
  refuses to start and names both key ids.
- **The same firmware folder**, if firmware is on (`FATHOM_FIRMWARE_DIR`): a shared volume or
  network share. A server with its own folder cannot hand out an image another server staged.
- **The same environment**, in particular `FATHOM_TRUSTED_PROXIES`, `FATHOM_ADMIN_HOSTS` and
  `FATHOM_ADMIN_SOURCES`, so that every server reads the same client address and confines the
  console the same way.

What sorts itself out:

- **Migrations** run under an advisory lock, so servers starting together take turns.
- **The audit feed** (`FATHOM_AUDIT_SYSLOG`) is sent by one server at a time: whichever holds
  its lock in PostgreSQL. If that server stops, another takes over within five seconds. A
  takeover can send the last batch twice; the far end sees the same `seq` again, never a gap.
- **The backup service** is one container beside the database, not one per server.

What stays per server, and is fine that way: the cache of open designs (rebuilt from the database
when a server meets a design for the first time), and the live limits (50 open streams per design,
8 per account), which count per server.

**One host, Compose.** The `server` service publishes a fixed port, so `--scale` needs a range:
`FATHOM_PORT=8080-8081 docker compose up -d --scale server=2`, and point the proxy at both ports.
Or leave the port unpublished, put the proxy on the stack's network, and let it balance across the
service name. Two servers on one host protect against a crashed process, not a dead host.

**Several hosts.** Run the server image on each, with `DATABASE_URL` pointing at the shared
database, and the keys and firmware shared as above. Run `backup` once, next to the database.

**The database is the one thing that must not fail.** Fathom needs one writable PostgreSQL (18 in
Compose; 16 is what CI tests against). For high availability use what your platform already runs:
a managed PostgreSQL with automatic failover, or Patroni with a floating address in front. On
failover every server's connections drop; the pool reconnects, the live listener reconnects (and
every open stream re-reads what it may have missed), and the audit lock is taken again. If you put
PgBouncer in front, use **session** pooling: `LISTEN` and the audit lock live on a connection and
do not survive transaction pooling. Streaming replicas are standbys only; Fathom does not read
from them.

## What does not work yet

`docs/STATE.md` is the page of record. Headline gaps:

- **Private notes are not built.** Device logins have the vault (ADR-0071, `docs/OPERATING.md`);
  a note is seen by everyone who can read the design.
- **Little is emailed.** With mail set up, Fathom sends a password reset, an invitation link a
  Steward ticks to mail, and work, order and security notices (ADR-0085, ADR-0106); the two-operator
  interlock on settings refuses correctly but notifies nobody.
- **Devices are read only when a person starts it.** Fathom reads a device over SNMPv3 or SSH, read-only (ADR-0082), with logins from the vault. Everything else comes from pasted text, through the redaction gate.
- **The audit trail is unwitnessed** unless you set `FATHOM_AUDIT_SYSLOG`. Without it, entries are
  sealed and stored and nothing outside the machine holds a copy; the server says so at startup.
