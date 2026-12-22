#!/bin/bash
# Starts the helper loop and sshd. The host key lives on its own volume (/etc/ssh/hostkeys), made once;
# its fingerprint is written to /run/fathom-info (a volume Fathom reads) so the plan can show it for the
# operator to compare at the device's first-connection prompt.
set -eu
. /usr/local/lib/fathom-ssh-lib.sh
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

/usr/local/bin/fathom-grants.sh loop &
helper=$!
sshd=0
trap 'kill "$helper" 2>/dev/null || true; kill "$sshd" 2>/dev/null || true; exit 0' TERM INT

# What sshd logs, plus one line per password result saying which protocol that account is for:
# a grant has an SFTP account and a legacy-SCP account, so the account that worked is the measurement
# of what the device's own client speaks.
annotate() {
  local line
  while IFS= read -r line; do fathom_annotate_line "$line"; done
}

/usr/sbin/sshd -D -e -p "$PORT" 2> >(annotate >&2) &
sshd=$!

# The helper is what ends a grant. If either process dies the container must not carry on without it:
# stop the other and exit non-zero, so the restart policy brings a clean start (reset, then rebuild from
# the spool) instead of leaving sshd serving grants nothing will ever end (review round 2, E).
wait -n "$helper" "$sshd" || true
echo 'fathom-ssh: the grants helper or sshd stopped; exiting so the container restarts clean' >&2
kill "$helper" "$sshd" 2>/dev/null || true
exit 1
