#!/bin/bash
# Starts the helper loop and sshd. The host key lives on its own volume (/etc/ssh/hostkeys), made once;
# its fingerprint is written to /run/fathom-info (a volume Fathom reads) so the plan can show it for the
# operator to compare at the device's first-connection prompt.
set -eu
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

# A fresh container has no accounts; every valid grant still in the spool is admitted again.
rm -f /etc/ssh/fathom.d/*.conf /etc/ssh/fathom.d/*.users

/usr/local/bin/fathom-grants.sh loop &
helper=$!
trap 'kill "$helper" 2>/dev/null || true; kill "${sshd:-0}" 2>/dev/null || true' TERM INT

# What sshd logs, plus one line per password result saying which protocol that account is for:
# a grant has an SFTP account and a legacy-SCP account, so the account that worked is the measurement
# of what the device's own client speaks.
annotate() {
  local line proto
  while IFS= read -r line; do
    printf '%s\n' "$line"
    if [[ $line =~ (Accepted|Failed)\ password\ for\ (invalid\ user\ )?(w[a-z0-9]{12})\ from\ ([0-9a-fA-F:.]+) ]]; then
      proto=$(cat "/run/fathom-proto/${BASH_REMATCH[3]}" 2>/dev/null || echo unknown)
      printf 'fathom-ssh: result=%s user=%s protocol=%s source=%s\n' \
        "${BASH_REMATCH[1]}" "${BASH_REMATCH[3]}" "$proto" "${BASH_REMATCH[4]}"
    fi
  done
}

/usr/sbin/sshd -D -e 2> >(annotate >&2) &
sshd=$!
wait "$sshd"
