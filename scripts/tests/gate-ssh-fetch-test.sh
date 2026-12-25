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
  rm -rf "$work/r"; mkdir -p "$work/r/deploy" "$work/r/scripts"; cp "$here/compose.yaml" "$work/r/compose.yaml"
  cp -R "$here/deploy/ssh-fetch" "$work/r/deploy/ssh-fetch"; cp "$here/scripts/gate-ssh-fetch.sh" "$work/r/scripts/"
  if [ -n "$expr" ]; then sed -i "$expr" "$work/r/$file"; fi
  if [ "$repin" = repin ]; then (cd "$work/r" && ./scripts/gate-ssh-fetch.sh --repin >/dev/null); fi
  # The compose renders take half a minute; a case that does not touch compose files does not need them (the one
  # case "compose renders" below runs them on the untouched tree).
  skip=1; case $file in compose.yaml) skip= ;; esac
  if (cd "$work/r" && env ${skip:+-u CI} FATHOM_GATE_TESTING_SKIP_RENDER=$skip ./scripts/gate-ssh-fetch.sh >/dev/null 2>&1); then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name (wanted $want, got $got)"; fails=1; fi
}

# run_extra NAME WANT FILE CONTENT: the same, with one more file added at the repo root (an override, say).
run_extra() {
  name=$1; want=$2; file=$3; content=$4
  rm -rf "$work/r"; mkdir -p "$work/r/deploy" "$work/r/scripts"; cp "$here/compose.yaml" "$work/r/compose.yaml"
  cp -R "$here/deploy/ssh-fetch" "$work/r/deploy/ssh-fetch"; cp "$here/scripts/gate-ssh-fetch.sh" "$work/r/scripts/"
  printf '%s\n' "$content" >"$work/r/$file"
  if (cd "$work/r" && ./scripts/gate-ssh-fetch.sh >/dev/null 2>&1); then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name (wanted $want, got $got)"; fails=1; fi
}

run_case "untouched" pass deploy/ssh-fetch/Dockerfile ''
run_case "compose renders pass on the untouched tree" pass compose.yaml ''
# Changed without re-pinning: the hashes catch every one of these, whatever the line says.
run_case "base digest moved in the Dockerfile" fail deploy/ssh-fetch/Dockerfile 's/^FROM \(.*\)@sha256:faa19/FROM \1@sha256:0aa19/'
run_case "OpenSSH version moved" fail deploy/ssh-fetch/Dockerfile 's/^ARG OPENSSH_VERSION=.*/ARG OPENSSH_VERSION=1:10.0p1-7+deb13u5/'
run_case "password auth turned on ABOVE the no (the first value wins)" fail deploy/ssh-fetch/sshd_config '1i PasswordAuthentication yes'
run_case "a second FROM (Alpine) added" fail deploy/ssh-fetch/Dockerfile '$a FROM alpine'
run_case "the helper changed by one character" fail deploy/ssh-fetch/fathom-grants.sh 's/^SESSION_CAP=5/SESSION_CAP=6/'
run_case "the entrypoint changed" fail deploy/ssh-fetch/entrypoint.sh '$a echo hi'
run_case "the library changed" fail deploy/ssh-fetch/lib.sh '$a :'
run_case "the pin record itself loses a line" fail deploy/ssh-fetch/PINNED.sha256 '/lib.sh/d'
# Re-pinned (a deliberate change that skips the review): the readable checks still hold the line.
run_case "digest record moved alone" fail deploy/ssh-fetch/BASE_IMAGE_DIGEST.txt 's/faa19/0aa19/' repin
run_case "digest moved in the Dockerfile, re-pinned" fail deploy/ssh-fetch/Dockerfile 's/^FROM \(.*\)@sha256:faa19/FROM \1@sha256:0aa19/' repin
run_case "OpenSSH version moved, re-pinned" fail deploy/ssh-fetch/Dockerfile 's/^ARG OPENSSH_VERSION=.*/ARG OPENSSH_VERSION=1:10.0p1-7+deb13u5/' repin
run_case "base is not Debian trixie-slim, re-pinned" fail deploy/ssh-fetch/Dockerfile 's/^FROM debian:trixie-slim/FROM alpine/' repin
run_case "a second FROM, re-pinned" fail deploy/ssh-fetch/Dockerfile '$a FROM alpine' repin
run_case "GSSAPI turned on, re-pinned" fail deploy/ssh-fetch/sshd_config 's/^GSSAPIAuthentication no/GSSAPIAuthentication yes/' repin
run_case "compression turned on, re-pinned" fail deploy/ssh-fetch/sshd_config 's/^Compression no/Compression yes/' repin
run_case "tunnelling allowed, re-pinned" fail deploy/ssh-fetch/sshd_config 's/^PermitTunnel no/PermitTunnel yes/' repin
run_case "forwarding allowed, re-pinned" fail deploy/ssh-fetch/sshd_config 's/^DisableForwarding yes/DisableForwarding no/' repin
run_case "SFTP no longer read-only, re-pinned" fail deploy/ssh-fetch/sshd_config 's/internal-sftp -R/internal-sftp/' repin
run_case "password auth on globally, re-pinned" fail deploy/ssh-fetch/sshd_config 's/^PasswordAuthentication no/PasswordAuthentication yes/' repin
# compose.yaml's privileges: the gate reads them, with no re-pin involved.
run_case "DAC_READ_SEARCH given back" fail compose.yaml 's/cap_add: \[SETUID/cap_add: [DAC_READ_SEARCH, SETUID/'
run_case "CAP_CHOWN added" fail compose.yaml 's/SYS_CHROOT, KILL\]/SYS_CHROOT, KILL, CHOWN]/'
run_case "the group_add lost" fail compose.yaml '/^    group_add: \["42", "65532"\]$/d'
run_case "the shadow group lost" fail compose.yaml 's/group_add: \["42", "65532"\]/group_add: ["65532"]/'
run_case "the capabilities no longer all dropped" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_add/ s/^    cap_drop: \[ALL\]/    cap_drop: [NET_RAW]/'
run_case "privileged: true added to the service" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    privileged: true/'
run_case "pid: host added" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    pid: host/'
run_case "ipc: host added" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    ipc: host/'
run_case "userns_mode: host added" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    userns_mode: host/'
run_case "a device added" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    devices: ["\/dev\/mem"]/'
run_case "an extra volume added" fail compose.yaml 's#^      - firmware:/srv/images:ro#      - firmware:/srv/images:ro\n      - /:/host#'
run_case "the firmware volume made writable" fail compose.yaml 's#^      - firmware:/srv/images:ro#      - firmware:/srv/images#'
run_case "security_opt unconfined added" fail compose.yaml 's#^      - no-new-privileges:true\n    pids_limit: 256#&#;/^  ssh-fetch:$/,/^    pids_limit/ s#^      - no-new-privileges:true#      - no-new-privileges:true\n      - seccomp:unconfined#'
run_case "no-new-privileges dropped" fail compose.yaml '/^  ssh-fetch:$/,/^    pids_limit/ s#no-new-privileges:true#label=disable#'
run_case "an extra environment variable" fail compose.yaml 's#^      FATHOM_SSH_FETCH_PORT: \(.*\)#      FATHOM_SSH_FETCH_PORT: \1\n      FATHOM_X: 1#'
# The reviewer's bypasses of a text check (round 4): the Compose parse sees through every one of them.
run_case "privileged quoted as JSON" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    "privileged": true/'
run_case "privileged with a space before the colon" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    privileged : true/'
run_case "privileged through a merge key" fail compose.yaml '/^  ssh-fetch:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    <<: {privileged: true}/'
run_case "a host mount after a blank line" fail compose.yaml 's#^      - firmware:/srv/images:ro#      - firmware:/srv/images:ro\n\n      - /:/host#'
run_case "seccomp unconfined after a blank line" fail compose.yaml '/^  ssh-fetch:$/,/^    pids_limit/ s#^      - no-new-privileges:true#      - no-new-privileges:true\n\n      - seccomp:unconfined#'
run_case "an extra environment variable after a comment" fail compose.yaml 's#^      FATHOM_SSH_FETCH_STORE_MAX_GIB: \(.*\)#      FATHOM_SSH_FETCH_STORE_MAX_GIB: \1\n      \# x\n      X1: 1#'
run_case "a long-form volume bind of the host" fail compose.yaml 's#^      - firmware:/srv/images:ro#      - firmware:/srv/images:ro\n      - {type: bind, source: /, target: /host}#'
# Round 6: the WHOLE merged project, from the repo root. Each of these passed the service-only check.
run_case "a top-level volume bound to the host's /" fail compose.yaml 's#^  ssh-info:$#  ssh-info:\n    driver: local\n    driver_opts: {type: none, o: bind, device: /}#'
run_case "ssh-hostkey pointed at the external fathom_keys volume" fail compose.yaml 's#^  ssh-hostkey:$#  ssh-hostkey:\n    external: true\n    name: fathom_keys#'
run_case "a swapped ssh-fetch image" fail compose.yaml 's#image: ghcr.io/keyxmakerx/fathom-ssh-fetch#image: example.invalid/fathom-ssh-fetch#'
run_case "a swapped ssh-fetch build context" fail compose.yaml 's#^      context: deploy/ssh-fetch#      context: deploy/db#'
run_case "another service given cap_add" fail compose.yaml '/^  server:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    cap_add: [SYS_ADMIN]/'
run_case "another service given a bind of the host" fail compose.yaml '/^  server:$/,/^    cap_drop/ s/^    cap_drop: \[ALL\]/    cap_drop: [ALL]\n    volumes: ["\/:\/host"]/'
run_extra "a compose.override.yaml that makes ssh-fetch privileged" fail compose.override.yaml 'services:
  ssh-fetch:
    privileged: true'
run_extra "a compose.override.yaml that adds a service" fail compose.override.yaml 'services:
  extra:
    image: alpine'
run_extra "a compose.override.yaml that binds the host into the server" fail compose.override.yaml 'services:
  server:
    volumes:
      - /:/host'
run_extra "a compose.override.yaml that swaps the ssh-fetch image" fail compose.override.yaml 'services:
  ssh-fetch:
    image: example.invalid/x:1'
run_extra "a harmless compose.override.yaml (a restart policy) passes" pass compose.override.yaml 'services:
  db:
    restart: always'
# Round 8: no text rule. Whatever the YAML spelling, what Compose RENDERS is checked, with every variable unset, all
# set, and each alone. The reviewer's five spellings of the same bypass (4-space indent, \x24{, an anchor in another
# service, extends, flow-style services) and an alias-driven privileged are all cases.
run_extra "the reviewer's volume built from \${VAR:+...}, binding / once the variable is set" fail compose.override.yaml 'services:
  ssh-fetch:
    volumes:
      - "${FATHOM_SSH_FETCH_HOST:+/}${FATHOM_SSH_FETCH_HOST:+:/host}${FATHOM_SSH_FETCH_HOST:-ssh-info:/run/fathom-info}"'
run_extra "the same, with the variable spelled \\x24{ in a double-quoted string" fail compose.override.yaml 'services:
  ssh-fetch:
    volumes:
      - "\x24{FATHOM_SSH_FETCH_HOST:+/}\x24{FATHOM_SSH_FETCH_HOST:+:/host}\x24{FATHOM_SSH_FETCH_HOST:-ssh-info:/run/fathom-info}"'
run_extra "the same, indented four spaces under a two-space services" fail compose.override.yaml 'services:
    ssh-fetch:
        volumes:
            - "${FATHOM_SSH_FETCH_HOST:+/}${FATHOM_SSH_FETCH_HOST:+:/host}${FATHOM_SSH_FETCH_HOST:-ssh-info:/run/fathom-info}"'
run_extra "the same, as flow-style services" fail compose.override.yaml 'services: {ssh-fetch: {volumes: ["${FATHOM_SSH_FETCH_HOST:+/}${FATHOM_SSH_FETCH_HOST:+:/host}${FATHOM_SSH_FETCH_HOST:-ssh-info:/run/fathom-info}"]}}'
run_extra "the same, through an anchor in another service" fail compose.override.yaml 'services:
  db:
    x-v: &v "${FATHOM_SSH_FETCH_HOST:+/}${FATHOM_SSH_FETCH_HOST:+:/host}${FATHOM_SSH_FETCH_HOST:-ssh-info:/run/fathom-info}"
  ssh-fetch:
    volumes: [*v]'
run_extra "privileged through an alias" fail compose.override.yaml 'x-p: &p true
services:
  ssh-fetch:
    privileged: *p'
run_extra "an override with a capability from an interpolation" fail compose.override.yaml 'services:
  ssh-fetch:
    cap_add: ["${FATHOM_SSH_FETCH_HOST:+SYS_ADMIN}"]'
run_extra "ssh-info mounted as the keys volume" fail compose.override.yaml 'services:
  ssh-fetch:
    volumes:
      - {type: volume, source: keys, target: /run/fathom-info}'
run_extra "interpolation in ANOTHER service that stays harmless in every render passes" pass compose.override.yaml 'services:
  db:
    restart: "${DB_RESTART:-always}"'
# Round 9: a variable that is not a FATHOM_ one, a sentinel with a mode, and the configs.
run_extra "the reviewer's override: a non-FATHOM_ variable builds the keys volume at /dev/mqueue (:ro)" fail compose.override.yaml 'services:
  ssh-fetch:
    volumes:
      - "${SSH_X:+keys:/dev/mqueue}${SSH_X:-ssh-info:/run/fathom-info}"'
run_extra "a server config that is a file: / on the host" fail compose.override.yaml 'configs:
  evil:
    file: /
services:
  server:
    configs:
      - source: evil
        target: /evil'
run_extra "a config attached to ssh-fetch (inline content)" fail compose.override.yaml 'configs:
  harmless:
    content: hi
services:
  ssh-fetch:
    configs:
      - source: harmless
        target: /x'
run_extra "a config with an external source" fail compose.override.yaml 'configs:
  db_start:
    external: true'
run_extra "a non-FATHOM_ variable that stays harmless passes" pass compose.override.yaml 'services:
  db:
    restart: "${SOME_RESTART:-always}"'
# The skip is for this script only: in CI it is a failure.
rm -rf "$work/r"; mkdir -p "$work/r/deploy" "$work/r/scripts"; cp "$here/compose.yaml" "$work/r/"; cp -R "$here/deploy/ssh-fetch" "$work/r/deploy/ssh-fetch"; cp "$here/scripts/gate-ssh-fetch.sh" "$work/r/scripts/"
if (cd "$work/r" && CI=1 FATHOM_GATE_TESTING_SKIP_RENDER=1 ./scripts/gate-ssh-fetch.sh >/dev/null 2>&1); then echo "FAIL the render skip is honoured in CI"; fails=1; else echo "ok   the render skip is a failure when CI is set"; fi
run_extra "a DOCKER_ variable builds the keys volume at /dev/mqueue" fail compose.override.yaml 'services:
  ssh-fetch:
    volumes:
      - "${DOCKER_X:+keys:/dev/mqueue}${DOCKER_X:-ssh-info:/run/fathom-info}"'
run_case "a harmless change that is re-pinned passes (the pin is a tripwire, not a lock)" pass deploy/ssh-fetch/entrypoint.sh '$a # a comment' repin
exit "$fails"
