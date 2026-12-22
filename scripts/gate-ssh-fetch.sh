#!/bin/sh
# The SCP/SFTP add-on's pins (director's package check, 2026-12-21; docs/SSH-FETCH.md).
#
# Fails when the add-on's base image or OpenSSH package moves without the record moving with it, or when
# a config mitigation the package check relied on is gone. It reads text only, so it needs no Docker.
#   --build   also builds the image and runs deploy/ssh-fetch/test/inside.sh inside it (CI; needs Docker)
#
# To move a pin on purpose: change the Dockerfile and the record together, re-read the package's security
# tracker for the new version, and say so in the pull request.
#
# POSIX sh. Run from the repository root.

set -eu

D=deploy/ssh-fetch
CLEARED_OPENSSH='1:10.0p1-7+deb13u4'
fail=0
bad() { echo "FAIL: $*" >&2; fail=1; }

# Base image: the Dockerfile's digest is the recorded one, and the base is Debian trixie-slim (not Alpine).
recorded=$(tr -d ' \n' < "$D/BASE_IMAGE_DIGEST.txt")
from=$(sed -n 's/^FROM debian:trixie-slim@\(sha256:[0-9a-f]\{64\}\)$/\1/p' "$D/Dockerfile")
[ -n "$from" ] || bad "Dockerfile does not start FROM debian:trixie-slim@sha256:<digest>"
[ "$from" = "$recorded" ] || bad "Dockerfile digest ($from) is not the recorded one ($recorded)"

# Package: the cleared OpenSSH version, for both packages that are installed.
arg=$(sed -n 's/^ARG OPENSSH_VERSION=\(.*\)$/\1/p' "$D/Dockerfile")
[ "$arg" = "$CLEARED_OPENSSH" ] || bad "OPENSSH_VERSION is '$arg', the cleared one is '$CLEARED_OPENSSH'"
grep -q 'openssh-server="${OPENSSH_VERSION}"' "$D/Dockerfile" || bad "openssh-server is not installed at OPENSSH_VERSION"
grep -q 'openssh-client="${OPENSSH_VERSION}"' "$D/Dockerfile" || bad "openssh-client is not installed at OPENSSH_VERSION"

# Config mitigations the package check relied on.
for line in 'GSSAPIAuthentication no' 'Compression no' 'PermitTunnel no' 'DisableForwarding yes' \
    'PasswordAuthentication no' 'Subsystem sftp internal-sftp -R'; do
  grep -qx "$line" "$D/sshd_config" || bad "sshd_config lacks the line: $line"
done

if [ "$fail" -ne 0 ]; then exit 1; fi
echo "ssh-fetch pins: ok (debian:trixie-slim $recorded, openssh $CLEARED_OPENSSH)"

if [ "${1:-}" = "--build" ]; then
  docker build -t fathom-ssh-fetch:ci "$D"
  got=$(docker run --rm --entrypoint dpkg-query fathom-ssh-fetch:ci -W -f '${Version}' openssh-server)
  [ "$got" = "$CLEARED_OPENSSH" ] || { echo "FAIL: the built image has openssh-server $got" >&2; exit 1; }
  docker run --rm -v "$PWD/$D/test:/t:ro" --entrypoint /bin/bash fathom-ssh-fetch:ci /t/inside.sh
fi
