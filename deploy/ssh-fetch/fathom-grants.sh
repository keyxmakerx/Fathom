#!/bin/bash
# Turns the spool Fathom writes into sshd accounts, and takes them away again. Runs as root, so the spool
# is HOSTILE INPUT: nothing in it reaches a command line, a path or a config file until it has matched a
# fixed pattern, and a grant that fails any check is refused whole, with a log line, and does nothing.
#
#   fathom-grants.sh once    one pass (the entrypoint loops it; the tests call it)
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

log() { printf 'fathom-grants: %s\n' "$*" >&2; }

RE_GRANT='^[0-9A-Z]{26}$'
RE_USER='^w[a-z0-9]{12}$'
RE_HASH='^\$6\$[./A-Za-z0-9]{1,16}\$[./A-Za-z0-9]{86}$'
RE_IMAGE='^[0-9A-Z]{26}\.img$'
RE_FILE='^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$'
RE_EXPIRES='^[0-9]{1,12}$'

# One source: an IPv4 or IPv6 address or range, never a /0 (every address).
valid_source() {
  local s=$1 addr prefix max o
  [[ $s =~ ^[0-9a-fA-F:.]+(/[0-9]{1,3})?$ ]] || return 1
  addr=${s%%/*}
  if [[ $s == */* ]]; then prefix=${s##*/}; else prefix=; fi
  if [[ $addr == *:* ]]; then
    max=128
    [[ $addr =~ ^[0-9a-fA-F:]+$ ]] || return 1
    [[ $addr == *:*:* ]] || return 1
    [[ $addr != *:::* ]] || return 1
    [[ $(printf '%s' "$addr" | tr -cd ':' | wc -c) -le 7 ]] || return 1
  else
    max=32
    [[ $addr =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]] || return 1
    for o in "${BASH_REMATCH[@]:1}"; do ((10#$o <= 255)) || return 1; done
  fi
  if [[ -n $prefix ]]; then
    ((10#$prefix >= 1 && 10#$prefix <= max)) || return 1
  fi
  return 0
}

# Parses one spool file into G_* variables. Returns non-zero, with a reason in $REJECT, for anything odd.
parse_grant() {
  local f=$1 line key val n=0 seen=" " src count=0
  REJECT=
  G_grant= G_sftp_user= G_scp_user= G_hash= G_image= G_file= G_sources= G_expires=
  [[ -f $f && ! -L $f ]] || { REJECT="not a plain file"; return 1; }
  (($(stat -c %s "$f") <= 4096)) || { REJECT="too large"; return 1; }
  # Printable ASCII and newlines only: no NUL, CR, tab or control character, anywhere.
  (($(LC_ALL=C tr -d '[:print:]\n' <"$f" | wc -c) == 0)) || { REJECT="control or non-ASCII character"; return 1; }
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
  done <"$f"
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

teardown() { # grant id
  local id=$1 u
  [[ $id =~ $RE_GRANT ]] || return 0
  for u in $(cat "$CONFD/$id.users" 2>/dev/null); do remove_account "$u"; done
  rm -f -- "${CONFD:?}/${id:?}.conf" "${CONFD:?}/${id:?}.users"
  log "ended grant $id"
}

create_accounts() { # uses G_*; non-zero with $REJECT on any failure
  local until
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
  rm -f -- "${CONFD:?}/${G_grant:?}.users" "${CONFD:?}/${G_grant:?}.conf"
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

enforce_caps() { # session cap per account: more than the cap, the newest go
  local conf u n
  for conf in "$CONFD"/*.users; do
    [[ -e $conf ]] || continue
    for u in $(cat "$conf"); do
      n=$(pgrep -u "$u" -c -f 'sshd-session' 2>/dev/null)
      n=${n:-0}
      while ((n > SESSION_CAP)); do
        pkill -KILL -n -u "$u" 2>/dev/null || break
        log "session cap: $u over $SESSION_CAP, newest dropped"
        n=$((n - 1))
      done
    done
  done
}

once() {
  local now f id conf sig
  now=$(date +%s)
  # Ends: a grant whose spool file has gone, or whose time has passed, loses its accounts and sessions.
  for conf in "$CONFD"/*.users; do
    [[ -e $conf ]] || continue
    id=${conf##*/}
    id=${id%.users}
    f="$SPOOL/$id.grant"
    if [[ ! -e $f ]] || { parse_grant "$f" && ((G_expires <= now)); }; then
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
    # A refusal is logged once per file version, not on every pass.
    sig=$(sha256sum <"$f" 2>/dev/null | cut -c1-24)
    [[ $id =~ ^[0-9A-Za-z]{1,40}$ ]] || { log "refused ${f##*/}: odd file name"; continue; }
    [[ -e $PROTO_DIR/.refused-$id-$sig ]] && continue
    admit "$f" || { install -d -m 0755 "$PROTO_DIR"; : >"$PROTO_DIR/.refused-$id-$sig"; }
  done
  enforce_caps
}

case "${1:-}" in
  once) once ;;
  loop) while :; do once; sleep 2; done ;;
  *) echo "usage: fathom-grants.sh once|loop" >&2; exit 2 ;;
esac
