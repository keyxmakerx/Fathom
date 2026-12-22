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

# No interpolation where it can build a mount or a privilege (review round 7): `${VAR:+/}` in a volume is "/" once
# the variable is set, and the rendered check below sees only what the gate's own environment renders. So in the
# SOURCE of every compose file at the repo root, the ssh-fetch service's volumes, cap_add, group_add, security_opt,
# privileged, network_mode, pid, ipc, devices, build and image fields, and the whole top-level `volumes:`
# section, hold no `${`. The one allowed line is the image's own tag and digest. Needs python3 (CI has it).
if command -v python3 >/dev/null 2>&1; then
  for f in compose.yaml compose.yml compose.override.yaml compose.override.yml docker-compose.yaml docker-compose.yml docker-compose.override.yaml docker-compose.override.yml; do
    [ -f "$f" ] || continue
    python3 -I - "$f" <<'PYEOF' || fail=1
import re, sys
name = sys.argv[1]
text = open(name, encoding="utf-8").read().splitlines()
SENSITIVE = {"volumes", "cap_add", "cap_drop", "group_add", "security_opt", "privileged", "network_mode", "pid", "ipc",
             "devices", "build", "image", "userns_mode", "profiles", "sysctls", "cgroup", "cgroup_parent", "tmpfs"}
ALLOWED_IMAGE = "    image: ghcr.io/keyxmakerx/fathom-ssh-fetch:${FATHOM_TAG:-latest}${FATHOM_SSH_FETCH_DIGEST:+@${FATHOM_SSH_FETCH_DIGEST}}"
bad = []
section = None      # the top-level key we are in
service = None      # the service we are in
key = None          # the service key we are in
for n, raw in enumerate(text, 1):
    line = raw.rstrip()
    if not line.strip() or line.lstrip().startswith("#"):
        continue
    indent = len(line) - len(line.lstrip(" "))
    if indent == 0:
        section = line.split(":")[0].strip()
        service = key = None
        if section == "volumes" and "${" in line:
            bad.append("%s:%d: interpolation in the top-level volumes" % (name, n))
        continue
    if section == "volumes":
        if "${" in line:
            bad.append("%s:%d: interpolation in the top-level volumes: %s" % (name, n, line.strip()))
        continue
    if section != "services":
        continue
    if indent == 2:
        service = line.strip().split(":")[0].strip("\"'")
        key = None
        if service == "ssh-fetch" and line.strip() != "ssh-fetch:":
            bad.append("%s:%d: the ssh-fetch service must start on its own line (no flow style)" % (name, n))
        continue
    if service != "ssh-fetch":
        continue
    if indent == 4:
        m = re.match(r"\s*[\"']?([A-Za-z_<][A-Za-z0-9_<-]*)[\"']?\s*:", line)
        key = m.group(1) if m else "?"
        if key == "<<":
            bad.append("%s:%d: a merge key in the ssh-fetch service" % (name, n))
    if (key in SENSITIVE or key == "?") and "${" in line and line != ALLOWED_IMAGE:
        bad.append("%s:%d: interpolation in ssh-fetch %s: %s" % (name, n, key, line.strip()))
for b in bad:
    print("FAIL: " + b, file=sys.stderr)
sys.exit(1 if bad else 0)
PYEOF
  done
fi

# THE check (review rounds 4 and 6): ask Compose what it would actually run, as JSON, and hold that to an allowlist.
# Quoting, spacing, anchors, blank lines and merge keys cannot hide anything from Compose's own parse, and what is
# not on the list fails. The text checks above stay as a second, cruder line. It reads the WHOLE merged project from
# the repo root (no `-f`, so compose.override.yaml and anything it includes are part of it, and every profile is
# on): every service, the top-level volumes, and the ssh-fetch image and build context. Needs `docker compose` and
# python3; without them it is skipped with a note, except in CI (CI set), where that is a failure.
if [ -f compose.yaml ]; then
  if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    json=$(env -u COMPOSE_FILE -u COMPOSE_PROFILES -u COMPOSE_PATH_SEPARATOR FATHOM_OPERATOR_NOTICE_ADDRESS=gate@example.invalid docker compose --profile '*' config --format json 2>/dev/null) \
      || bad "docker compose could not read the project (compose.yaml and any override)"
    if [ -n "$json" ]; then
      printf '%s' "$json" | python3 -I -c '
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
    print("FAIL: compose (from `docker compose config`): " + m, file=sys.stderr)
sys.exit(1 if bad else 0)
' || fail=1
    fi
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
  docker run --rm --cap-drop ALL --group-add 42 --group-add 65532 --cap-add SETUID --cap-add SETGID --cap-add SYS_CHROOT --cap-add KILL \
    -v "$PWD/$D/test:/t:ro" --entrypoint /bin/bash fathom-ssh-fetch:ci /t/inside.sh
fi
