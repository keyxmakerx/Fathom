#!/bin/bash
# Starts the helper loop and sshd. The host key lives on its own volume (/etc/ssh/hostkeys), made once;
# its fingerprint is written to /run/fathom-info (a volume Fathom reads) so the plan can show it for the
# operator to compare at the device's first-connection prompt.
set -eu
. /usr/local/lib/fathom-ssh-lib.sh
# First of all: is this the container compose.yaml describes? (lib.sh says what is checked and why.)
if ! why=$(fathom_selfcheck); then
  echo "fathom-ssh: refusing to start: $why" >&2
  exit 1
fi
PORT=$(fathom_port "${FATHOM_SSH_FETCH_PORT:-}") || { echo 'FATHOM_SSH_FETCH_PORT must be a number from 1024 to 65535' >&2; exit 1; }
key=/etc/ssh/hostkeys/ssh_host_ed25519_key
if [[ ! -f $key ]]; then
  ssh-keygen -q -t ed25519 -N '' -C 'fathom-ssh-fetch' -f "$key"
fi
chmod 0600 "$key"
chmod 0644 "$key.pub"
if [[ -d /run/fathom-info ]]; then
  ssh-keygen -l -E sha256 -f "$key.pub" | awk '{print $2}' >/run/fathom-info/host-key.sha256.tmp
  mv /run/fathom-info/host-key.sha256.tmp /run/fathom-info/host-key.sha256
fi

# A restarted container still has the accounts its helper made, and none of the helper's files: forget the
# accounts and let the loop rebuild every live grant from the spool.
/usr/local/bin/fathom-grants.sh reset

# How much the helper may keep in its store of image copies: a number of GiB, default 8 (compose: FATHOM_SSH_FETCH_STORE_MAX_GIB).
gib=${FATHOM_SSH_FETCH_STORE_MAX_GIB:-8}
[[ $gib =~ ^[1-9][0-9]{0,3}$ ]] || { echo 'FATHOM_SSH_FETCH_STORE_MAX_GIB must be a whole number of GiB, 1 to 9999' >&2; exit 1; }
export FATHOM_STORE_MAX_BYTES=$((gib * 1073741824))

# The helper writes a heartbeat from each of its two loops; this container leaves if either goes quiet, so a
# helper that is hung or starved is noticed as surely as one that died (review round 3, item 4).
HEART=${FATHOM_HEARTBEAT_DIR:-/run/fathom-heartbeat}
MAXAGE=${FATHOM_HEARTBEAT_MAX:-30}
EVERY=${FATHOM_HEARTBEAT_EVERY:-5}
install -d -m 0755 "${HEART:?}"
rm -f -- "${HEART:?}/ends" "${HEART:?}/starts" "${HEART:?}/ends.tmp" "${HEART:?}/starts.tmp"
started=$(date +%s)

/usr/local/bin/fathom-grants.sh loop &
helper=$!
sshd=0
watcher=0
trap 'kill "$helper" 2>/dev/null || true; kill "$sshd" 2>/dev/null || true; kill "$watcher" 2>/dev/null || true; exit 0' TERM INT

watch_helper() {
  local now beat name
  while :; do
    sleep "$EVERY"
    now=$(date +%s)
    for name in ends starts; do
      beat=$(cat "$HEART/$name" 2>/dev/null || echo 0)
      [[ $beat =~ ^[0-9]+$ ]] || beat=0
      ((beat >= started)) || beat=$started
      if ((now - beat > MAXAGE)); then
        echo "fathom-ssh: the grants helper's $name loop has been quiet for over ${MAXAGE}s" >&2
        exit 0
      fi
    done
  done
}
watch_helper &
watcher=$!

# What sshd logs, plus one line per password result saying which protocol that account is for:
# a grant has an SFTP account and a legacy-SCP account, so the account that worked is the measurement
# of what the device's own client speaks.
annotate() {
  local line
  while IFS= read -r line; do fathom_annotate_line "$line"; done
}

/usr/sbin/sshd -D -e -p "$PORT" 2> >(annotate >&2) &
sshd=$!

# The helper is what ends a grant. If any of the three stops the container must not carry on without it: stop
# the others and exit non-zero, so the restart policy brings a clean start (reset, then rebuild from the spool)
# instead of leaving sshd serving grants nothing will ever end (review rounds 2 and 3).
wait -n "$helper" "$sshd" "$watcher" || true
echo 'fathom-ssh: the grants helper, sshd or the watchdog stopped; exiting so the container restarts clean' >&2
kill "$helper" "$sshd" "$watcher" 2>/dev/null || true
exit 1
