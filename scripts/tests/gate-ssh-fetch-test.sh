#!/bin/sh
# Tests scripts/gate-ssh-fetch.sh against the ways a pin can move: each case changes one thing in a copy
# of the add-on's folder and the gate must refuse it; the untouched folder must pass.
set -eu
here=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fails=0

run_case() { # name, expected (pass|fail), file, sed-expression (or ''), and 'repin' to re-pin after the change
  name=$1; want=$2; file=$3; expr=$4; repin=${5:-}
  rm -rf "$work/r"; mkdir -p "$work/r/deploy" "$work/r/scripts"
  cp -R "$here/deploy/ssh-fetch" "$work/r/deploy/ssh-fetch"; cp "$here/scripts/gate-ssh-fetch.sh" "$work/r/scripts/"
  if [ -n "$expr" ]; then sed -i "$expr" "$work/r/deploy/ssh-fetch/$file"; fi
  if [ "$repin" = repin ]; then (cd "$work/r" && ./scripts/gate-ssh-fetch.sh --repin >/dev/null); fi
  if (cd "$work/r" && ./scripts/gate-ssh-fetch.sh >/dev/null 2>&1); then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name (wanted $want, got $got)"; fails=1; fi
}

run_case "untouched" pass Dockerfile ''
# Changed without re-pinning: the hashes catch every one of these, whatever the line says.
run_case "base digest moved in the Dockerfile" fail Dockerfile 's/^FROM \(.*\)@sha256:faa19/FROM \1@sha256:0aa19/'
run_case "OpenSSH version moved" fail Dockerfile 's/^ARG OPENSSH_VERSION=.*/ARG OPENSSH_VERSION=1:10.0p1-7+deb13u5/'
run_case "password auth turned on ABOVE the no (the first value wins)" fail sshd_config '1i PasswordAuthentication yes'
run_case "a second FROM (Alpine) added" fail Dockerfile '$a FROM alpine'
run_case "the helper changed by one character" fail fathom-grants.sh 's/^SESSION_CAP=5/SESSION_CAP=6/'
run_case "the entrypoint changed" fail entrypoint.sh '$a echo hi'
run_case "the library changed" fail lib.sh '$a :'
run_case "the pin record itself loses a line" fail PINNED.sha256 '/lib.sh/d'
# Re-pinned (a deliberate change that skips the review): the readable checks still hold the line.
run_case "digest record moved alone" fail BASE_IMAGE_DIGEST.txt 's/faa19/0aa19/' repin
run_case "digest moved in the Dockerfile, re-pinned" fail Dockerfile 's/^FROM \(.*\)@sha256:faa19/FROM \1@sha256:0aa19/' repin
run_case "OpenSSH version moved, re-pinned" fail Dockerfile 's/^ARG OPENSSH_VERSION=.*/ARG OPENSSH_VERSION=1:10.0p1-7+deb13u5/' repin
run_case "base is not Debian trixie-slim, re-pinned" fail Dockerfile 's/^FROM debian:trixie-slim/FROM alpine/' repin
run_case "a second FROM, re-pinned" fail Dockerfile '$a FROM alpine' repin
run_case "GSSAPI turned on, re-pinned" fail sshd_config 's/^GSSAPIAuthentication no/GSSAPIAuthentication yes/' repin
run_case "compression turned on, re-pinned" fail sshd_config 's/^Compression no/Compression yes/' repin
run_case "tunnelling allowed, re-pinned" fail sshd_config 's/^PermitTunnel no/PermitTunnel yes/' repin
run_case "forwarding allowed, re-pinned" fail sshd_config 's/^DisableForwarding yes/DisableForwarding no/' repin
run_case "SFTP no longer read-only, re-pinned" fail sshd_config 's/internal-sftp -R/internal-sftp/' repin
run_case "password auth on globally, re-pinned" fail sshd_config 's/^PasswordAuthentication no/PasswordAuthentication yes/' repin
run_case "a harmless change that is re-pinned passes (the pin is a tripwire, not a lock)" pass entrypoint.sh '$a # a comment' repin
exit "$fails"
