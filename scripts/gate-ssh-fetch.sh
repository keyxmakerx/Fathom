#!/bin/sh
# The SCP/SFTP add-on's pins (director's package check, 2026-12-21; docs/SSH-FETCH.md).
#
# Fails when the add-on's base image or OpenSSH package moves without the record moving with it, or when
# a config mitigation the package check relied on is gone. It reads text only, so it needs no Docker.
#   --build   also builds the image and runs deploy/ssh-fetch/test/inside.sh inside it (CI; needs Docker)
#   --repin   rewrites deploy/ssh-fetch/PINNED.sha256 from the files as they are now (a deliberate act)
#
# Every file that decides what the container does is pinned by SHA-256 in PINNED.sha256, so a line added
# anywhere in them, or a second FROM, fails here whether or not the readable checks below would have seen it
# (the first value of a duplicated sshd option wins, which a grep for the good line cannot tell).
#
# To move a pin on purpose: change the Dockerfile and the record together, re-read the package's security
# tracker for the new version, and say so in the pull request.
#
# POSIX sh. Run from the repository root.

set -eu

D=deploy/ssh-fetch
PINNED_FILES="BASE_IMAGE_DIGEST.txt Dockerfile entrypoint.sh fathom-grants.sh lib.sh sshd_config"
if [ "${1:-}" = "--repin" ]; then
  (cd "$D" && sha256sum $PINNED_FILES > PINNED.sha256)
  echo "re-pinned: $D/PINNED.sha256"
  exit 0
fi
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

# The container's privileges in compose.yaml (review 2026-12-22, round 2): these four capabilities, the two group
# memberships that replace CAP_CHOWN, and no DAC_READ_SEARCH (it opens any host file by handle).
if [ -f compose.yaml ]; then
  block=$(awk '/^  ssh-fetch:$/ {on=1; next} on && /^  [A-Za-z0-9_-]+:$/ {exit} on && !/^ *#/ {print}' compose.yaml)
  [ -n "$block" ] || bad "compose.yaml has no ssh-fetch service"
  printf '%s\n' "$block" | grep -qx '    cap_add: \[SETUID, SETGID, SYS_CHROOT, KILL\]' || bad "ssh-fetch cap_add is not exactly SETUID, SETGID, SYS_CHROOT, KILL"
  printf '%s\n' "$block" | grep -qx '    group_add: \["42", "65532"\]' || bad 'ssh-fetch group_add is not ["42", "65532"]'
  printf '%s\n' "$block" | grep -qx '    cap_drop: \[ALL\]' || bad "ssh-fetch does not drop ALL capabilities"
  if printf '%s\n' "$block" | grep -Eq 'DAC_READ_SEARCH|DAC_OVERRIDE|CHOWN|SYS_ADMIN|FOWNER'; then bad "ssh-fetch is given a capability it must not have"; fi
  # An ALLOWLIST of the service's keys (review round 3): anything not named here (privileged, pid, ipc,
  # userns_mode, devices, sysctls, cgroup, tmpfs, extra_hosts, a `security_opt` other than no-new-privileges...)
  # fails, whether or not this script ever heard of it.
  for key in $(printf '%s\n' "$block" | sed -n 's/^    \([A-Za-z_][A-Za-z0-9_]*\):.*$/\1/p'); do
    case $key in
      build | image | profiles | pull_policy | restart | network_mode | cap_drop | group_add | cap_add | security_opt | pids_limit | mem_limit | environment | volumes | logging) ;;
      *) bad "ssh-fetch has a key that is not on the allowlist: $key" ;;
    esac
  done
  printf '%s\n' "$block" | grep -qx '    network_mode: host' || bad "ssh-fetch is not network_mode: host (docs/SSH-FETCH.md says why)"
  vols=$(printf '%s\n' "$block" | awk '/^    volumes:$/ {on=1; next} on && /^      - / {print; next} on {exit}' | tr -d ' ' | sort | tr '\n' ' ')
  [ "$vols" = "-firmware:/srv/images:ro -ssh-hostkey:/etc/ssh/hostkeys -ssh-info:/run/fathom-info -ssh-spool:/spool:ro " ] || bad "ssh-fetch volumes are not exactly the four it is cleared for: $vols"
  secopt=$(printf '%s\n' "$block" | awk '/^    security_opt:$/ {on=1; next} on && /^      - / {print; next} on {exit}' | tr -d ' ' | tr '\n' ' ')
  [ "$secopt" = "-no-new-privileges:true " ] || bad "ssh-fetch security_opt is not exactly no-new-privileges:true: $secopt"
  envkeys=$(printf '%s\n' "$block" | awk '/^    environment:$/ {on=1; next} on && /^      [A-Z_]+:/ {sub(/:.*/, ""); print; next} on {exit}' | tr -d ' ' | tr '\n' ' ')
  [ "$envkeys" = "FATHOM_SSH_FETCH_PORT FATHOM_SSH_FETCH_STORE_MAX_GIB " ] || bad "ssh-fetch environment is not exactly FATHOM_SSH_FETCH_PORT and FATHOM_SSH_FETCH_STORE_MAX_GIB: $envkeys"
fi

# THE check (review rounds 4 to 8): ask Compose what it would actually run, as JSON, and hold that to an allowlist. No text
# rule can keep up with YAML (indentation, escapes, anchors, `extends`, flow style all got past one), so none is kept
# beyond the crude ones above: what counts is what Compose RENDERS. The whole merged project is read from the repo
# root (no `-f`, so compose.override.yaml and anything it includes are part of it, every profile on), and it is
# rendered MANY times: with every variable unset, with every variable set to a sentinel, and with each variable
# set alone, because `${VAR:+/}` is harmless until the variable is set. The variable names come from Compose itself
# (`config --variables`), which reads every spelling of an interpolation. Every render must pass the same
# allowlist. The runtime check in the add-on's entrypoint (deploy/ssh-fetch/entrypoint.sh) is the other half: it
# looks at what the container actually got. Needs `docker compose` and python3; without them this is skipped with
# a note, except in CI (CI set), where that is a failure.
CHECK_PY=$(cat <<'PYEOF'
import json, os, sys
project = json.load(sys.stdin)
bad = []
for k in project:
    if k not in ("name", "services", "volumes", "networks", "configs"):
        bad.append("the project has a top-level key that is not on the allowlist: %s" % k)
services = project.get("services", {})
EXPECTED = ["backup", "backup-keys", "backup-offsite", "db", "passbolt-helper", "reader", "server", "ssh-fetch"]
if sorted(services) != EXPECTED:
    bad.append("the services are %r, not %r" % (sorted(services), EXPECTED))
# Top-level volumes: the ten Fathom names, each a plain named volume Compose makes itself. Never external (that
# points a service at ANOTHER stack volume, such as the keys), never a driver or driver_opts (a bind of the host).
VOLUMES = ["backups", "bootstrap", "db", "firmware", "keys", "passbolt-socket", "reader-socket", "ssh-hostkey", "ssh-info", "ssh-spool"]
tops = project.get("volumes", {})
if sorted(tops) != VOLUMES:
    bad.append("the top-level volumes are %r, not %r" % (sorted(tops), VOLUMES))
for name, spec in tops.items():
    if spec != {"name": "fathom_" + name}:
        bad.append("top-level volume %s is %r, not a plain named volume" % (name, spec))
# Every service: a key allowlist, no host mounts, nothing privileged. ssh-fetch is held to much more below.
ANY = {"build", "image", "profiles", "pull_policy", "restart", "network_mode", "cap_drop", "cap_add", "group_add",
       "security_opt", "pids_limit", "mem_limit", "environment", "volumes", "logging", "command", "entrypoint",
       "networks", "tmpfs", "user", "read_only", "depends_on", "healthcheck", "ports", "expose", "configs"}
for name, svc in services.items():
    for k in svc:
        if k not in ANY:
            bad.append("%s has a key that is not on the allowlist: %s" % (name, k))
    if name != "ssh-fetch":
        for k in ("cap_add", "group_add"):
            if k in svc:
                bad.append("%s has %s: only ssh-fetch is cleared for it" % (name, k))
        if svc.get("network_mode") not in (None, "none"):
            bad.append("%s has network_mode %r" % (name, svc.get("network_mode")))
        if set(svc.get("security_opt", [])) - {"no-new-privileges:true"}:
            bad.append("%s has a security_opt other than no-new-privileges:true" % name)
    for v in svc.get("volumes", []):
        if v.get("type") != "volume" or v.get("source") not in tops or set(v) - {"type", "source", "target", "read_only", "volume"} or v.get("volume"):
            bad.append("%s has a volume that is not one of the declared named volumes: %r" % (name, v))
# Top-level configs: the three Fathom ones, each only a name and inline content. A `file:` config mounts a path of the
# host (a `file: /` one mounts the whole of it), an `external` or `environment` one points elsewhere; none is allowed.
CONFIGS = ["backup_offsite", "db_init", "db_start"]
cfgs = project.get("configs", {})
if sorted(cfgs) != CONFIGS:
    bad.append("the top-level configs are %r, not %r" % (sorted(cfgs), CONFIGS))
for name, spec in cfgs.items():
    if set(spec) - {"name", "content"} or "content" not in spec or spec.get("name") != "fathom_" + name:
        bad.append("top-level config %s is %r, not inline content" % (name, sorted(spec)))
for name, svc in services.items():
    for c in svc.get("configs", []):
        if name == "ssh-fetch":
            bad.append("ssh-fetch has a config attached: it is cleared for none")
        elif not isinstance(c, dict) or c.get("source") not in cfgs or set(c) - {"source", "target"}:
            bad.append("%s has a config that is not one of the declared inline ones: %r" % (name, c))
svc = services.get("ssh-fetch")
if svc is None:
    bad.append("Compose has no ssh-fetch service")
else:
    ALLOWED = {"build", "image", "profiles", "pull_policy", "restart", "network_mode", "cap_drop", "group_add",
               "cap_add", "security_opt", "pids_limit", "mem_limit", "environment", "volumes", "logging",
               "command", "entrypoint"}
    for k in svc:
        if k not in ALLOWED:
            bad.append("ssh-fetch has a key that is not on the allowlist: %s" % k)
    def want(key, value):
        if svc.get(key) != value:
            bad.append("ssh-fetch %s is %r, not %r" % (key, svc.get(key), value))
    want("network_mode", "host")
    want("cap_drop", ["ALL"])
    want("cap_add", ["SETUID", "SETGID", "SYS_CHROOT", "KILL"])
    want("group_add", ["42", "65532"])
    want("security_opt", ["no-new-privileges:true"])
    want("profiles", ["ssh-fetch"])
    want("command", None)
    want("entrypoint", None)
    if not str(svc.get("image", "")).startswith("ghcr.io/keyxmakerx/fathom-ssh-fetch:"):
        bad.append("ssh-fetch image is %r, not ghcr.io/keyxmakerx/fathom-ssh-fetch" % (svc.get("image"),))
    build = svc.get("build", {})
    if set(build) != {"context", "dockerfile"} or os.path.realpath(build.get("context", "")) != os.path.realpath("deploy/ssh-fetch") or build.get("dockerfile") != "Dockerfile":
        bad.append("ssh-fetch build is %r, not the deploy/ssh-fetch folder and its Dockerfile" % (build,))
    if sorted(svc.get("environment", {})) != ["FATHOM_SSH_FETCH_PORT", "FATHOM_SSH_FETCH_STORE_MAX_GIB"]:
        bad.append("ssh-fetch environment is %r" % sorted(svc.get("environment", {})))
    vols = sorted((v.get("type"), v.get("source"), v.get("target"), bool(v.get("read_only")), tuple(sorted(k for k in v if k not in ("type", "source", "target", "read_only", "volume"))))
                  for v in svc.get("volumes", []))
    good = sorted([("volume", "firmware", "/srv/images", True, ()), ("volume", "ssh-hostkey", "/etc/ssh/hostkeys", False, ()),
                   ("volume", "ssh-info", "/run/fathom-info", False, ()), ("volume", "ssh-spool", "/spool", True, ())])
    if vols != good:
        bad.append("ssh-fetch volumes are %r, not the four it is cleared for" % (vols,))
for m in bad:
    print("FAIL: compose (rendered with %s): %s" % (sys.argv[1], m), file=sys.stderr)
sys.exit(1 if bad else 0)
PYEOF
)
# One render, checked. Returns 2 when Compose could not render at all (a sentinel it does not accept, say), so
# the caller can try another sentinel; a render that fails the allowlist sets `fail`.
render() { # label, then NAME=value pairs
  label=$1; shift
  json=$(env -u COMPOSE_FILE -u COMPOSE_PROFILES -u COMPOSE_PATH_SEPARATOR "$@" docker compose --profile '*' config --format json 2>/dev/null) || return 2
  # Most variables change nothing in the render: a render already held to the allowlist is not checked again.
  sum=$(printf '%s' "$json" | sha256sum | cut -d' ' -f1)
  case " $checked " in *" $sum "*) return 0 ;; esac
  checked="$checked $sum"
  printf '%s' "$json" | python3 -I -c "$CHECK_PY" "$label" || fail=1
  return 0
}
checked=
# FATHOM_GATE_TESTING_SKIP_RENDER is for the gate's own test script only (its cases that do not touch compose files need
# not wait for the renders). CI never skips: with CI set it is a failure to set it.
if [ -n "${FATHOM_GATE_TESTING_SKIP_RENDER:-}" ] && [ -n "${CI:-}" ]; then
  bad "FATHOM_GATE_TESTING_SKIP_RENDER is set in CI: the compose renders are not optional there"
fi
if [ -f compose.yaml ] && [ -z "${FATHOM_GATE_TESTING_SKIP_RENDER:-}" ]; then
  if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    base="FATHOM_OPERATOR_NOTICE_ADDRESS=gate@example.invalid"
    # EVERY name the project interpolates, not only FATHOM_ ones: an override's `${SSH_X:+keys:/dev/mqueue}` is harmless
    # until SSH_X is set. Names come from Compose (`config --variables`, which reads every spelling and every file it
    # includes) and, as a second reader, from the text of every compose file and .env at the root (names only, no rule
    # about what they are used for). Only PATH is left alone (changing it stops the check from running); DOCKER_ and COMPOSE_ names are set like any other,
    # and one that makes Compose refuse to render at all (DOCKER_HOST=x) is a render that cannot hide anything, so it is not a failure.
    names=$( { env -u COMPOSE_FILE -u COMPOSE_PROFILES -u COMPOSE_PATH_SEPARATOR $base docker compose --profile '*' config --variables --format json 2>/dev/null \
        | python3 -I -c 'import json, sys; print("\n".join(json.load(sys.stdin)))' ; \
      cat ./*.yaml ./*.yml ./.env ./.env.* 2>/dev/null | grep -oE '\$\{?[A-Za-z_][A-Za-z0-9_]*' | sed 's/^\$//; s/^{//' ; \
      cat ./.env ./.env.* 2>/dev/null | sed -n 's/^[[:space:]]*\(export[[:space:]]\{1,\}\)\{0,1\}\([A-Za-z_][A-Za-z0-9_]*\)=.*/\2/p' ; } \
      | grep -vE '^(PATH|FATHOM_OPERATOR_NOTICE_ADDRESS)$' | sort -u | tr '\n' ' ') \
      || { bad "docker compose could not list the project's variables"; names=; }
    [ -n "$names" ] || bad "no variable names were found in the project"
    render "every variable unset" "$base" || bad "docker compose could not render the project with every variable unset"
    # Each variable alone, with EACH sentinel Compose accepts (an address, a number, a word, and ":ro", which turns
    # `${V:+a:/x}${V:-b:/y}` into a volume spec with a mode): a harmless `${VAR:+/}` becomes "/" only when VAR is set.
    all=$base; allro=$base
    tmp=$(mktemp -d)
    probe() { # one variable, every sentinel; says what it learnt in $tmp/<name>, in a subshell of its own
      fail=0; used=; usedro=
      for sv in 127.0.0.1 1 x :ro; do
        rc=0; render "only $1 set (to $sv)" "$base" "$1=$sv" || rc=$?
        if [ "$rc" -ne 2 ]; then [ -n "$used" ] || used=$sv; [ "$sv" != :ro ] || usedro=$sv; fi
      done
      printf '%s %s %s\n' "$fail" "${used:--}" "${usedro:--}" >"$tmp/$1"
    }
    running=0
    for n in $names; do
      probe "$n" &
      running=$((running + 1)); if [ "$running" -ge 4 ]; then wait; running=0; fi
    done
    wait
    for n in $names; do
      read -r f used usedro <"$tmp/$n" || { bad "no result for $n"; continue; }
      [ "$f" = 0 ] || fail=1
      if [ "$used" = - ]; then
        case $n in DOCKER_* | COMPOSE_*) ;; *) bad "docker compose renders the project with no sentinel for $n set" ;; esac
      else all="$all $n=$used"; allro="$allro $n=$([ "$usedro" = - ] && echo "$used" || echo "$usedro")"; fi
    done
    rm -rf "${tmp:?}"
    # shellcheck disable=SC2086
    render "every variable set" $all || bad "docker compose could not render the project with every variable set"
    # shellcheck disable=SC2086
    render "every variable set, to :ro where that renders" $allro || bad "docker compose could not render the project with every variable set to :ro"
  elif [ -n "${CI:-}" ]; then
    bad "CI needs docker compose and python3 for the compose allowlist check"
  else
    echo "note: docker compose or python3 not found; the compose allowlist check was skipped (CI runs it)" >&2
  fi
fi


# One FROM, and it is the Debian base: a second stage (an Alpine one, say) is not what is pinned above.
[ "$(grep -c '^FROM ' "$D/Dockerfile")" = 1 ] || bad "Dockerfile has more than one FROM"

# File hashes: the record covers exactly these files, and each matches.
[ -f "$D/PINNED.sha256" ] || bad "$D/PINNED.sha256 is missing"
if [ -f "$D/PINNED.sha256" ]; then
  listed=$(awk '{print $2}' "$D/PINNED.sha256" | sort | tr '\n' ' ')
  want=$(printf '%s\n' $PINNED_FILES | sort | tr '\n' ' ')
  [ "$listed" = "$want" ] || bad "PINNED.sha256 lists '$listed', not '$want'"
  (cd "$D" && sha256sum -c --quiet PINNED.sha256 >/dev/null 2>&1) || bad "a pinned file in $D changed from PINNED.sha256 (a deliberate change is re-pinned with scripts/gate-ssh-fetch.sh --repin, and said so in the pull request)"
fi

if [ "$fail" -ne 0 ]; then exit 1; fi
echo "ssh-fetch pins: ok (debian:trixie-slim $recorded, openssh $CLEARED_OPENSSH)"

if [ "${1:-}" = "--build" ]; then
  docker build -t fathom-ssh-fetch:ci "$D"
  got=$(docker run --rm --entrypoint dpkg-query fathom-ssh-fetch:ci -W -f '${Version}' openssh-server)
  [ "$got" = "$CLEARED_OPENSSH" ] || { echo "FAIL: the built image has openssh-server $got" >&2; exit 1; }
  # With exactly the capabilities compose.yaml gives the container, so a missing one fails here, not on a host.
  docker run --rm --cap-drop ALL --security-opt no-new-privileges:true --group-add 42 --group-add 65532 --cap-add SETUID --cap-add SETGID --cap-add SYS_CHROOT --cap-add KILL \
    -v "$PWD/$D/test:/t:ro" --entrypoint /bin/bash fathom-ssh-fetch:ci /t/inside.sh
  # The real layout. The runtime self-check (lib.sh) judges what Docker actually mounts, which no fixture can prove:
  # run it in a container made the way compose.yaml makes this one (host network, the four capabilities, no-new-privileges,
  # the four named volumes at their points, a pid namespace of its own), and again with the keys volume where the spool
  # should be, which must be refused. A runtime that lays its mounts out differently fails HERE, in CI, not on a host.
  for v in ssh-spool ssh-info ssh-hostkey firmware keys; do docker volume create "fathom_$v" >/dev/null; done
  selfcheck() { # name of the volume to mount at /spool
    docker run --rm --network host --cap-drop ALL --security-opt no-new-privileges:true --group-add 42 --group-add 65532 \
      --cap-add SETUID --cap-add SETGID --cap-add SYS_CHROOT --cap-add KILL \
      -v "fathom_$1:/spool:ro" -v fathom_ssh-info:/run/fathom-info -v fathom_ssh-hostkey:/etc/ssh/hostkeys -v fathom_firmware:/srv/images:ro \
      --entrypoint /bin/bash fathom-ssh-fetch:ci -c '. /usr/local/lib/fathom-ssh-lib.sh; why=$(fathom_selfcheck) || { echo "$why"; cat /proc/self/mountinfo; exit 1; }'
  }
  selfcheck ssh-spool || { echo "FAIL: the self-check refuses the container compose.yaml describes (the mounts above are what Docker made)" >&2; exit 1; }
  if selfcheck keys >/dev/null 2>&1; then echo "FAIL: the self-check let the keys volume stand in for the spool" >&2; exit 1; fi
  if docker run --rm --pid host --network host --cap-drop ALL --security-opt no-new-privileges:true --cap-add SETUID --cap-add SETGID --cap-add SYS_CHROOT --cap-add KILL \
      -v fathom_ssh-spool:/spool:ro -v fathom_ssh-info:/run/fathom-info -v fathom_ssh-hostkey:/etc/ssh/hostkeys -v fathom_firmware:/srv/images:ro \
      --entrypoint /bin/bash fathom-ssh-fetch:ci -c '. /usr/local/lib/fathom-ssh-lib.sh; fathom_selfcheck' >/dev/null 2>&1; then
    echo "FAIL: the self-check let --pid host through" >&2; exit 1
  fi
fi
