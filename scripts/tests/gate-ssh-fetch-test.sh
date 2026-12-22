#!/bin/sh
# Tests scripts/gate-ssh-fetch.sh against the ways a pin can move: each case changes one thing in a copy
# of the add-on's folder and the gate must refuse it; the untouched folder must pass.
set -eu
here=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fails=0

run_case() { # name, expected (pass|fail), sed-expression (or '') and file
  name=$1; want=$2; file=$3; expr=$4
  rm -rf "$work/r"; mkdir -p "$work/r/deploy" "$work/r/scripts"
  cp -R "$here/deploy/ssh-fetch" "$work/r/deploy/ssh-fetch"; cp "$here/scripts/gate-ssh-fetch.sh" "$work/r/scripts/"
  if [ -n "$expr" ]; then sed -i "$expr" "$work/r/deploy/ssh-fetch/$file"; fi
  if (cd "$work/r" && ./scripts/gate-ssh-fetch.sh >/dev/null 2>&1); then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name (wanted $want, got $got)"; fails=1; fi
}

run_case "untouched" pass Dockerfile ''
run_case "base digest moved in the Dockerfile" fail Dockerfile 's/^FROM \(.*\)@sha256:faa19/FROM \1@sha256:0aa19/'
run_case "digest record moved alone" fail BASE_IMAGE_DIGEST.txt 's/faa19/0aa19/'
run_case "OpenSSH version moved" fail Dockerfile 's/^ARG OPENSSH_VERSION=.*/ARG OPENSSH_VERSION=1:10.0p1-7+deb13u5/'
run_case "base is not Debian trixie-slim" fail Dockerfile 's/^FROM debian:trixie-slim/FROM alpine/'
run_case "GSSAPI turned on" fail sshd_config 's/^GSSAPIAuthentication no/GSSAPIAuthentication yes/'
run_case "compression turned on" fail sshd_config 's/^Compression no/Compression yes/'
run_case "tunnelling allowed" fail sshd_config 's/^PermitTunnel no/PermitTunnel yes/'
run_case "forwarding allowed" fail sshd_config 's/^DisableForwarding yes/DisableForwarding no/'
run_case "SFTP no longer read-only" fail sshd_config 's/internal-sftp -R/internal-sftp/'
run_case "password auth on globally" fail sshd_config 's/^PasswordAuthentication no/PasswordAuthentication yes/'
exit "$fails"
