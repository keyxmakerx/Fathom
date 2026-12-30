# fathom-server — `43` §5.4's posture, built for `49` §5's architecture.
#
# TWO STAGES, AND THE SECOND ONE HAS NOTHING IN IT. The runtime image is
# distroless: no shell, no package manager, no curl. That is why the binary
# carries its own `healthcheck` subcommand (see `src/healthcheck.rs`) — adding
# curl to a production image so a probe can run would put a network tool in the
# container to solve a problem the binary can solve in forty lines.
#
# EVERY IMAGE IS PINNED BY DIGEST, NEVER BY TAG. `35` §7.4: the digest is the
# artifact; the tag is a pointer. Digests read 2026-09-03. Changing one is a
# deliberate act, and it shows up in a diff.

# ---- toolchain --------------------------------------------------------
# Shared by every Rust stage below (`build`, native, and `wasm-build`, for the
# browser engine) so the CA-trust and toolchain-version setup is written once.
FROM rust@sha256:cf09adf8c3ebaba10779e5c23ff7fe4df4cccdab8a91f199b0c142c53fef3e1a AS toolchain

# The BASE IMAGE IS the pinned toolchain -- `rust:1.94.1-slim` is 1.94.1, the
# same version `rust-toolchain.toml` pins -- so this says so and rustup stops
# there rather than going to the network to resolve one on its own. Pinning
# the digest above and then downloading a toolchain at build time would also
# make the build depend on rust-lang.org being reachable, which is one more
# thing between a checkout and a binary. `wasm-build` below still adds the
# `wasm32-unknown-unknown` target explicitly, on top of this same pinned
# toolchain, rather than let rustup fetch it from `rust-toolchain.toml`'s
# `targets` line on its own.
#
# **If this version and rust-toolchain.toml's ever disagree, the build is
# wrong**, and the check below is what says so rather than silently building
# with whichever one won.
ENV RUSTUP_TOOLCHAIN=1.94.1

# An enterprise network that re-terminates TLS at an egress proxy is the normal
# case in the environments this product is deployed into, not an exception --
# and without its CA, `cargo` inside this stage cannot reach crates.io and the
# build dies with `invalid peer certificate: UnknownIssuer`, which reads like a
# broken Dockerfile rather than a trust setting. Drop the certificates in
# `deploy/ca/`; see the README there for what this does and does not widen.
#
# BUILDER STAGE ONLY. The runtime image below is distroless and carries the
# binary and nothing else, so nothing here reaches the running server.
COPY deploy/ca/ /usr/local/share/ca-certificates/fathom-extra/
RUN if ls /usr/local/share/ca-certificates/fathom-extra/*.crt > /dev/null 2>&1; then \
        update-ca-certificates; \
    else \
        echo "no extra CA certificates; using the image's trust store"; \
    fi

WORKDIR /src
COPY . .

RUN pinned=$(grep -E '^channel' rust-toolchain.toml | sed 's/.*"\(.*\)".*/\1/') && \
    if [ "$pinned" != "$RUSTUP_TOOLCHAIN" ]; then \
        echo "rust-toolchain.toml pins $pinned; this image is $RUSTUP_TOOLCHAIN" >&2; \
        echo "Update the FROM digest and RUSTUP_TOOLCHAIN together." >&2; \
        exit 1; \
    fi && rustc --version

# ---- build (native, fathom-server) ---------------------------------------
FROM toolchain AS build

# --locked, always. ADR-0032 §4: a cargo command without it may rewrite
# Cargo.lock, and a build that resolves its own dependencies is a build that
# ships something nobody reviewed.
#
# --profile server, not --release: the workspace release profile is tuned for
# the WASM module and sets panic = "abort", which would turn one panicking
# request into a whole-server outage. See the comment on [profile.server] in
# the workspace Cargo.toml.
# The commit and its date, stamped into the binary for "About this Fathom" (cards r134 and r135,
# `crates/fathom-server/src/about.rs` reads them with `option_env!`). `publish.yml` passes them;
# a local `docker compose build` leaves them empty and About says "a development build".
ARG FATHOM_COMMIT=
ARG FATHOM_BUILT=
RUN cargo build --locked --profile server -p fathom-server

# A directory for the runtime stage to copy, and the reason it is made HERE,
# in the `build` stage the runtime stage copies from: the runtime image is
# distroless, so there is no shell to `mkdir` with. It sat in `wasm-build`
# until 2026-09-19, and the first real build (CI's `compose` job) failed on
# `COPY --from=build`, which had never been run before that day. See
# the `COPY` that uses it below for what it is for. The README is not
# decoration -- it is the one thing an operator finds if they go looking in the
# volume before the server has written anything, and a `COPY` of a genuinely
# empty directory is a thing not every builder agrees about.
RUN mkdir -p /bootstrap-seed && \
    printf '%s\n' \
      "This volume holds ONE file: the enrolment token for the first operator," \
      "written at first start (admin design 6.3) as first-operator-token." \
      "" \
      "It is a bearer secret. Read it, redeem it in a browser, delete it." \
      "If it is gone and nobody has enrolled a key yet, run:" \
      "" \
      "    docker compose run --rm server reissue-bootstrap-token" \
      "" \
      "Once any operator key is enrolled that command refuses, by design." \
      > /bootstrap-seed/README
# The firmware store's seed (ADR-0045), made here for the same reason.
RUN mkdir -p /firmware-seed && \
    printf '%s\n' "Staged firmware images (ADR-0045). Fathom writes them; switches fetch them." \
      > /firmware-seed/README
# The SCP/SFTP add-on's spool (docs/SSH-FETCH.md): grants Fathom writes for the sidecar. Empty and unused
# unless the `ssh-fetch` profile runs; owned by 65532 for the same reason as the two above.
RUN mkdir -p /ssh-spool-seed && \
    printf '%s\n' "SCP/SFTP grants Fathom writes for the ssh-fetch sidecar. Short-lived; removed when a grant ends." \
      > /ssh-spool-seed/README
# The backups volume's seed (ADR-0070), for the same reason again.
RUN mkdir -p /passbolt-seed && \
    printf '%s\n' "The Passbolt helper's socket (ADR-0071 part four). Nothing else is kept here." \
      > /passbolt-seed/README
RUN mkdir -p /backups-seed && \
    printf '%s\n' "Nightly Fathom data files (ADR-0070). No key is kept here; the keys file goes elsewhere." \
      > /backups-seed/README


# ---- wasm-build (the browser engine, ADR-0052 §1) ------------------------
# `scripts/build-wasm.sh` in miniature: that script is for a developer's own
# checkout (it writes into `client/public/engine/`, gitignored, and is not
# itself invoked here because there is no host checkout inside this stage to
# write into) -- same command, same target, so the artifact this image ships
# is the one that script also produces, never a second recipe for it.
FROM toolchain AS wasm-build
RUN rustup target add wasm32-unknown-unknown
RUN cargo build --release --locked -p fathom-wasm --target wasm32-unknown-unknown

# ---- client build -------------------------------------------------------
# Owner: this stack served no client at all until this stage existed --
# `compose.yaml` brought up a server and a proxy with nothing for the
# proxy to serve except the API. This builds the client the same way
# `docs/RUNNING-IT.md`'s "from source" section does: `npm ci`, the wasm
# engine staged into `client/public/engine/` (below), then `npm run build`,
# into `client/dist`.
#
# Digest read 2026-09-19 from `registry-1.docker.io/v2/library/node/manifests/22-slim`
# (the `docker-content-digest` response header on a manifest-list GET,
# authenticated the way `docker pull` itself does) -- 22 is the current Node
# LTS line. Pinned by digest, never by tag, for the identical reason every
# other `FROM` in this file is (see the file header): the digest is the
# artifact, the tag is a pointer.
FROM node@sha256:f1127b82781601ca2a57c96811cf6be9da3d1f77d58ec13bab49e5f79cf8c84c AS client-build

# `COPY . .` at `/src`, not a hand-picked file list: `client/src/index.css`
# imports `../../design/tokens.css` (`client/vite.config.ts`'s own comment
# names it), so the client's build needs the repository root beside it, not
# just `client/`. The Rust build stage above makes the identical choice for
# the identical reason -- one checkout, copied whole, rather than a file list
# that silently drifts from what the build actually reads.
WORKDIR /src
COPY . .
WORKDIR /src/client

# `ci`, never `install`: a build that resolves its own client dependency
# versions is the same objection ADR-0032 §4 makes of a cargo build run
# without `--locked` -- `package-lock.json` is what was reviewed, and `ci`
# refuses to touch it. `client/package.json` names no new package for this
# change to have reviewed; it is `react`, `react-dom` and `@xyflow/react`,
# already in the tree.
# `--ignore-scripts` as `docs/RUNNING-IT.md` insists for a developer's
# machine, and for the same reason here, where the result is the published
# image: no package's install script runs in this build.
RUN npm ci --ignore-scripts

# `scripts/build-wasm.sh`'s destination, staged from `wasm-build` above
# rather than left for `npm run build` to discover missing: without this,
# `client/src/engine/wasm.ts`'s fetch of `/engine/fathom_wasm.wasm` 404s at
# runtime and the paste box and config drawer refuse every input, closed
# (`client/src/components/design/DesignPlace.tsx`'s own `Engine.init()`
# catch) -- a dead feature, not a leak, but dead all the same, and `vite
# build` has no way to notice a public/ file that was never staged.
COPY --from=wasm-build /src/target/wasm32-unknown-unknown/release/fathom_wasm.wasm /src/client/public/engine/fathom_wasm.wasm

# The same commit, so the page can tell whether it and the server are the same build (About's
# second self-test). Vite exposes `VITE_`-prefixed variables to the client as
# `import.meta.env.VITE_FATHOM_COMMIT`.
ARG FATHOM_COMMIT=
ENV VITE_FATHOM_COMMIT=${FATHOM_COMMIT}
RUN npm run build

# ---- backup -----------------------------------------------------------
# The nightly backup service (ADR-0070, `deploy/backup-loop.sh`). The server
# image is distroless and has no `pg_dump`, and the `db` image is Alpine (musl,
# checked 2026-10-25: `ldd --version` reports musl libc 1.2.6), where this glibc
# binary cannot run. So: the postgres image's Debian 13 variant, the same
# PostgreSQL 18.6 as `db` (a `pg_dump` must be at least the server's version),
# glibc 2.41 like the build stage, plus the binary. Tag `18.6-trixie`, digest
# read from Docker Hub 2026-10-25. Placed before `server` so that `server` stays
# the last stage, which is what an unqualified `docker build .` produces.
FROM postgres@sha256:edb0c08dc33befd0262ab3b5cf1c4f3f8cfd8b09e88c05b45adee29d6761ddb6 AS backup
COPY --from=build /src/target/server/fathom-server /usr/local/bin/fathom-server
COPY deploy/backup-loop.sh /usr/local/bin/backup-loop.sh
# The backups volume's mount point, owned by the server's uid so a fresh named
# volume inherits it (the same reason as the bootstrap directory below).
RUN mkdir -p /var/lib/fathom/backups && chown 65532:65532 /var/lib/fathom/backups \
    && chmod 0755 /usr/local/bin/backup-loop.sh
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/backup-loop.sh"]

# ---- run --------------------------------------------------------------
# Named `server` (not left anonymous) because this Dockerfile now builds
# more than one final image from one file -- `compose.yaml` names
# this stage with `target: server` for exactly that reason, so that adding
# the stages below can never silently change what an unqualified
# `docker build .` produces.
# debian13, not debian12, since 2026-09-19: the build stage's pinned `rust`
# image is `1.94.1-slim-trixie` (Debian 13, glibc 2.41 -- Docker Hub tag
# listing read that day), so the binary it produces asks the runtime for a
# glibc at least that new. The first real start of this stack (CI's
# `compose` job) died on `GLIBC_2.39' not found` against the Debian 12
# runtime that was here. The two FROM lines must move together: a newer
# Debian in `rust` needs at least as new a Debian here. Digest read from
# gcr.io's manifest for `cc-debian13:latest`, 2026-09-19.
FROM gcr.io/distroless/cc-debian13@sha256:4594d59540d1948417f6ca2829ddd9294493a7c68b7528f4dd459de7f203a750 AS server

COPY --from=build /src/target/server/fathom-server /fathom-server

# The schema/ tree, at a fixed absolute path — NOT embedded in the binary.
# `main.rs` loaded it from `"schema"`, relative to the working directory; this
# stage copies only the binary, so a container run from anywhere but a
# checkout crash-looped on exit 7 with no `schema/` beside it and no override
# to point elsewhere (Finding 1). Copied from the build stage's checkout
# rather than the host context directly, so it is exactly the tree that was
# built against, byte for byte — the same reason the binary itself is copied
# `--from=build` rather than rebuilt here.
#
# Not compiled in: the crates that embed a tree in the binary are external
# dependencies, and 49 §20's dependency budget is guarded deliberately (see
# `crates/fathom-server/Cargo.toml`'s own comments on that budget) — a schema
# update should not require a new binary.
COPY --from=build /src/schema /schema
ENV FATHOM_SCHEMA_ROOT=/schema

# `corpus/`, beside `schema/`, for the SAME reason `schema/` is copied above
# rather than embedded: `main.rs` (~L513) loads the equipment catalogue from
# `FATHOM_SCHEMA_ROOT`'s PARENT, expecting `corpus/catalogue/` to sit next to
# `schema/` there (`design_api::load_catalogue`'s own doc). Without this line
# the schema tree loads, the catalogue does not, and the process refuses to
# start with a catalogue error naming the missing directory -- found running
# `compose.yaml` rather than reading it, same as the note above this
# one.
COPY --from=build /src/corpus /corpus

# The web client, built by the `client build` stage above and served by the
# binary itself (`src/client.rs`, 2026-09-20). Until this date a separate
# Caddy image carried these files and terminated TLS in front; now the stack
# is one published port behind the operator's own reverse proxy, like every
# other service they run, and HTTPS is that proxy's job.
COPY --from=client-build /src/client/dist /srv/www
ENV FATHOM_CLIENT_ROOT=/srv/www

# THE ONE PATH THIS SERVER WRITES, and the one reason this image is not
# entirely read-only. Admin design §6.3's first start mints the first operator
# and writes their single-use enrolment token to a file for a human to read;
# `FATHOM_BOOTSTRAP_TOKEN_FILE` names where. It is NOT in the key volume --
# that volume is mounted read-only on the server, deliberately, and deriving
# this path from the master key's is what stopped `compose.yaml` from
# ever completing a first start (see its header).
#
# **Owned by 65532 here so that the named volume inherits it.** Docker seeds a
# fresh named volume from whatever is at the mount point in the image,
# ownership included; a mount point that does not exist in the image is created
# root-owned, and this container does not run as root, so the server could not
# create the file at all. `--chown` on `COPY` is how a distroless stage sets
# ownership without a shell to `chown` with.
COPY --from=build --chown=65532:65532 /bootstrap-seed /var/lib/fathom/bootstrap
ENV FATHOM_BOOTSTRAP_TOKEN_FILE=/var/lib/fathom/bootstrap/first-operator-token
# The second writable path: staged firmware images, owned by 65532 for the same
# reason. The server uses it unless FATHOM_FIRMWARE_DIR names another or FATHOM_FIRMWARE=off.
COPY --from=build --chown=65532:65532 /firmware-seed /var/lib/fathom/firmware
COPY --from=build --chown=65532:65532 /ssh-spool-seed /var/lib/fathom/ssh-spool
# The backups volume's mount point (ADR-0070), read-only here, owned by 65532
# for the same reason: whichever container mounts a fresh named volume first
# seeds its ownership, and the backup service, which writes it, is not root.
COPY --from=build --chown=65532:65532 /backups-seed /var/lib/fathom/backups
# The Passbolt helper's socket directory, read-only here and owned by 65532 for the same
# reason: the optional `passbolt-helper` service (compose profile `passbolt`) makes its socket
# in it, and either container may be the one that seeds a fresh volume.
COPY --from=build --chown=65532:65532 /passbolt-seed /run/fathom-passbolt

# 65532:65532 is distroless's `nonroot`. The compose file says so as well; both
# say it so that neither alone is load-bearing.
USER 65532:65532

EXPOSE 8080
ENTRYPOINT ["/fathom-server"]

