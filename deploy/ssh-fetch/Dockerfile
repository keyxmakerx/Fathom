# The opt-in SCP/SFTP firmware add-on (compose profile `ssh-fetch`, off by default). An OpenSSH server
# that serves ONE staged image, read-only, to a one-time account per grant, from the addresses the
# maintenance names. It holds no database access, no tenant key and no network path to Fathom: Fathom
# writes grants into a spool directory and this container's helper reads them (docs/SSH-FETCH.md).
#
# Base and package are pinned (director's package check, 2026-12-21). BASE_IMAGE_DIGEST.txt records the
# digest; scripts/gate-ssh-fetch.sh fails CI if the Dockerfile and that file disagree or the package
# version is not the cleared one.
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
COPY fathom-grants.sh /usr/local/bin/fathom-grants.sh
COPY entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 0644 /etc/ssh/sshd_config && chmod 0755 /usr/local/bin/fathom-grants.sh /usr/local/bin/entrypoint.sh \
 && sshd -t -f /etc/ssh/sshd_config -o HostKey=/dev/null 2>/dev/null || true

EXPOSE 2222
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
