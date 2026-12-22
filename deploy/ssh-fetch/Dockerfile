# The opt-in SCP/SFTP firmware add-on (compose profile `ssh-fetch`, off by default). An OpenSSH server
# that serves ONE staged image, read-only, to a one-time account per grant, from the addresses the
# maintenance names. It holds no database access, no tenant key and no login to Fathom: Fathom writes
# grants into a spool directory and this container's helper reads them. It runs on the host's network, so
# it can reach whatever the host can, Fathom's port included (docs/SSH-FETCH.md says so plainly).
#
# Base and package are pinned (director's package check, 2026-12-21). BASE_IMAGE_DIGEST.txt records the
# digest; scripts/gate-ssh-fetch.sh fails CI if the Dockerfile and that file disagree, the package
# version is not the cleared one, or any file in this folder that decides what the container does has
# changed from the hashes in PINNED.sha256 (re-pin on purpose with `scripts/gate-ssh-fetch.sh --repin`).
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

ARG OPENSSH_VERSION=1:10.0p1-7+deb13u4

# openssh-client gives ssh-keygen (fingerprint); procps gives pgrep and pkill; passwd gives useradd and
# chpasswd (already in the base). Nothing else.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      openssh-server="${OPENSSH_VERSION}" openssh-client="${OPENSSH_VERSION}" procps \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system fathomfetch \
 && mkdir -p /etc/ssh/fathom.d /etc/ssh/hostkeys /run/sshd /srv/sftp /srv/fetch /run/fathom-proto /spool /run/fathom-info /srv/images \
 && chmod 0755 /srv/sftp /srv/fetch /run/fathom-info \
 && rm -f /etc/ssh/ssh_host_*_key /etc/ssh/ssh_host_*_key.pub

COPY sshd_config /etc/ssh/sshd_config
COPY lib.sh /usr/local/lib/fathom-ssh-lib.sh
COPY fathom-grants.sh /usr/local/bin/fathom-grants.sh
COPY entrypoint.sh /usr/local/bin/entrypoint.sh
# The shipped config must be one sshd accepts: checked here with a throwaway host key, and a failure fails
# the build (it used to be `|| true`, which checked nothing).
RUN chmod 0644 /etc/ssh/sshd_config /usr/local/lib/fathom-ssh-lib.sh \
 && chmod 0755 /usr/local/bin/fathom-grants.sh /usr/local/bin/entrypoint.sh \
 && ssh-keygen -q -t ed25519 -N '' -f /etc/ssh/hostkeys/ssh_host_ed25519_key \
 && sshd -t -f /etc/ssh/sshd_config \
 && rm -f /etc/ssh/hostkeys/ssh_host_ed25519_key /etc/ssh/hostkeys/ssh_host_ed25519_key.pub

# The port is FATHOM_SSH_FETCH_PORT (default 2222), read by the entrypoint; the container uses the host's
# network (compose.yaml says why), so nothing is published from here.
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
