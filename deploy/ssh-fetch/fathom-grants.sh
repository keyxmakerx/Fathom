#!/bin/bash
# Turns the spool Fathom writes into sshd accounts, and takes them away again. Runs as root, so the spool
# is HOSTILE INPUT: nothing in it reaches a command line, a path or a config file until it has matched a
# fixed pattern, and a grant that fails any check is refused whole, with a log line, and does nothing.
#
#   fathom-grants.sh once    one pass (the entrypoint loops it; the tests call it)
#   fathom-grants.sh reset   forget every account and file this helper made (the entrypoint, at start)
#
# Three rules about the spool, from the security review of 2026-12-22:
#   - A spool file is never opened by name more than once and never opened blocking: it is copied with
#     `dd iflag=nofollow,nonblock` under a time limit into a private file, and everything is read from
#     that copy. A FIFO, a symlink or a directory cannot hang or redirect this helper.
#   - What a grant is allowed until is decided ONCE, at admission, and kept in this helper's own
#     root-owned state file. The spool file can only shorten that (a smaller `expires`, or going away);
#     garbage in it, or a later `expires`, change nothing.
#   - Start-up wipes every account this helper ever made and rebuilds from the spool, so a container
#     restart does not strand its grants.
#
# A grant file is exactly eight `key=value` lines, each key once, printable ASCII only:
#   grant sftp_user scp_user hash image file sources expires
set -u
export LC_ALL=C

SPOOL="${FATHOM_SPOOL:-/spool}"
IMAGES="${FATHOM_IMAGES:-/srv/images}"
CONFD="${FATHOM_CONFD:-/etc/ssh/fathom.d}"
SFTP_ROOT="${FATHOM_SFTP_ROOT:-/srv/sftp}"
SCP_ROOT="${FATHOM_SCP_ROOT:-/srv/fetch}"
PROTO_DIR="${FATHOM_PROTO_DIR:-/run/fathom-proto}"
SESSION_CAP=5
MAX_SOURCES=64
GROUP=fathomfetch
SNAP_DIR=$(mktemp -d)
trap 'rm -rf "$SNAP_DIR"' EXIT

log() { printf 'fathom-grants: %s\n' "$*" >&2; }

RE_GRANT='^[0-9A-Z]{26}$'
RE_USER='^w[a-z0-9]{12}$'
RE_HASH='^\$6\$[./A-Za-z0-9]{1,16}\$[./A-Za-z0-9]{86}$'
RE_IMAGE='^[0-9A-Z]{26}\.img$'
RE_FILE='^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$'
RE_EXPIRES='^[0-9]{1,12}$'

# One source: an IPv4 or IPv6 address or range, never a /0 (every address).
valid_source() {
  local s=$1 addr prefix max min o
  [[ $s =~ ^[0-9a-fA-F:.]+(/[0-9]{1,3})?$ ]] || return 1
  addr=${s%%/*}
  if [[ $s == */* ]]; then prefix=${s##*/}; else prefix=; fi
  if [[ $addr == *:* ]]; then
    max=128 min=48
    [[ $addr =~ ^[0-9a-fA-F:]+$ ]] || return 1
    [[ $addr == *:*:* ]] || return 1
    [[ $addr != *:::* ]] || return 1
    [[ $(printf '%s' "$addr" | tr -cd ':' | wc -c) -le 7 ]] || return 1
  else
    max=32 min=16
    [[ $addr =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]] || return 1
    for o in "${BASH_REMATCH[@]:1}"; do ((10#$o <= 255)) || return 1; done
  fi
  if [[ -n $prefix ]]; then
    # As the server: no range wider than /16 (IPv4) or /48 (IPv6), and no IPv4-mapped range at all.
    ((10#$prefix >= min && 10#$prefix <= max)) || return 1
    [[ ${addr,,} != ::ffff:* ]] || return 1
  fi
  return 0
}

# Copies a spool file into a private file without ever blocking on it or following a link: `nonblock` keeps a
# FIFO from hanging the open, `nofollow` refuses a symlink, `timeout` bounds anything else, and at most one
# byte over the limit is read. $SNAP is the copy; every later read is of that.
snapshot() {
  SNAP=$SNAP_DIR/snap
  : >"$SNAP"
  timeout 5 dd if="$1" of="$SNAP" iflag=nofollow,nonblock bs=4097 count=1 status=none 2>/dev/null
}

# Parses one spool file into G_* variables. Returns non-zero, with a reason in $REJECT, for anything odd.
parse_grant() {
  local f=$1 line key val n=0 seen=" " src count=0
  REJECT=
  G_grant= G_sftp_user= G_scp_user= G_hash= G_image= G_file= G_sources= G_expires=
  snapshot "$f" || { REJECT="not a plain readable file"; return 1; }
  local snap=$SNAP
  (($(stat -c %s "$snap") <= 4096)) || { REJECT="too large"; return 1; }
  # Printable ASCII and newlines only: no NUL, CR, tab or control character, anywhere.
  (($(LC_ALL=C tr -d '[:print:]\n' <"$snap" | wc -c) == 0)) || { REJECT="control or non-ASCII character"; return 1; }
  while IFS= read -r line || [[ -n $line ]]; do
    n=$((n + 1))
    ((n <= 8)) || { REJECT="more than 8 lines"; return 1; }
    [[ $line == *=* ]] || { REJECT="line $n has no ="; return 1; }
    key=${line%%=*}
    val=${line#*=}
    case $key in
      grant | sftp_user | scp_user | hash | image | file | sources | expires) ;;
      *) REJECT="unknown key"; return 1 ;;
    esac
    [[ $seen != *" $key "* ]] || { REJECT="repeated key $key"; return 1; }
    seen="$seen$key "
    printf -v "G_$key" '%s' "$val"
  done <"$snap"
  ((n == 8)) || { REJECT="fewer than 8 lines"; return 1; }
  [[ $G_grant =~ $RE_GRANT ]] || { REJECT="bad grant id"; return 1; }
  [[ $G_sftp_user =~ $RE_USER ]] || { REJECT="bad sftp user"; return 1; }
  [[ $G_scp_user =~ $RE_USER ]] || { REJECT="bad scp user"; return 1; }
  [[ $G_sftp_user != "$G_scp_user" ]] || { REJECT="users are the same"; return 1; }
  [[ $G_hash =~ $RE_HASH ]] || { REJECT="bad hash"; return 1; }
  [[ $G_image =~ $RE_IMAGE ]] || { REJECT="bad image name"; return 1; }
  [[ $G_file =~ $RE_FILE ]] || { REJECT="bad file name"; return 1; }
  [[ $G_expires =~ $RE_EXPIRES ]] || { REJECT="bad expiry"; return 1; }
  [[ $f == "$SPOOL/$G_grant.grant" ]] || { REJECT="file name does not match grant id"; return 1; }
  [[ $G_sources != *,,* && $G_sources != ,* && $G_sources != *, ]] || { REJECT="empty source"; return 1; }
  local IFS=,
  local -a srcs
  read -r -a srcs <<<"$G_sources"
  for src in "${srcs[@]}"; do
    count=$((count + 1))
    ((count <= MAX_SOURCES)) || { REJECT="more than $MAX_SOURCES sources"; return 1; }
    valid_source "$src" || { REJECT="bad source"; return 1; }
  done
  ((count >= 1)) || { REJECT="no sources"; return 1; }
  return 0
}

reload_sshd() {
  [[ -n ${FATHOM_NO_RELOAD:-} ]] && return 0
  local pid
  pid=$(cat /run/sshd.pid 2>/dev/null) || return 0
  kill -HUP "$pid" 2>/dev/null || true
}

kill_user() { pkill -KILL -u "$1" 2>/dev/null || true; }

# Removes one account of ours and its files. Only ever an account in our own group.
remove_account() {
  local u=$1
  [[ $u =~ $RE_USER ]] || return 0
  id -nG "$u" 2>/dev/null | tr ' ' '\n' | grep -qx "$GROUP" || return 0
  kill_user "$u"
  userdel "$u" 2>/dev/null || true
  rm -rf -- "${SFTP_ROOT:?}/${u:?}" "${SCP_ROOT:?}/${u:?}" "${PROTO_DIR:?}/${u:?}"
}

# What a grant was admitted until, from this helper's own state file (root-owned, never the spool's).
admitted_until() { # grant id
  sed -n 's/^expires=\([0-9]\{1,12\}\)$/\1/p' "$CONFD/$1.state" 2>/dev/null | head -n 1
}

teardown() { # grant id
  local id=$1 u
  [[ $id =~ $RE_GRANT ]] || return 0
  for u in $(cat "$CONFD/$id.users" 2>/dev/null); do remove_account "$u"; done
  rm -f -- "${CONFD:?}/${id:?}.conf" "${CONFD:?}/${id:?}.users" "${CONFD:?}/${id:?}.state"
  log "ended grant $id"
}

create_accounts() { # uses G_*; non-zero with $REJECT on any failure
  local until
  # The admitted end, written first and by this helper: nothing the spool says later can lengthen it.
  printf 'expires=%s\n' "$G_expires" >"$CONFD/$G_grant.state" || { REJECT="state not written"; return 1; }
  chmod 0600 "$CONFD/$G_grant.state"
  if getent passwd "$G_sftp_user" >/dev/null || getent passwd "$G_scp_user" >/dev/null; then REJECT="user exists"; return 1; fi
  [[ -f $IMAGES/$G_image && ! -L $IMAGES/$G_image ]] || { REJECT="image not found"; return 1; }
  # The OS expiry is a date, so a day late: a backstop. This helper is the real expiry.
  until=$(date -u -d "@$((G_expires + 86400))" +%F)

  useradd --no-create-home --no-user-group --gid "$GROUP" --home-dir "$SFTP_ROOT/$G_sftp_user" \
    --shell /usr/sbin/nologin --expiredate "$until" "$G_sftp_user" || { REJECT="useradd failed"; return 1; }
  useradd --no-create-home --no-user-group --gid "$GROUP" --home-dir "$SCP_ROOT/$G_scp_user" \
    --shell /bin/sh --expiredate "$until" "$G_scp_user" || { REJECT="useradd failed"; return 1; }
  # The hash goes in on stdin, never on a command line.
  printf '%s:%s\n' "$G_sftp_user" "$G_hash" | chpasswd -e || { REJECT="chpasswd failed"; return 1; }
  printf '%s:%s\n' "$G_scp_user" "$G_hash" | chpasswd -e || { REJECT="chpasswd failed"; return 1; }

  # SFTP: a chroot (root-owned, not writable) holding a COPY of the image: a hard link cannot cross volumes.
  install -d -m 0755 -o root -g root "$SFTP_ROOT/$G_sftp_user" || { REJECT="mkdir failed"; return 1; }
  cp -- "$IMAGES/$G_image" "$SFTP_ROOT/$G_sftp_user/$G_file" || { REJECT="copy failed"; return 1; }
  chown root:root "$SFTP_ROOT/$G_sftp_user/$G_file"
  chmod 0444 "$SFTP_ROOT/$G_sftp_user/$G_file"
  [[ $(stat -c %s "$IMAGES/$G_image") == "$(stat -c %s "$SFTP_ROOT/$G_sftp_user/$G_file")" ]] || { REJECT="copy is the wrong size"; return 1; }
  # SCP: a directory holding one link to the read-only image, outside any chroot.
  install -d -m 0755 -o root -g root "$SCP_ROOT/$G_scp_user" || { REJECT="mkdir failed"; return 1; }
  ln -s -- "$IMAGES/$G_image" "$SCP_ROOT/$G_scp_user/$G_file" || { REJECT="link failed"; return 1; }
  install -d -m 0755 "$PROTO_DIR"
  printf 'sftp' >"$PROTO_DIR/$G_sftp_user"
  printf 'scp' >"$PROTO_DIR/$G_scp_user"
  printf '%s\n%s\n' "$G_sftp_user" "$G_scp_user" >"$CONFD/$G_grant.users"
  return 0
}

write_conf() { # uses G_*
  local out="$CONFD/$G_grant.conf"
  {
    printf 'Match User %s Address %s\n' "$G_sftp_user" "$G_sources"
    printf '    PasswordAuthentication yes\n'
    printf '    ChrootDirectory %s/%s\n' "$SFTP_ROOT" "$G_sftp_user"
    printf '    ForceCommand internal-sftp -R -d /\n'
    printf '    MaxSessions %s\n' "$SESSION_CAP"
    printf 'Match User %s Address %s\n' "$G_scp_user" "$G_sources"
    printf '    PasswordAuthentication yes\n'
    printf '    ForceCommand /usr/bin/scp -f -- %s/%s/%s\n' "$SCP_ROOT" "$G_scp_user" "$G_file"
    printf '    MaxSessions %s\n' "$SESSION_CAP"
  } >"$out"
  chmod 0644 "$out"
}

drop_partial() { # after a failed admit: remove whatever of this grant was made
  remove_account "$G_sftp_user"
  remove_account "$G_scp_user"
  rm -f -- "${CONFD:?}/${G_grant:?}.users" "${CONFD:?}/${G_grant:?}.conf" "${CONFD:?}/${G_grant:?}.state"
}

admit() { # file: validate, build, test, reload
  local f=$1
  parse_grant "$f" || { log "refused ${f##*/}: $REJECT"; return 1; }
  ((G_expires > $(date +%s))) || return 1
  if ! create_accounts; then
    log "refused $G_grant: $REJECT"
    drop_partial
    return 1
  fi
  write_conf
  if ! sshd -t -f /etc/ssh/sshd_config 2>/dev/null; then
    log "refused $G_grant: sshd would not accept the config"
    drop_partial
    return 1
  fi
  reload_sshd
  log "admitted grant $G_grant: sftp=$G_sftp_user scp=$G_scp_user expires=$G_expires sources=$G_sources"
  return 0
}

# A connection is one `sshd: USER [priv]` process (`sshd-session:` in some builds), for SFTP and SCP alike (the process that holds
# the user's own child is not counted twice). More than the cap, the newest connections go.
connections_of() { pgrep -c -f "^sshd(-session)?: $1 \\[priv\\]" 2>/dev/null || true; }

drop_newest_connection() { # user
  local pid c g
  pid=$(pgrep -n -f "^sshd(-session)?: $1 \\[priv\\]" 2>/dev/null) || return 1
  [[ -n $pid ]] || return 1
  for c in $(pgrep -P "$pid" 2>/dev/null); do
    for g in $(pgrep -P "$c" 2>/dev/null); do kill -KILL "$g" 2>/dev/null || true; done
    kill -KILL "$c" 2>/dev/null || true
  done
  kill -KILL "$pid" 2>/dev/null || true
}

enforce_caps() { # session cap per account
  local conf u n
  for conf in "$CONFD"/*.users; do
    [[ -e $conf ]] || continue
    for u in $(cat "$conf"); do
      [[ $u =~ $RE_USER ]] || continue
      n=$(connections_of "$u")
      n=${n:-0}
      while ((n > SESSION_CAP)); do
        drop_newest_connection "$u" || break
        log "session cap: $u over $SESSION_CAP, newest dropped"
        n=$((n - 1))
      done
    done
  done
}

once() {
  local now f id conf sig until end
  now=$(date +%s)
  # Ends: a grant whose spool file has gone, or whose admitted time has passed, loses its accounts and
  # sessions. The spool file may bring the end forward (a smaller `expires`) and never push it back.
  for conf in "$CONFD"/*.users; do
    [[ -e $conf ]] || continue
    id=${conf##*/}
    id=${id%.users}
    f="$SPOOL/$id.grant"
    until=$(admitted_until "$id")
    end=0
    if [[ -z $until ]] || ((until <= now)) || [[ ! -e $f ]]; then
      end=1
    elif parse_grant "$f" && ((G_expires <= now)); then
      end=1
    fi
    if ((end)); then
      teardown "$id"
      reload_sshd
    fi
  done
  # Starts: every spool file not already admitted.
  for f in "$SPOOL"/*.grant; do
    [[ -e $f ]] || continue
    id=${f##*/}
    id=${id%.grant}
    [[ -e $CONFD/$id.users ]] && continue
    [[ $id =~ ^[0-9A-Za-z]{1,40}$ ]] || { log "refused ${f##*/}: odd file name"; continue; }
    # A refusal is logged once per file version, not on every pass.
    if snapshot "$f"; then sig=$(sha256sum <"$SNAP" 2>/dev/null | cut -c1-24); else sig=unreadable; fi
    [[ -e $PROTO_DIR/.refused-$id-$sig ]] && continue
    admit "$f" || { install -d -m 0755 "$PROTO_DIR"; : >"$PROTO_DIR/.refused-$id-$sig"; }
  done
  enforce_caps
}

# Start-up: forget every account this helper made (the container's accounts outlive the helper's files, so
# a restart would otherwise leave names nothing owns and refuse the grants that made them) and every
# file it keeps. The loop then rebuilds each live grant from the spool.
reset() {
  local u uid
  uid=$(getent group "$GROUP" | cut -d: -f3)
  if [[ -n $uid ]]; then
    for u in $(getent passwd | awk -F: -v g="$uid" '$4 == g { print $1 }'); do remove_account "$u"; done
  fi
  rm -f -- "${CONFD:?}"/*.conf "${CONFD:?}"/*.users "${CONFD:?}"/*.state
  rm -rf -- "${SFTP_ROOT:?}"/* "${SCP_ROOT:?}"/*
  rm -f -- "${PROTO_DIR:?}"/w* "${PROTO_DIR:?}"/.refused-*
  log "reset: every account and file made earlier was removed; grants are rebuilt from the spool"
}

case "${1:-}" in
  once) once ;;
  reset) reset ;;
  loop) while :; do once; sleep 2; done ;;
  *) echo "usage: fathom-grants.sh once|loop|reset" >&2; exit 2 ;;
esac
