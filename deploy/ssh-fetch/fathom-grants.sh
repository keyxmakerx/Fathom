#!/bin/bash
# Turns the spool Fathom writes into sshd accounts, and takes them away again. Runs as root, so the spool
# is HOSTILE INPUT: nothing in it reaches a command line, a path or a config file until it has matched a
# fixed pattern, and a grant that fails any check is refused whole, with a log line, and does nothing.
#
#   fathom-grants.sh once    one pass of both halves below (the tests call it)
#   fathom-grants.sh loop    the entrypoint runs this: the ENDING loop (every second) in a child, the STARTING
#                            loop (every two) in front. They share nothing but files, so a slow start can never
#                            delay an end; each writes a heartbeat the entrypoint watches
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
#   - The image is copied ONCE, by `dd iflag=nofollow,nonblock` under a time limit and a byte limit (the size
#     Fathom recorded, plus one), by a CHILD process, into a private root-owned store, after a free-space check; the copy's SHA-256 must equal the one Fathom wrote in the grant; and BOTH accounts are served that
#     one verified copy (hard links). Nothing is ever checked on the shared volume and then read from it.
#   - One lock (flock), taken by both loops and the copy children, covers every step that decides whether a store
#     file is still wanted; a store file is wanted while anything links to it (the link count is the count).
#   - Beats go out from inside the loops, per grant, so a long pass is never mistaken for a dead helper; no more
#     than LIVE_CAP grants are live; one ledger keeps copies from overrunning the disk (and a floor stays free).
#   - A grant is not admitted for longer than a window can last (CEILING), and the first expiry the helper saw for
#     a grant is kept (in $SEEN, across restarts) and never raised.
#
# A grant file is exactly ten `key=value` lines, each key once, printable ASCII only:
#   grant sftp_user scp_user hash image sha256 size file sources expires
set -u
export LC_ALL=C

SPOOL="${FATHOM_SPOOL:-/spool}"
IMAGES="${FATHOM_IMAGES:-/srv/images}"
CONFD="${FATHOM_CONFD:-/etc/ssh/fathom.d}"
SFTP_ROOT="${FATHOM_SFTP_ROOT:-/srv/sftp}"
SCP_ROOT="${FATHOM_SCP_ROOT:-/srv/fetch}"
SEEN="$CONFD/seen"                     # each grant's first-seen expiry, kept across restarts
HEART="${FATHOM_HEARTBEAT_DIR:-/run/fathom-heartbeat}"
FLOOR=${FATHOM_FLOOR_BYTES:-1073741824}       # free space always left on the store's disk
STORE_MAX=${FATHOM_STORE_MAX_BYTES:-8589934592}   # the store never holds more than this (8 GiB)
LIVE_CAP=${FATHOM_LIVE_CAP:-64}                 # live grants at once; the server takes no more either
INFO="${FATHOM_INFO:-/run/fathom-info}"         # what the helper tells Fathom (read-only there)
LOCK="$CONFD/.lock"
STORE="${FATHOM_STORE:-/srv/store}"   # root-only, on the same filesystem as the two roots (hard links)
CEILING=$((4 * 3600 + 120))           # the server grants min(4 h, window end); slack for clocks
PROTO_DIR="${FATHOM_PROTO_DIR:-/run/fathom-proto}"
SESSION_CAP=5
MAX_SOURCES=64
GROUP=fathomfetch
SNAP_DIR=$(mktemp -d)
trap 'rm -rf "$SNAP_DIR"' EXIT

log() { printf 'fathom-grants: %s\n' "$*" >&2; }

# ONE lock, taken by both loops and by the copy children, around everything that decides whether a store file
# is wanted: an admission (its links), the sweep, the copy's last step. Each process opens its own descriptor
# (a descriptor inherited across a fork shares its lock); children are started with it closed.
open_lock() { exec 9>"$LOCK"; }
lock() { flock -x 9; }
unlock() { flock -u 9; }

declare -A LASTBEAT=()
beat_soon() { # name: at most one heartbeat a second, from inside the long loops
  local t
  printf -v t '%(%s)T' -1
  [[ ${LASTBEAT[$1]:-} == "$t" ]] && return 0
  LASTBEAT[$1]=$t
  beat "$1"
}

# What Fathom's list shows for a grant the helper could not make: one line, a fixed reason.
status_failed() { # id reason
  [[ $1 =~ $RE_GRANT && -d $INFO ]] || return 0
  printf 'failed: %s\n' "$2" >"$INFO/grant-$1.status.tmp" 2>/dev/null && mv -f "$INFO/grant-$1.status.tmp" "$INFO/grant-$1.status" 2>/dev/null
  chmod 0644 "$INFO/grant-$1.status" 2>/dev/null
  return 0
}
refuse() { log "refused $1: $2"; status_failed "$1" "$2"; }

RE_GRANT='^[0-9A-Z]{26}$'
RE_USER='^w[a-z0-9]{12}$'
RE_HASH='^\$6\$[./A-Za-z0-9]{1,16}\$[./A-Za-z0-9]{86}$'
RE_IMAGE='^[0-9A-Z]{26}\.img$'
RE_SHA='^[0-9a-f]{64}$'
# Every tool run while the lock is held (useradd, chpasswd, userdel, sshd -t) has a time limit: a hung one must not
# hold every other admission and end for ever (round 5 review). Seconds.
TOOL_SECONDS=${FATHOM_TOOL_SECONDS:-30}
RE_SIZE='^[1-9][0-9]{0,12}$'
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
  SNAP=$SNAP_DIR/snap.$BASHPID   # two loops run this: each its own copy
  : >"$SNAP"
  timeout -k 5 5 dd if="$1" of="$SNAP" iflag=nofollow,nonblock bs=4097 count=1 status=none 2>/dev/null
}

# Parses one spool file into G_* variables. Returns non-zero, with a reason in $REJECT, for anything odd.
parse_grant() {
  local f=$1 line key val n=0 seen=" " src count=0
  REJECT=
  G_grant= G_sftp_user= G_scp_user= G_hash= G_image= G_sha256= G_size= G_file= G_sources= G_expires=
  snapshot "$f" || { REJECT="not a plain readable file"; return 1; }
  local snap=$SNAP
  (($(stat -c %s "$snap") <= 4096)) || { REJECT="too large"; return 1; }
  # Printable ASCII and newlines only: no NUL, CR, tab or control character, anywhere.
  (($(LC_ALL=C tr -d '[:print:]\n' <"$snap" | wc -c) == 0)) || { REJECT="control or non-ASCII character"; return 1; }
  while IFS= read -r line || [[ -n $line ]]; do
    n=$((n + 1))
    ((n <= 10)) || { REJECT="more than 10 lines"; return 1; }
    [[ $line == *=* ]] || { REJECT="line $n has no ="; return 1; }
    key=${line%%=*}
    val=${line#*=}
    case $key in
      grant | sftp_user | scp_user | hash | image | sha256 | size | file | sources | expires) ;;
      *) REJECT="unknown key"; return 1 ;;
    esac
    [[ $seen != *" $key "* ]] || { REJECT="repeated key $key"; return 1; }
    seen="$seen$key "
    printf -v "G_$key" '%s' "$val"
  done <"$snap"
  ((n == 10)) || { REJECT="fewer than 10 lines"; return 1; }
  [[ $G_grant =~ $RE_GRANT ]] || { REJECT="bad grant id"; return 1; }
  [[ $G_sftp_user =~ $RE_USER ]] || { REJECT="bad sftp user"; return 1; }
  [[ $G_scp_user =~ $RE_USER ]] || { REJECT="bad scp user"; return 1; }
  [[ $G_sftp_user != "$G_scp_user" ]] || { REJECT="users are the same"; return 1; }
  [[ $G_hash =~ $RE_HASH ]] || { REJECT="bad hash"; return 1; }
  [[ $G_image =~ $RE_IMAGE ]] || { REJECT="bad image name"; return 1; }
  [[ $G_sha256 =~ $RE_SHA ]] || { REJECT="bad sha256"; return 1; }
  [[ $G_size =~ $RE_SIZE ]] || { REJECT="bad size"; return 1; }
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
  timeout -k 5 "$TOOL_SECONDS" userdel "$u" 2>/dev/null || true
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
  sweep_store
  log "ended grant $id"
}

# One private copy of the image, verified against Fathom's hash and size, kept by that hash. The shared volume is
# read exactly once, never followed through a link, never blocked on, and never past the recorded size; a swap
# after this point changes nothing. It runs as a CHILD (copy_image &), at the lowest CPU priority (nice 19), so a 3 GB
# copy can neither hold up an end nor starve the loops of the processor.
copy_image() { # sha size image
  local sha=$1 size=$2 image=$3 tmp fail want pidf
  tmp=$STORE/.copy-$sha-${image%.img} fail=$STORE/.failed-$sha-${image%.img} want=$STORE/$sha.img pidf=$STORE/.pid-$sha-${image%.img}
  rm -f -- "$fail"
  failed() { printf '%s\n' "$1" >"$fail"; rm -f -- "$tmp" "$pidf"; exit 1; }
  (umask 077; : >"$tmp") || failed "store not writable"
  nice -n 19 timeout -k 5 --foreground "${FATHOM_COPY_SECONDS:-1800}" dd if="$IMAGES/$image" of="$tmp" iflag=nofollow,nonblock,fullblock,count_bytes \
    bs=1M count=$((size + 1)) status=none 2>/dev/null || failed "image could not be copied"
  [[ $(stat -c %s "$tmp") == "$size" ]] || failed "image is not the size Fathom recorded"
  [[ $(nice -n 19 timeout -k 5 --foreground "${FATHOM_COPY_SECONDS:-1800}" sha256sum <"$tmp" | cut -d' ' -f1) == "$sha" ]] || failed "image does not match its hash"
  chmod 0444 "$tmp"
  # The last step under the lock the sweep takes: the copy never exists for an instant with nothing holding it.
  open_lock; lock
  mv -f -- "$tmp" "$want" || { unlock; failed "store not written"; }
  ln -f -- "$want" "$STORE/.hold-$sha"   # a second link, until a grant has made its own
  rm -f -- "$pidf"
  unlock
  exit 0
}

# Bytes the live copy children may still write (their sizes), pruning the ones that are gone: ONE ledger, here.
reserved_bytes() {
  local pf pid size total=0
  for pf in "$STORE"/.pid-*; do
    [[ -e $pf ]] || continue
    pid='' size=''
    { read -r pid size <"$pf"; } 2>/dev/null
    if [[ $pid =~ ^[0-9]+$ && $size =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null && [[ $(awk '{print $3}' "/proc/$pid/stat" 2>/dev/null) != Z ]]; then
      total=$((total + size))
    else
      rm -f -- "$pf"
    fi
  done
  echo "$total"
}

store_bytes() { # what the store holds now
  local f total=0 n
  for f in "$STORE"/*.img; do
    [[ -f $f ]] || continue
    n=$(stat -c %s "$f" 2>/dev/null) || continue
    total=$((total + n))
  done
  echo "$total"
}

# 0 the copy is in the store, 1 it is being made or waiting its turn, 2 it failed ($REJECT says why).
# Always under the lock (admit holds it), which is also what makes the reservation ledger one ledger.
image_state() { # uses G_image G_sha256 G_size
  local want pidf fail pid='' avail total reserved
  want=$STORE/$G_sha256.img pidf=$STORE/.pid-$G_sha256-${G_image%.img} fail=$STORE/.failed-$G_sha256-${G_image%.img}
  install -d -m 0700 -o root -g root "$STORE" || { REJECT="store not made"; return 2; }
  if [[ -f $want ]]; then
    [[ $(stat -c %s "$want") == "$G_size" ]] || { REJECT="image is not the size Fathom recorded"; return 2; }
    return 0
  fi
  { read -r pid _ <"$pidf"; } 2>/dev/null
  if [[ $pid =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null && [[ $(awk '{print $3}' "/proc/$pid/stat" 2>/dev/null) != Z ]]; then return 1; fi
  if [[ -f $fail ]] && (($(date +%s) - $(stat -c %Y "$fail") < 20)); then REJECT=$(head -c 200 "$fail"); return 2; fi
  avail=$(df --output=avail -B1 "$STORE" 2>/dev/null | tail -n 1 | tr -d ' ')
  [[ $avail =~ ^[0-9]+$ ]] || avail=0
  total=$(store_bytes)
  reserved=$(reserved_bytes)
  # Could it ever fit, alone? If not, refuse. If it could but other copies hold the room now, wait for them.
  if ((avail <= G_size + FLOOR)); then REJECT="not enough free space for the image"; return 2; fi
  if ((total + G_size > STORE_MAX)); then REJECT="the image store is full"; return 2; fi
  if ((reserved > 0 && (avail - reserved <= G_size + FLOOR || total + reserved + G_size > STORE_MAX))); then return 1; fi
  # Job control for this one start only: the copy is its own process group (pgid = its pid), and so is every
  # process it makes (`timeout --foreground` does not start a group of its own), so Done can kill the whole group.
  set -m
  (copy_image "$G_sha256" "$G_size" "$G_image") </dev/null >/dev/null 2>&1 9>&- &
  set +m
  printf '%s %s\n' "$!" "$G_size" >"$pidf"
  COPIES+=("$!")
  return 1
}

# Store files nothing links to any more (and holds nobody took within two minutes). Never an unfinished copy.
sweep_store_locked() {
  find "$STORE" -maxdepth 1 -type f -name '.hold-*' -mmin +2 -delete 2>/dev/null || true
  find "$STORE" -maxdepth 1 -type f -name '*.img' -links 1 -delete 2>/dev/null || true
}
sweep_store() { lock; sweep_store_locked; unlock; }

# A link can fail for a moment (the filesystem, a racing sweep): try three times before giving up.
link_in() { local i; for i in 1 2 3; do ln -- "$1" "$2" 2>/dev/null && return 0; sleep 0.2; done; return 1; }

create_accounts() { # uses G_*; non-zero with $REJECT on any failure
  local until
  # The admitted end, written first and by this helper: nothing the spool says later can lengthen it.
  printf 'expires=%s\n' "$G_expires" >"$CONFD/$G_grant.state" || { REJECT="state not written"; return 1; }
  chmod 0600 "$CONFD/$G_grant.state"
  if getent passwd "$G_sftp_user" >/dev/null || getent passwd "$G_scp_user" >/dev/null; then REJECT="user exists"; return 1; fi
  [[ -f $STORE/$G_sha256.img ]] || { REJECT="image not in the store"; return 1; }
  # The OS expiry is a date, so a day late: a backstop. This helper is the real expiry.
  until=$(date -u -d "@$((G_expires + 86400))" +%F)

  timeout -k 5 "$TOOL_SECONDS" useradd --no-create-home --no-user-group --gid "$GROUP" --home-dir "$SFTP_ROOT/$G_sftp_user" \
    --shell /usr/sbin/nologin --expiredate "$until" "$G_sftp_user" || { REJECT="useradd failed"; return 1; }
  timeout -k 5 "$TOOL_SECONDS" useradd --no-create-home --no-user-group --gid "$GROUP" --home-dir "$SCP_ROOT/$G_scp_user" \
    --shell /bin/sh --expiredate "$until" "$G_scp_user" || { REJECT="useradd failed"; return 1; }
  # The hash goes in on stdin, never on a command line.
  printf '%s:%s\n' "$G_sftp_user" "$G_hash" | timeout -k 5 "$TOOL_SECONDS" chpasswd -e || { REJECT="chpasswd failed"; return 1; }
  printf '%s:%s\n' "$G_scp_user" "$G_hash" | timeout -k 5 "$TOOL_SECONDS" chpasswd -e || { REJECT="chpasswd failed"; return 1; }

  # SFTP: a chroot (root-owned, not writable) holding a hard link to the one verified copy.
  install -d -m 0755 -o root -g root "$SFTP_ROOT/$G_sftp_user" || { REJECT="mkdir failed"; return 1; }
  link_in "$STORE/$G_sha256.img" "$SFTP_ROOT/$G_sftp_user/$G_file" || { REJECT="link failed"; return 1; }
  # SCP: a directory holding a link to the same copy, outside any chroot.
  install -d -m 0755 -o root -g root "$SCP_ROOT/$G_scp_user" || { REJECT="mkdir failed"; return 1; }
  link_in "$STORE/$G_sha256.img" "$SCP_ROOT/$G_scp_user/$G_file" || { REJECT="link failed"; return 1; }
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

# First-seen expiry: the first `expires` this helper ever saw for a grant is kept, root-owned, across restarts
# (a container restart keeps this file; a recreated container starts afresh and the ceiling above is the bound),
# and a later, larger one is cut back to it.
settle_expiry() { # uses G_grant G_expires
  local first
  install -d -m 0700 "$SEEN"
  first=$(sed -n 's/^\([0-9]\{1,12\}\)$/\1/p' "$SEEN/$G_grant" 2>/dev/null | head -n 1)
  if [[ -z $first ]]; then
    printf '%s\n' "$G_expires" >"$SEEN/$G_grant"
  elif ((G_expires > first)); then
    log "grant $G_grant: expires moved later than the first one seen; keeping the first"
    G_expires=$first
  fi
}

# 0 admitted, 1 refused (final), 3 waiting (for the image copy, or for a place under the live cap): try again next pass.
admit() { # file
  local f=$1 id now rc
  id=${f##*/}
  id=${id%.grant}
  parse_grant "$f" || { refuse "$id" "$REJECT"; return 1; }
  now=$(date +%s)
  ((G_expires > now)) || return 1
  ((G_expires <= now + CEILING)) || { refuse "$G_grant" "expiry is further off than a window can be"; return 1; }
  # The first expiry seen is recorded NOW, before any waiting for the copy, so it cannot be raised meanwhile.
  settle_expiry
  ((G_expires > now)) || return 1
  lock
  admit_locked
  rc=$?
  unlock
  return $rc
}

admit_locked() { # uses G_*; the whole admission is under the lock the sweep takes
  local st n
  n=$(ls "$CONFD"/*.users 2>/dev/null | wc -l)
  ((n < LIVE_CAP)) || return 3
  image_state; st=$?
  ((st == 1)) && return 3
  ((st == 2)) && { refuse "$G_grant" "$REJECT"; return 1; }
  if ! create_accounts; then
    refuse "$G_grant" "$REJECT"
    drop_partial
    rm -f -- "$STORE/.hold-$G_sha256"; sweep_store_locked
    return 1
  fi
  rm -f -- "$STORE/.hold-$G_sha256"
  [[ -e $CONFD/$G_grant.users ]] || { drop_partial; return 1; }   # ended while it was being made
  write_conf
  if ! timeout -k 5 "$TOOL_SECONDS" sshd -t -f /etc/ssh/sshd_config 2>/dev/null; then
    refuse "$G_grant" "sshd would not accept the config"
    drop_partial
    sweep_store_locked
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

beat() { # name: a heartbeat the entrypoint watches
  install -d -m 0755 "$HEART" 2>/dev/null
  date +%s >"$HEART/$1.tmp" 2>/dev/null && mv -f "$HEART/$1.tmp" "$HEART/$1" 2>/dev/null
  return 0
}

# ENDS: a grant whose spool file has gone, or whose admitted time has passed, loses its accounts and sessions.
# The spool file may bring the end forward (a smaller `expires`) and never push it back. Nothing here waits on a copy.
ends() {
  local now conf id f until end
  now=$(date +%s)
  for conf in "$CONFD"/*.users; do
    [[ -e $conf ]] || continue
    beat_soon ends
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
  # A config file whose accounts were ended while it was being written.
  for conf in "$CONFD"/*.conf; do
    [[ -e $conf ]] || continue
    id=${conf##*/}
    id=${id%.conf}
    [[ -e $CONFD/$id.users ]] || { rm -f -- "$conf"; reload_sshd; }
  done
  # First-seen records for grants long over.
  for f in "$SEEN"/*; do
    [[ -f $f ]] || continue
    until=$(sed -n '1p' "$f" 2>/dev/null)
    [[ $until =~ ^[0-9]+$ ]] && ((until < now - 86400)) && rm -f -- "$f"
  done
  reap_copies
  # What the helper said about grants whose spool file has gone.
  for f in "$INFO"/grant-*.status; do
    [[ -e $f ]] || continue
    id=${f##*/grant-}
    id=${id%.status}
    [[ -e $SPOOL/$id.grant ]] || rm -f -- "$f"
  done
  enforce_caps
  beat ends
}

# Is any spool grant for this image still live? Counted by what the grants SAY, not by the files: a file past its
# own `expires` line is over and wants nothing (round 5 review, item 4), whether or not the server has swept it yet.
sha_wanted() { # sha
  local f e now
  now=$(date +%s)
  while IFS= read -r -d '' f; do
    e=$(timeout -k 5 5 grep -m1 -E -- '^expires=[0-9]{1,12}$' "$f" 2>/dev/null) || continue
    e=${e#expires=}
    ((e > now)) && return 0
  done < <(find "$SPOOL" -maxdepth 1 -type f -name '*.grant' -exec timeout -k 5 5 grep -qsx -- "sha256=$1" {} \; -print0 2>/dev/null)
  return 1
}

# Kill a copy and EVERYTHING it started: its process group (pgid = its pid, see image_state), so `sha256sum` cannot
# be left holding the deleted file. Only a group that really is the copy's own is signalled, never ours.
stop_copy() { # pid
  local pid=$1 pg c
  pg=$(sed 's/^.*) //' "/proc/$pid/stat" 2>/dev/null | awk '{print $3}')
  if [[ $pg == "$pid" ]] && ((pid > 1)); then kill -KILL -- "-$pid" 2>/dev/null; fi
  for c in $(pgrep -P "$pid" 2>/dev/null); do pkill -KILL -P "$c" 2>/dev/null; kill -KILL "$c" 2>/dev/null; done
  kill -KILL "$pid" 2>/dev/null
  return 0
}

# A copy nobody wants any more (every live grant that named its image has gone: Done, a retire) is stopped and its
# partial file removed, rather than being left to run to the end (review round 4, item 4).
reap_copies() {
  local pf name sha pid
  for pf in "$STORE"/.pid-*; do
    [[ -e $pf ]] || continue
    name=${pf##*/}
    name=${name#.pid-}
    sha=${name%%-*}
    [[ $sha =~ $RE_SHA ]] || continue
    pid=''
    { read -r pid _ <"$pf"; } 2>/dev/null
    [[ $pid =~ ^[0-9]+$ ]] || { rm -f -- "$pf"; continue; }
    sha_wanted "$sha" && continue
    stop_copy "$pid"
    rm -f -- "$STORE/.copy-$name" "$pf"
    log "stopped the copy of $name: no grant wants it any more"
  done
}

# STARTS: every spool file not already admitted. An image not yet copied starts a child copy and the grant waits.
starts() {
  local f id sig rc
  COPIES=()
  for f in "$SPOOL"/*.grant; do
    [[ -e $f ]] || continue
    id=${f##*/}
    id=${id%.grant}
    beat_soon starts
    [[ -e $CONFD/$id.users ]] && continue
    [[ $id =~ ^[0-9A-Za-z]{1,40}$ ]] || { log "refused ${f##*/}: odd file name"; continue; }
    # A refusal is logged once per file version (the server writes a new file, so a new inode), not every pass.
    sig=$(stat -c '%i-%.9Y-%s' -- "$f" 2>/dev/null || echo unreadable)
    [[ -e $PROTO_DIR/.refused-$id-$sig ]] && continue
    admit "$f"; rc=$?
    ((rc == 3)) && continue
    ((rc == 0)) || { install -d -m 0755 "$PROTO_DIR"; : >"$PROTO_DIR/.refused-$id-$sig"; }
  done
  beat starts
}

# The tests (and a one-off run) do both halves; with FATHOM_COPY_WAIT set, they wait for the copies and start again.
once() {
  open_lock
  ends
  starts
  if [[ -n ${FATHOM_COPY_WAIT:-} && ${#COPIES[@]} -gt 0 ]]; then
    wait "${COPIES[@]}" 2>/dev/null
    starts
  fi
}

run_loop() {
  trap 'pkill -P $$ 2>/dev/null; exit 0' TERM INT
  (open_lock; while :; do ends; sleep 1; done) &
  open_lock
  while :; do starts; sleep 2; done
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
  rm -f -- "${STORE:?}"/* "${STORE:?}"/.copy-* "${STORE:?}"/.hold-* "${STORE:?}"/.pid-* "${STORE:?}"/.failed-*
  rm -f -- "${PROTO_DIR:?}"/w* "${PROTO_DIR:?}"/.refused-* "${INFO:?}"/grant-*.status
  log "reset: every account and file made earlier was removed; grants are rebuilt from the spool"
}

case "${1:-}" in
  once) once ;;
  reset) open_lock; reset ;;
  loop) run_loop ;;
  ends) open_lock; ends ;;
  starts) open_lock; starts ;;
  *) echo "usage: fathom-grants.sh once|loop|ends|starts|reset" >&2; exit 2 ;;
esac
