# Two small pieces of the entrypoint, kept here so the tests can call them (sourced, never run).

# The port sshd listens on: FATHOM_SSH_FETCH_PORT, else 2222. A number from 1024 to 65535 or nothing; the
# entrypoint refuses to start on anything else.
fathom_port() {
  local p=${1:-2222}
  [[ $p =~ ^[0-9]{4,5}$ ]] && ((10#$p >= 1024 && 10#$p <= 65535)) || return 1
  printf '%d\n' "$((10#$p))"
}

# One line of sshd's log in, the same line out and, for a password result for one of OUR accounts, one more
# line saying which protocol that account is for (a grant has an SFTP account and a legacy-SCP account, so
# the account that worked is the measurement of what the device's client speaks).
#
# The line is parsed from its END, anchored at both ends, and the user must be exactly one of our account
# names: a username is whatever a stranger typed, so a name that carries `Accepted password for … from …`
# inside it can never become a result line (review finding 9). $PROTO_DIR says what each account is for.
fathom_annotate_line() {
  local line=$1 proto result user source
  line=${line%$'\r'}   # sshd -e ends its lines with CR LF; the match below is anchored
  printf '%s\n' "$line"
  if [[ $line =~ ^(Accepted|Failed)\ password\ for\ (invalid\ user\ )?(.+)\ from\ ([0-9a-fA-F:.]+)\ port\ [0-9]+\ ssh2$ ]]; then
    result=${BASH_REMATCH[1]} user=${BASH_REMATCH[3]} source=${BASH_REMATCH[4]}
    [[ $user =~ ^w[a-z0-9]{12}$ ]] || return 0
    proto=$(cat "${PROTO_DIR:-/run/fathom-proto}/$user" 2>/dev/null || echo unknown)
    printf 'fathom-ssh: result=%s user=%s protocol=%s source=%s\n' "$result" "$user" "$proto" "$source"
  fi
}
